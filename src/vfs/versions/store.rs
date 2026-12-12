//! A version is one private file: payload, bounded manifest, manifest hash,
//! manifest size and format marker. No path in a manifest is used for cleanup.
use super::{copy_bytes, invalid, Correspondence, Row};
use crate::{app::SavedLocation, operations::Cancellation, vfs::Location};
use rustix::fs::{self as at, AtFlags, Mode, OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"PAWVERS1";
const FOOTER: u64 = 32 + 4 + 8;
const MAX_MANIFEST: usize = 128 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    original: SavedLocation,
    parent: Correspondence,
    created: u64,
    size: u64,
    digest: [u8; 32],
}

fn owner() -> u32 {
    // SAFETY: geteuid takes no arguments and returns the effective user ID.
    unsafe { libc::geteuid() }
}

fn private_file(meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.uid() == owner() && meta.nlink() == 1 && meta.mode() & 0o077 == 0
}

fn valid_id(id: &str) -> bool {
    let parts: Vec<_> = id.split('-').collect();
    id.len() <= 80
        && parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn filename(id: &str) -> io::Result<String> {
    valid_id(id)
        .then(|| format!("v1-{id}.pawversion"))
        .ok_or_else(invalid)
}

pub(super) struct Store {
    path: PathBuf,
    directory: File,
}

impl Store {
    pub(super) fn open(path: &Path, create: bool) -> io::Result<Option<Self>> {
        let join = || -> io::Result<Self> {
            let parent = path.parent().ok_or_else(invalid)?;
            let component = path.file_name().ok_or_else(invalid)?;
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let base = File::from(at::open(parent, flags, Mode::empty())?);
            let meta = base.metadata()?;
            if !meta.is_dir() || meta.uid() != owner() || meta.mode() & 0o022 != 0 {
                return Err(invalid());
            }
            if create {
                match at::mkdirat(&base, component, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                    Err(error) => return Err(error.into()),
                }
            }
            let directory = File::from(at::openat(&base, component, flags, Mode::empty())?);
            let store = Self {
                path: path.to_owned(),
                directory,
            };
            store.check()?;
            Ok(store)
        };
        match join() {
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => Ok(None),
            other => other.map(Some),
        }
    }

    fn check(&self) -> io::Result<()> {
        let current = fs::symlink_metadata(&self.path)?;
        let held = self.directory.metadata()?;
        if !current.is_dir()
            || current.uid() != owner()
            || current.mode() & 0o077 != 0
            || current.dev() != held.dev()
            || current.ino() != held.ino()
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn excludes(&self, parent: &Location) -> io::Result<bool> {
        let Some(local) = parent.local() else {
            return Ok(false);
        };
        let own = self.directory.metadata()?;
        // Compare identities as well as paths on case-insensitive volumes.
        for ancestor in local.ancestors() {
            let node = fs::symlink_metadata(ancestor)?;
            if node.dev() == own.dev() && node.ino() == own.ino() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn check_file(&self, name: &str, file: &File) -> io::Result<()> {
        self.check()?;
        let current = at::statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let held = file.metadata()?;
        if !private_file(&held)
            || current.st_dev as u64 != held.dev()
            || current.st_ino != held.ino()
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn ids(&self, cancel: &Cancellation) -> io::Result<Vec<String>> {
        self.check()?;
        let mut ids = Vec::new();
        let directory = at::Dir::read_from(&self.directory)?;
        for entry in directory {
            cancel.check()?;
            let entry = entry?;
            if let Ok(name) = entry.file_name().to_str()
                && let Some(id) = name
                    .strip_prefix("v1-")
                    .and_then(|s| s.strip_suffix(".pawversion"))
                && valid_id(id)
            {
                ids.push(id.to_owned());
            }
        }
        Ok(ids)
    }

    pub(super) fn open_version(&self, id: &str) -> io::Result<File> {
        let name = filename(id)?;
        self.check()?;
        let before = at::statat(&self.directory, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        if !at::FileType::from_raw_mode(before.st_mode).is_file() {
            return Err(invalid());
        }
        let fd = at::openat(
            &self.directory,
            name.as_str(),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let file = File::from(fd);
        self.check_file(&name, &file)?;
        file.try_lock()?;
        Ok(file)
    }

    pub(super) fn verify_version(&self, row: &Row, file: &File) -> io::Result<()> {
        self.check_file(&filename(&row.id)?, file)
    }

    pub(super) fn remove(
        &self,
        row: &Row,
        file: &mut File,
        cancel: &Cancellation,
    ) -> io::Result<()> {
        let name = filename(&row.id)?;
        validate(file, row, cancel)?;
        cancel.check()?;
        self.check_file(&name, file)?;
        // A concurrent replacement between verification and rename must
        // never turn a stale selection into an unlink of an unrelated file.
        let held = format!(".expired-{}", crate::result_history::operation_id());
        at::renameat_with(
            &self.directory,
            name.as_str(),
            &self.directory,
            held.as_str(),
            RenameFlags::NOREPLACE,
        )?;
        let result = self.check_file(&held, file).and_then(|()| {
            at::unlinkat(&self.directory, held.as_str(), AtFlags::empty()).map_err(io::Error::from)
        });
        if result.is_err() {
            let _ = at::renameat_with(
                &self.directory,
                held.as_str(),
                &self.directory,
                name.as_str(),
                RenameFlags::NOREPLACE,
            );
        }
        result
    }

    pub(super) fn capture(
        &self,
        target: &Location,
        parent: Correspondence,
        size: u64,
        input: &mut impl Read,
        cancel: &Cancellation,
    ) -> io::Result<(Row, File)> {
        self.check()?;
        let id = crate::result_history::operation_id();
        let name = filename(&id)?;
        let draft = format!(".pending-{id}");
        let mut file = File::from(at::openat(
            &self.directory,
            draft.as_str(),
            OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDWR,
            Mode::from_raw_mode(0o600),
        )?);
        let result = (|| {
            file.try_lock()?;
            let digest = copy_bytes(input, &mut file, size, cancel)?;
            if input.read(&mut [0])? != 0 {
                return Err(invalid());
            }
            let created = crate::result_history::now();
            let manifest = Manifest {
                id: id.clone(),
                original: SavedLocation::from(target),
                parent,
                created,
                size,
                digest,
            };
            let encoded = serde_json::to_vec(&manifest).map_err(|_| invalid())?;
            if encoded.len() > MAX_MANIFEST {
                return Err(invalid());
            }
            let key: [u8; 32] = Sha256::digest(&encoded).into();
            file.write_all(&encoded)?;
            file.write_all(&key)?;
            file.write_all(&(encoded.len() as u32).to_le_bytes())?;
            file.write_all(MAGIC)?;
            file.sync_all()?;
            let row = Row {
                id,
                target: target.clone(),
                created,
                size,
                digest,
                parent,
                key,
            };
            validate(&mut file, &row, cancel)?;
            cancel.check()?;
            self.check_file(&draft, &file)?;
            at::renameat_with(
                &self.directory,
                draft.as_str(),
                &self.directory,
                name.as_str(),
                RenameFlags::NOREPLACE,
            )?;
            self.directory.sync_all()?;
            self.check_file(&name, &file)?;
            Ok(row)
        })();
        if result.is_err() && self.check_file(&draft, &file).is_ok() {
            let _ = at::unlinkat(&self.directory, draft.as_str(), AtFlags::empty());
        }
        result.map(|row| (row, file))
    }
}

pub(super) fn read_row(file: &mut File, id: &str) -> io::Result<Row> {
    let total = file.metadata()?.len();
    let payload_and_header = total.checked_sub(FOOTER).ok_or_else(invalid)?;
    file.seek(SeekFrom::Start(payload_and_header))?;
    let mut key = [0; 32];
    let mut length = [0; 4];
    let mut marker = [0; 8];
    file.read_exact(&mut key)?;
    file.read_exact(&mut length)?;
    file.read_exact(&mut marker)?;
    let length = u32::from_le_bytes(length) as usize;
    if &marker != MAGIC || length > MAX_MANIFEST {
        return Err(invalid());
    }
    let size = payload_and_header
        .checked_sub(length as u64)
        .ok_or_else(invalid)?;
    file.seek(SeekFrom::Start(size))?;
    let mut encoded = vec![0; length];
    file.read_exact(&mut encoded)?;
    if <[u8; 32]>::from(Sha256::digest(&encoded)) != key {
        return Err(invalid());
    }
    let meta: Manifest = serde_json::from_slice(&encoded).map_err(|_| invalid())?;
    if meta.id != id || meta.size != size || meta.created == 0 {
        return Err(invalid());
    }
    let target = meta.original.into_location().ok_or_else(invalid)?;
    if !super::valid_target(&target, meta.parent) {
        return Err(invalid());
    }
    file.rewind()?;
    Ok(Row {
        id: meta.id,
        target,
        key,
        created: meta.created,
        size,
        parent: meta.parent,
        digest: meta.digest,
    })
}

pub(super) fn validate(file: &mut File, row: &Row, cancel: &Cancellation) -> io::Result<()> {
    if read_row(file, &row.id)? != *row
        || copy_bytes(file, &mut io::sink(), row.size, cancel)? != row.digest
    {
        return Err(invalid());
    }
    file.rewind()
}
