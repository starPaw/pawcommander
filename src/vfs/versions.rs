//! Opt-in, local, byte-for-byte copies immediately before file replacement.
//! Capture never uses the transfer engine. Restoration does, so replacing an
//! existing file during restore can produce exactly one new version.
mod store;
#[cfg(test)]
mod tests;

use super::{
    protection::Change,
    read_scope::ReadScope,
    sftp::require_write,
    staged_file::StagedFile,
    transfer::{entry_metadata, publish_replacement, rename_for_publication, with_staging_typed},
    Location,
};
use crate::{
    i18n::text,
    operations::{Cancellation, Progress, TransferError},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use store::Store;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
enum Correspondence {
    Local { device: u64, inode: u64 },
    Sftp,
}

impl Correspondence {
    fn parent(folder: &Location) -> Result<Self, TransferError> {
        if let Some(path) = folder.local() {
            let metadata = fs::symlink_metadata(path).map_err(storage)?;
            if !metadata.is_dir() {
                return Err(changed());
            }
            return Ok(Self::Local {
                device: metadata.dev(),
                inode: metadata.ino(),
            });
        }
        if folder.remote() {
            return Ok(Self::Sftp);
        }
        Err(changed())
    }
}

fn valid_target(target: &Location, parent: Correspondence) -> bool {
    let path = target.path();
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    {
        return false;
    }
    match (target, parent) {
        (Location::Local(_), Correspondence::Local { .. }) => true,
        (Location::Sftp { endpoint, .. }, Correspondence::Sftp) => {
            endpoint.key.is_none()
                && endpoint.jump.is_none()
                && endpoint.port != 0
                && !endpoint.host.is_empty()
                && !endpoint.user.is_empty()
        }
        _ => false,
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Row {
    id: String,
    parent: Correspondence,
    key: [u8; 32],
    digest: [u8; 32],
    pub(crate) target: Location,
    pub(crate) created: u64,
    pub(crate) size: u64,
}

impl Row {
    pub(crate) fn destination(&self, active: &Location) -> Option<Location> {
        match &self.target {
            Location::Local(_) => Some(self.target.clone()),
            Location::Sftp { endpoint, path } => {
                let current = active.sftp_endpoint()?;
                endpoint
                    .same_authority(current)
                    .then(|| active.with_path(path.clone()))
            }
            Location::Archive { .. } => None,
        }
    }
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn storage(error: io::Error) -> TransferError {
    TransferError::io(error, |reason| {
        format!("{} · {reason}",
        text!("Не удалось сохранить или проверить версию файла. Проверьте свободное место и доступ к хранилищу."))
    })
}

fn changed() -> TransferError {
    text!("Файл, папка или выбранная версия изменились. Обновите список версий.").into()
}

fn unavailable() -> TransferError {
    text!("Хранилище версий недоступно. Замена остановлена.").into()
}

fn regular() -> TransferError {
    text!("Версии сохраняются только для обычных файлов. Замена папки или ссылки остановлена.")
        .into()
}

fn copy_bytes(
    input: &mut impl Read,
    output: &mut impl Write,
    size: u64,
    cancel: &Cancellation,
) -> io::Result<[u8; 32]> {
    let mut buffer = vec![0; 128 * 1024];
    let mut pending = size;
    let mut hash = Sha256::new();
    while pending != 0 {
        cancel.check()?;
        let limit = pending.min(buffer.len() as u64) as usize;
        let count = input.read(&mut buffer[..limit])?;
        if count == 0 {
            return Err(invalid());
        }
        hash.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
        pending -= count as u64;
    }
    cancel.check()?;
    Ok(hash.finalize().into())
}

#[derive(Clone)]
struct Policy {
    root: Option<PathBuf>,
    cancel: Cancellation,
}

thread_local! {
    static POLICY: RefCell<Option<Policy>> = const { RefCell::new(None) };
}

/// Install alongside SFTP access on the worker. A missing store must fail
/// closed if protection is enabled. Never use a fallback path.
pub(crate) fn run<T>(
    enabled: bool,
    root: Option<PathBuf>,
    cancel: Cancellation,
    work: impl FnOnce() -> T,
) -> T {
    struct Reset(Option<Policy>);
    impl Drop for Reset {
        fn drop(&mut self) {
            POLICY.replace(self.0.take());
        }
    }
    let policy = enabled.then_some(Policy { root, cancel });
    let _reset = Reset(POLICY.replace(policy));
    work()
}

pub(super) struct Held {
    store: Store,
    file: File,
    row: Row,
    cancel: Cancellation,
}

fn name(target: &Location) -> Result<&Path, TransferError> {
    target.path().file_name().map(Path::new).ok_or_else(changed)
}

pub(super) fn before_replace(target: &Location) -> Result<Option<Held>, TransferError> {
    let Some(policy) = POLICY.with_borrow(Clone::clone) else {
        return Ok(None);
    };
    require_write(target)?;
    let cancel = policy.cancel.clone().pausable_scan();
    cancel.check()?;
    let root = policy.root.ok_or_else(unavailable)?;
    let store = Store::open(&root, true)
        .map_err(storage)?
        .ok_or_else(unavailable)?;
    let selected = target.parent().ok_or_else(changed)?;
    let scope = ReadScope::open(&selected)?;
    let parent = &scope.parent.location;
    if store.excludes(parent).map_err(storage)? {
        return Err(text!("Файлы хранилища версий нельзя заменять через историю версий.").into());
    }
    let origin = Correspondence::parent(parent)?;
    let mut original = parent.join(name(target)?);
    if let Location::Sftp { endpoint, .. } = &mut original {
        endpoint.key = None;
        endpoint.jump = None;
    }
    if !entry_metadata(target)?.is_some_and(|meta| meta.is_file()) {
        return Err(regular());
    }
    let mut source = scope.require_file(name(target)?, &cancel)?;
    let (_, size, input) = source.stream();
    let (row, mut file) = store
        .capture(&original, origin, size, input, &cancel)
        .map_err(storage)?;
    if let Err(error) = source
        .verify(&cancel)
        .and_then(|()| scope.verify_selected_root(&selected))
    {
        // This record has not been exposed to readers, the writer still owns
        // its lock. An unusable version must never trigger publication.
        let _ = store.remove(&row, &mut file, &Cancellation::default());
        return Err(error);
    }
    Ok(Some(Held {
        store,
        file,
        row,
        cancel: policy.cancel,
    }))
}

impl Held {
    // The existing publisher rolls back the held destination if these checks
    // fail. SFTP size and second-resolution mtime alone cannot prove identity.
    pub(super) fn verify(&mut self, backup: &Location) -> Result<(), TransferError> {
        let parent = backup.parent().ok_or_else(changed)?;
        let scope = ReadScope::open(&parent)?;
        let mut source = scope.require_file(name(backup)?, &self.cancel)?;
        let (_, size, stream) = source.stream();
        if self.row.size != size
            || copy_bytes(stream, &mut io::sink(), size, &self.cancel).map_err(storage)?
                != self.row.digest
            || stream.read(&mut [0])? != 0
        {
            return Err(changed());
        }
        source.verify(&self.cancel)?;
        scope.verify_selected_root(&parent)?;
        self.store
            .verify_version(&self.row, &self.file)
            .map_err(storage)?;
        store::validate(&mut self.file, &self.row, &self.cancel).map_err(storage)?;
        self.cancel.check()?;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Report {
    pub(crate) rows: Vec<Row>,
    pub(crate) expired: usize,
    pub(crate) skipped: usize,
    pub(crate) pruning_paused: bool,
}

pub(crate) fn scan(
    root: &Path,
    days: u16,
    now: u64,
    protected: Option<&[super::protection::Root]>,
    progress: &mut Progress,
) -> Result<Report, TransferError> {
    let mut report = Report::default();
    let Some(store) = Store::open(root, false).map_err(storage)? else {
        return Ok(report);
    };
    let cancel = progress.cancellation();
    let selected = Location::Local(root.to_owned());
    let resolved = Location::Local(fs::canonicalize(root).map_err(storage)?);
    report.pruning_paused = protected.is_none_or(|rules| {
        rules
            .iter()
            .any(|rule| rule.covers(&selected) || rule.covers(&resolved))
    });
    let seconds = u64::from(days.max(1)) * 86_400;
    for id in store.ids(&cancel).map_err(storage)? {
        cancel.check()?;
        let inspect = || -> io::Result<Option<Row>> {
            let mut file = store.open_version(&id)?;
            let row = store::read_row(&mut file, &id)?;
            if days != 0 && !report.pruning_paused && now.saturating_sub(row.created) >= seconds {
                store.remove(&row, &mut file, &cancel)?;
                Ok(None)
            } else {
                Ok(Some(row))
            }
        };
        match inspect() {
            Ok(Some(row)) => report.rows.push(row),
            Ok(None) => report.expired += 1,
            Err(error) if TransferError::is_cancelled_io(&error) => {
                return Err(TransferError::Cancelled)
            }
            Err(_) => report.skipped += 1,
        }
    }
    report
        .rows
        .sort_unstable_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
    Ok(report)
}

pub(crate) fn restore(
    root: &Path,
    row: &Row,
    target: &Location,
    progress: &mut Progress,
) -> Result<(), TransferError> {
    require_write(target)?;
    let cancel = progress.cancellation();
    cancel.check()?;
    if row.destination(target).as_ref() != Some(target) {
        return Err(changed());
    }
    let store = Store::open(root, false)
        .map_err(storage)?
        .ok_or_else(unavailable)?;
    let mut file = store.open_version(&row.id).map_err(storage)?;
    store::validate(&mut file, row, &cancel).map_err(storage)?;
    let parent = target.parent().ok_or_else(changed)?;
    let scope = ReadScope::open(&parent)?;
    if scope.parent.location.path() != parent.path()
        || Correspondence::parent(&parent)? != row.parent
        || store.excludes(&parent).map_err(storage)?
    {
        return Err(changed());
    }
    if scope.owned_smb_mount().is_some() {
        return Err(text!("Восстановление версий на подключённом томе SMB недоступно.").into());
    }
    let expected = entry_metadata(target)?;
    if expected.as_ref().is_some_and(|meta| !meta.is_file()) {
        return Err(regular());
    }
    progress.authorize([Change::Replace(target.clone())])?;
    progress.item(target.path());
    with_staging_typed(target, Some(&cancel), |stage, preserve| {
        let payload = stage.join("payload");
        let mut output = StagedFile::open(&payload, cancel.clone())?;
        let actual = copy_bytes(&mut file, &mut output, row.size, &cancel).map_err(storage)?;
        output.close()?;
        if actual != row.digest
            || ReadScope::open(stage)?.digest(Path::new("payload"), progress, &cancel)?
                != Some(row.digest)
        {
            return Err(changed());
        }
        store.verify_version(row, &file).map_err(storage)?;
        scope.verify_selected_root(&parent)?;
        cancel.check()?;
        if let Some(expected) = expected.as_ref() {
            // Restoring over a file is itself a replacement, even if the user
            // has since switched off automatic versioning.
            run(true, Some(root.to_owned()), cancel.clone(), || {
                publish_replacement(&payload, target, stage, expected, preserve)
            })
        } else {
            rename_for_publication(&payload, target)
        }
    })
}
