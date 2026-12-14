//! Deliberate SFTP checkouts. A record is an association, never authority to
//! connect or to write. The user must supply a live pane and review each send.
use super::{RemoteEdit, Revision, SaveOutcome};
use crate::{
    i18n::text,
    operations::{Progress, TransferError},
    result_history::Outcome,
    vfs::{sftp::offline_session, sftp_access::Account, Endpoint, Location},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
};

#[cfg(test)]
pub(in crate::vfs) mod tests;

pub(crate) const MAX_COPIES: usize = 128;
pub(crate) const MAX_SELECTION: usize = 16;
type Fingerprint = [u8; 32];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    // No Endpoint, SSH key path, jump route, credentials or file data.
    account: Account,
    server: Fingerprint,
    remote: PathBuf,
    slot: String,
    folder_id: u64,
    base: Fingerprint,
}

fn unavailable() -> TransferError {
    text!("Не удалось проверить папку или файл офлайн-копии. Проверьте путь, владельца и права доступа.").into()
}

fn changed() -> TransferError {
    text!("Файл изменился после сверки. Сравните версии ещё раз.").into()
}

fn owner() -> u32 {
    // SAFETY: geteuid has no preconditions or arguments.
    unsafe { libc::geteuid() }
}

fn directory(path: &Path, private: bool) -> Result<u64, TransferError> {
    let info = fs::symlink_metadata(path).map_err(|_| unavailable())?;
    let forbidden = if private { 0o077 } else { 0o022 };
    if !info.is_dir()
        || info.uid() != owner()
        || info.mode() & forbidden != 0
        || fs::canonicalize(path).map_err(|_| unavailable())? != path
    {
        return Err(unavailable());
    }
    Ok(info.ino())
}

fn ensure(path: &Path, private: bool) -> Result<(), TransferError> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err(unavailable()),
    }
    directory(path, private).map(|_| ())
}

fn prepare(root: &Path) -> Result<(), TransferError> {
    let parent = root.parent().ok_or_else(unavailable)?;
    directory(parent.parent().ok_or_else(unavailable)?, false)?;
    ensure(parent, false)?;
    ensure(root, true)
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && path
            .to_str()
            .is_some_and(|s| s.len() <= 4096 && !s.contains('\0'))
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::RootDir))
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
}

// An editor can atomically replace the working copy during a slow remote
// read. Check the same local revision on both sides of that read.
fn compared_pair(
    source: &Location,
    progress: &mut Progress,
    remote: impl FnOnce(&mut Progress) -> Result<Revision, TransferError>,
) -> Result<(Revision, Revision), TransferError> {
    let local = Revision::read(source, progress)?;
    let server = remote(progress)?;
    progress.check_cancelled()?;
    if !local.matches(&Revision::read(source, progress)?) {
        return Err(changed());
    }
    Ok((local, server))
}

impl Record {
    pub(crate) fn valid(&self) -> bool {
        valid_path(&self.remote)
            && self.account.label().len() <= 1024
            && self.slot.strip_prefix("edit-").is_some_and(|id| {
                (6..=32).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric())
            })
    }

    pub(crate) fn local(&self, root: &Path) -> PathBuf {
        root.join(&self.slot)
            .join(self.remote.file_name().expect("validated file name"))
    }

    pub(crate) fn label(&self) -> String {
        format!(
            "{} · {} · {}",
            self.account.label(),
            self.remote.display(),
            self.slot
        )
        .escape_debug()
        .to_string()
    }

    pub(crate) fn same_copy(&self, other: &Self) -> bool {
        self.slot == other.slot
    }

    pub(crate) fn matches(&self, endpoint: &Endpoint) -> bool {
        self.account == Account::from(endpoint)
    }

    fn target(&self, endpoint: &Endpoint) -> Result<Location, TransferError> {
        if !self.valid() || !self.matches(endpoint) {
            return Err(text!("Подключитесь к исходному серверу SFTP и повторите сверку.").into());
        }
        Ok(Location::Sftp {
            endpoint: endpoint.clone(),
            path: self.remote.clone(),
        })
    }

    fn verify_copy(&self, root: &Path) -> Result<Location, TransferError> {
        if !self.valid() {
            return Err(unavailable());
        }
        directory(root, true)?;
        if directory(&root.join(&self.slot), true)? != self.folder_id {
            return Err(unavailable());
        }
        let copy = self.local(root);
        let info = fs::symlink_metadata(&copy).map_err(|_| unavailable())?;
        if !info.is_file() || info.nlink() != 1 || info.uid() != owner() {
            return Err(unavailable());
        }
        Ok(Location::Local(copy))
    }

    pub(crate) fn compare(
        &self,
        root: &Path,
        endpoint: &Endpoint,
        progress: &mut Progress,
    ) -> Result<Review, TransferError> {
        progress.check_cancelled()?;
        let source = self.verify_copy(root)?;
        let target = self.target(endpoint)?;
        offline_session::run(endpoint, Some(self.server), |_| {
            let (local, remote) = compared_pair(&source, progress, |progress| {
                Revision::read(&target, progress)
            })?;
            self.verify_copy(root)?;
            progress.check_cancelled()?;
            Ok(Review {
                record: self.clone(),
                endpoint: endpoint.clone(),
                local,
                remote,
            })
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Difference {
    Equal,
    Local,
    Server,
    Conflict,
}

fn difference(base: Fingerprint, local: Fingerprint, remote: Fingerprint) -> Difference {
    if local == remote {
        Difference::Equal
    } else if remote == base {
        Difference::Local
    } else if local == base {
        Difference::Server
    } else {
        Difference::Conflict
    }
}

pub(crate) struct Review {
    record: Record,
    endpoint: Endpoint,
    local: Revision,
    remote: Revision,
}

impl Review {
    pub(crate) fn difference(&self) -> Difference {
        difference(self.record.base, self.local.digest, self.remote.digest)
    }

    pub(crate) fn fingerprints(&self) -> [String; 3] {
        [self.record.base, self.local.digest, self.remote.digest].map(|bytes| {
            use std::fmt::Write;
            let mut hex = String::with_capacity(64);
            for b in bytes {
                write!(hex, "{b:02x}").expect("writing to a String");
            }
            hex
        })
    }

    pub(crate) fn can_accept(&self) -> bool {
        self.difference() == Difference::Equal && self.record.base != self.local.digest
    }

    // Accepting a new base affects future conflict detection. A fresh match
    // must still be the exact match the user reviewed, even if both files
    // have since changed to the same new contents.
    pub(crate) fn agreed(
        self,
        root: &Path,
        progress: &mut Progress,
    ) -> Result<Record, TransferError> {
        if !self.can_accept() {
            return Err(changed());
        }
        let current = self.record.compare(root, &self.endpoint, progress)?;
        if !self.local.matches(&current.local) || !self.remote.matches(&current.remote) {
            return Err(changed());
        }
        progress.check_cancelled()?;
        Ok(Record {
            base: self.local.digest,
            ..self.record
        })
    }

    pub(crate) fn keep_both(
        self,
        root: &Path,
        progress: &mut Progress,
    ) -> Result<Record, TransferError> {
        if !matches!(self.difference(), Difference::Server | Difference::Conflict) {
            return Err(changed());
        }
        let target = self.record.target(&self.endpoint)?;
        self.record.verify_copy(root)?;
        offline_session::run(&self.endpoint, Some(self.record.server), |server| {
            checkout(&target, root, server, Some(&self.remote), progress)
        })
    }

    pub(crate) fn publish(
        self,
        root: &Path,
        progress: &mut Progress,
    ) -> Result<(Record, SaveOutcome), TransferError> {
        if self.difference() != Difference::Local {
            return Err(changed());
        }
        progress.check_cancelled()?;
        let target = self.record.target(&self.endpoint)?;
        crate::vfs::sftp::require_write(&target)?;
        self.record.verify_copy(root)?;
        offline_session::run(&self.endpoint, Some(self.record.server), |_| {
            let mut edit = RemoteEdit {
                target,
                copy: self.record.local(root),
                revision: self.remote,
            };
            let result = edit.save_reviewed(progress, Some(&self.local))?;
            Ok((
                Record {
                    base: self.local.digest,
                    ..self.record
                },
                result,
            ))
        })
    }
}

fn checkout(
    source: &Location,
    root: &Path,
    server: Fingerprint,
    expected: Option<&Revision>,
    progress: &mut Progress,
) -> Result<Record, TransferError> {
    progress.check_cancelled()?;
    let endpoint = source.sftp_endpoint().ok_or_else(unavailable)?;
    if !valid_path(source.path()) {
        return Err(unavailable());
    }
    let before = Revision::read(source, progress)?;
    if expected.is_some_and(|revision| !revision.matches(&before)) {
        return Err(changed());
    }
    prepare(root)?;
    let (edit, record) =
        RemoteEdit::download_checked(source.clone(), root, progress, |edit, progress| {
            let folder = edit.copy().parent().ok_or_else(unavailable)?;
            let record = Record {
                account: Account::from(endpoint),
                server,
                remote: edit.target().path().to_owned(),
                slot: folder
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(unavailable)?
                    .to_owned(),
                folder_id: directory(folder, true)?,
                base: edit.revision.digest,
            };
            let local = record.verify_copy(root)?;
            if edit.target() != source
                || !before.matches(&edit.revision)
                || Revision::read(&local, progress)?.digest != before.digest
                || !before.matches(&Revision::read(source, progress)?)
            {
                return Err(changed());
            }
            progress.check_cancelled()?;
            Ok(record)
        })?;
    // The local copy now survives closing the app. Never send the remote
    // endpoint, remote path or authentication data to the local activity feed.
    progress.activity.record(
        crate::app::activity::Kind::Created,
        &Location::Local(edit.copy().to_owned()),
    );
    Ok(record)
}

pub(crate) fn download(
    selected: Vec<Location>,
    root: &Path,
    progress: &mut Progress,
    mut accept: impl FnMut(Record),
) -> Result<(), TransferError> {
    let endpoint = selected
        .first()
        .and_then(Location::sftp_endpoint)
        .ok_or_else(unavailable)?;
    if selected.len() > MAX_SELECTION
        || selected
            .iter()
            .any(|entry| entry.sftp_endpoint() != Some(endpoint))
    {
        return Err(unavailable());
    }
    progress.check_cancelled()?;
    progress
        .results
        .plan_selected_items(selected.iter().cloned());
    offline_session::run(endpoint, None, |server| {
        for source in &selected {
            progress.results.begin(source);
            match checkout(source, root, server, None, progress) {
                Ok(record) => {
                    accept(record);
                    progress
                        .results
                        .record_with_error(source, Outcome::Completed, None);
                }
                Err(error) => {
                    let outcome = if matches!(error, TransferError::Cancelled) {
                        progress.results.cancelled = true;
                        Outcome::Cancelled
                    } else {
                        Outcome::Failed
                    };
                    progress
                        .results
                        .record_with_error(source, outcome, Some(&error));
                    return Err(error);
                }
            }
        }
        Ok(())
    })
}

// A save panel can stay open while an editor rewrites the file. Before writing
// even a staging byte to the server, freeze and verify the approved contents.
// tempfile_in unlinks the anonymous file, so a later save cannot change it.
pub(super) fn freeze(
    source: &Path,
    input: impl std::io::Read,
    size: u64,
    expected: Fingerprint,
    progress: &mut Progress,
) -> Result<(fs::File, u64), TransferError> {
    use std::io::Seek;
    progress.check_cancelled()?;
    let mut snapshot = tempfile::tempfile_in(source.parent().ok_or_else(unavailable)?)?;
    let mut verified = crate::operations::CopyReader::new(input.take(size), true);
    if progress.copy(source, Some(size), &mut verified, &mut snapshot)? != size
        || verified.finish() != Some(expected)
    {
        return Err(changed());
    }
    snapshot.rewind()?;
    progress.check_cancelled()?;
    Ok((snapshot, size))
}
