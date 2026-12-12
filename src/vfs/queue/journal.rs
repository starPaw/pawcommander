//! A locked manifest is immutable. A 32-byte claim cell for every normalized
//! root is changed and synced before its first possible mutation. A torn cell,
//! short file, bad digest or unknown schema disables the entire record.
use super::{invalid, Manifest, Offer, TransferError, MAX_MANIFEST, MAX_ROOTS};
use crate::{
    file_error::{RecoveryRecordError, RecoveryRecordProblem},
    recovery::{self, LockedRecord},
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, OpenOptions, TryLockError};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const PREFIX: &str = "queue-v1-";
const MAGIC: &[u8; 8] = b"PAWQUE1\n";
const HEADER: usize = 44;
const MAX_FILE: usize = HEADER + MAX_MANIFEST + MAX_ROOTS * 32;
const MAX_REPORT: usize = 16 * 1024 * 1024;

pub(super) struct Record {
    pub(super) manifest: Manifest,
    pub(super) remaining: BTreeSet<usize>,
    lock: LockedRecord,
    path: PathBuf,
    fingerprint: [u8; 32],
    offset: usize,
    salt: [u8; 32],
}

fn cell(salt: &[u8; 32], index: usize, claimed: bool) -> [u8; 32] {
    Sha256::new()
        .chain_update(salt)
        .chain_update((index as u64).to_le_bytes())
        .chain_update([u8::from(claimed)])
        .finalize()
        .into()
}

fn directory(path: &Path, create: bool) -> Result<bool, TransferError> {
    if create {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|_| invalid())?;
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && private(&meta) => Ok(true),
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(invalid()),
    }
}

fn private(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    meta.uid() == uid && meta.mode() & 0o077 == 0
}

pub(super) fn write(root: &Path, manifest: Manifest) -> Result<Record, TransferError> {
    if !manifest.valid() {
        return Err(invalid());
    }
    let path = root.join("queue-v1");
    directory(&path, true)?;
    let raw = serde_json::to_vec(&manifest).map_err(|_| invalid())?;
    if raw.len() > MAX_MANIFEST {
        return Err(super::unsupported());
    }
    let mut buffer = Vec::with_capacity(HEADER + raw.len() + 32 * manifest.roots.len());
    buffer.extend(MAGIC);
    buffer.extend((raw.len() as u32).to_le_bytes());
    let salt: [u8; 32] = Sha256::digest(&raw).into();
    buffer.extend(salt);
    buffer.extend(raw);
    let offset = buffer.len();
    let remaining = (0..manifest.roots.len()).collect::<BTreeSet<_>>();
    for &index in &remaining {
        buffer.extend(cell(&salt, index, false));
    }
    let fingerprint = Sha256::digest(&buffer).into();
    let (lock, path) = recovery::store_record(&path, PREFIX, &[&buffer]).map_err(|_| invalid())?;
    Ok(Record {
        manifest,
        remaining,
        lock,
        path,
        fingerprint,
        offset,
        salt,
    })
}

fn open(path: &Path) -> Result<Option<Record>, TransferError> {
    let parent = path.parent().ok_or_else(invalid)?;
    if !directory(parent, false)?
        || !path
            .file_name()
            .is_some_and(|name| recovery::record_name_matches(name, PREFIX))
    {
        return Err(invalid());
    }
    let candidate = fs::symlink_metadata(path).map_err(|_| invalid())?;
    if !private(&candidate)
        || !candidate.is_file()
        || candidate.nlink() != 1
        || candidate.len() > MAX_FILE as u64
    {
        return Err(invalid());
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| invalid())?;
    let meta = file.metadata().map_err(|_| invalid())?;
    if (candidate.dev(), candidate.ino()) != (meta.dev(), meta.ino())
        || !private(&meta)
        || !meta.is_file()
        || meta.nlink() != 1
        || meta.len() > MAX_FILE as u64
    {
        return Err(invalid());
    }
    let lock = match LockedRecord::try_lock(file) {
        Ok(lock) => lock,
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(_) => return Err(invalid()),
    };
    recovery::check_record_identity(lock.as_file(), path).map_err(|_| invalid())?;
    let mut raw = Vec::new();
    lock.as_file()
        .take((MAX_FILE + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| invalid())?;
    if raw.len() < HEADER || raw.len() > MAX_FILE || &raw[..8] != MAGIC {
        return Err(invalid());
    }
    let len = u32::from_le_bytes(raw[8..12].try_into().map_err(|_| invalid())?) as usize;
    let offset = HEADER + len;
    if len > MAX_MANIFEST || raw.len() < offset {
        return Err(invalid());
    }
    let salt: [u8; 32] = Sha256::digest(&raw[HEADER..offset]).into();
    if raw[12..HEADER] != salt {
        return Err(invalid());
    }
    let manifest: Manifest = serde_json::from_slice(&raw[HEADER..offset]).map_err(|_| invalid())?;
    if !manifest.valid() || raw.len() != offset + 32 * manifest.roots.len() {
        return Err(invalid());
    }
    let mut remaining = BTreeSet::new();
    for (index, &marker) in raw[offset..].as_chunks::<32>().0.iter().enumerate() {
        if marker == cell(&salt, index, false) {
            remaining.insert(index);
        } else if marker != cell(&salt, index, true) {
            return Err(invalid());
        }
    }
    Ok(Some(Record {
        manifest,
        remaining,
        lock,
        path: path.to_owned(),
        fingerprint: Sha256::digest(raw).into(),
        offset,
        salt,
    }))
}

pub(super) fn reopen(offer: &Offer) -> Result<Record, TransferError> {
    let record = open(&offer.path)?.ok_or_else(invalid)?;
    if record.fingerprint != offer.stamp {
        return Err(invalid());
    }
    Ok(record)
}

impl Record {
    pub(super) fn claim(&mut self, index: usize) -> Result<(), TransferError> {
        if !self.remaining.contains(&index) {
            return Err(invalid());
        }
        let file = self.lock.as_file();
        recovery::check_record_identity(file, &self.path).map_err(|_| invalid())?;
        let offset = (self.offset + 32 * index) as u64;
        let mut old = [0; 32];
        file.read_exact_at(&mut old, offset)
            .map_err(|_| invalid())?;
        if old != cell(&self.salt, index, false) {
            return Err(invalid());
        }
        let marker = cell(&self.salt, index, true);
        file.write_all_at(&marker, offset)
            .and_then(|_| file.sync_all())
            .map_err(|_| invalid())?;
        file.read_exact_at(&mut old, offset)
            .map_err(|_| invalid())?;
        if old != marker {
            return Err(invalid());
        }
        recovery::check_record_identity(file, &self.path).map_err(|_| invalid())?;
        self.remaining.remove(&index);
        Ok(())
    }

    pub(super) fn remove(self) -> Result<(), TransferError> {
        recovery::remove_record(self.lock.as_file(), &self.path).map_err(|_| invalid())
    }
}

pub(crate) fn scan(root: &Path) -> (Vec<Offer>, Vec<RecoveryRecordError>) {
    let directory_path = root.join("queue-v1");
    let mut offers = Vec::new();
    let mut errors = Vec::new();
    let issue = |path: &Path| RecoveryRecordError::new(path, RecoveryRecordProblem::InvalidProof);
    match directory(&directory_path, false) {
        Ok(false) => return (offers, errors),
        Ok(true) => {}
        Err(_) => return (offers, vec![issue(&directory_path)]),
    }
    let Ok(items) = fs::read_dir(&directory_path) else {
        return (offers, vec![issue(&directory_path)]);
    };
    let mut total = 0;
    for (index, item) in items.enumerate() {
        if index >= 512 {
            errors.push(RecoveryRecordError::new(
                &directory_path,
                RecoveryRecordProblem::ScanLimit(512),
            ));
            break;
        }
        let Ok(item) = item else {
            errors.push(issue(&directory_path));
            continue;
        };
        if !recovery::record_name_matches(&item.file_name(), PREFIX) {
            continue;
        }
        match open(&item.path()) {
            Ok(Some(record)) => {
                total += record.offset;
                if total > MAX_REPORT {
                    errors.push(RecoveryRecordError::new(
                        &directory_path,
                        RecoveryRecordProblem::ReportLimit(MAX_REPORT),
                    ));
                    break;
                }
                // A crash after the last claim leaves no replayable work.
                if !record.remaining.is_empty() {
                    offers.push(Offer {
                        path: record.path,
                        stamp: record.fingerprint,
                        manifest: record.manifest,
                        remaining: record.remaining.into_iter().collect(),
                    });
                }
            }
            Ok(None) => {}
            Err(_) => errors.push(issue(&item.path())),
        }
    }
    offers.sort_by_key(|offer| offer.manifest.created);
    (offers, errors)
}
