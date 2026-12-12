//! Private, session-independent snapshots of names. A saved path is display-only.
mod scan;
pub(crate) mod snapshots;
#[cfg(test)]
mod tests;

use crate::name_match::normalize;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

const MAX_DISKS: usize = 128;
const MAX_ENTRIES: usize = 2_000_000;
const MAX_BYTES: u64 = 256 << 20;
const MAX_PATH: usize = 4096;
const HEADER: usize = 4096;
const SUFFIX: &str = ".pcidx";
pub(crate) const MAX_RESULTS: usize = 1000;

type Id = [u8; 16];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    pub(crate) uuid: Id,
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(super) fsid: [i32; 2],
    pub(super) device: CString,
    pub(super) media_id: u64,
}

#[derive(Default)]
pub(crate) struct Progress {
    cancelled: AtomicBool,
    count: AtomicUsize,
}

impl Progress {
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub(crate) fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub(crate) fn count(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), Error> {
        if self.stopped() {
            Err(Error::Stopped)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug)]
pub(crate) enum Error {
    Stopped,
    Unavailable,
    Ambiguous,
    Changed,
    Busy,
    Unsafe,
    Invalid,
    Limit,
    Full,
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<rustix::io::Errno> for Error {
    fn from(value: rustix::io::Errno) -> Self {
        Self::Io(value.into())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Summary {
    version: u8,
    uuid: Id,
    pub(crate) name: String,
    pub(crate) indexed: i64,
    pub(crate) entries: usize,
    pub(crate) skipped: usize,
    digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Revision {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub(crate) uuid: Id,
    pub(crate) revision: Revision,
    pub(crate) summary: Option<Summary>,
}

pub(crate) struct Hit {
    pub(crate) row: usize,
    pub(crate) path: PathBuf,
    pub(crate) folder: bool,
}

#[derive(Default)]
pub(crate) struct Report {
    pub(crate) rows: Vec<Row>,
    pub(crate) hits: Vec<Hit>,
    pub(crate) matches: usize,
}

pub(crate) enum Request {
    List,
    Search(String),
    Index(Target, Option<Revision>),
    Update(Row),
    Delete(Row),
}

fn filename(id: Id) -> String {
    format!("{:032x}{SUFFIX}", u128::from_be_bytes(id))
}

fn owner_only(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid reads the effective user ID without any pointer arguments.
    meta.mode() & 0o077 == 0 && meta.uid() == unsafe { libc::geteuid() }
}

fn private_file(file: &File) -> Result<Revision, Error> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || !owner_only(&meta) {
        return Err(Error::Unsafe);
    }
    Ok(Revision {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.len(),
        changed: (meta.ctime(), meta.ctime_nsec()),
    })
}

fn open_index(path: &Path) -> Result<(File, Revision), Error> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let revision = private_file(&file)?;
    Ok((file, revision))
}

struct Store {
    directory: PathBuf,
    _lock: File,
}

impl Store {
    fn open(directory: PathBuf) -> Result<Self, Error> {
        let parent = directory.parent().ok_or(Error::Unsafe)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        if !fs::symlink_metadata(parent)?.is_dir() {
            return Err(Error::Unsafe);
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir() || !owner_only(&metadata) {
            return Err(Error::Unsafe);
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(false)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(directory.join("catalog.lock"))?;
        private_file(&lock)?;
        lock.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => Error::Busy,
            fs::TryLockError::Error(error) => Error::Io(error),
        })?;
        Ok(Self {
            directory,
            _lock: lock,
        })
    }

    fn inventory(&self, progress: &Progress) -> Result<Vec<Row>, Error> {
        let mut rows = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            progress.check()?;
            let entry = entry?;
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            let Some(stem) = name.strip_suffix(SUFFIX) else {
                continue;
            };
            let Ok(key) = u128::from_str_radix(stem, 16) else {
                continue;
            };
            let uuid = key.to_be_bytes();
            if filename(uuid) != name {
                continue;
            }
            if rows.len() >= MAX_DISKS {
                return Err(Error::Full);
            }
            let (mut file, revision) = open_index(&entry.path())?;
            let summary = read_header(&mut file, uuid, revision.size).ok();
            rows.push(Row {
                uuid,
                revision,
                summary,
            });
        }
        rows.sort_by(|a, b| {
            let name = |row: &Row| {
                row.summary
                    .as_ref()
                    .map(|h| normalize(&h.name).into_owned())
            };
            name(a).cmp(&name(b)).then(a.uuid.cmp(&b.uuid))
        });
        Ok(rows)
    }

    fn verify(&self, id: Id, expected: Option<Revision>) -> Result<(), Error> {
        match open_index(&self.directory.join(filename(id))) {
            Ok((_, current)) if Some(current) == expected => Ok(()),
            Err(Error::Io(error))
                if expected.is_none() && error.kind() == io::ErrorKind::NotFound =>
            {
                Ok(())
            }
            _ => Err(Error::Changed),
        }
    }

    fn publish(
        &self,
        target: &Target,
        expected: Option<Revision>,
        root: &File,
        progress: &Progress,
        recheck: impl FnOnce() -> Result<(), Error>,
    ) -> Result<Row, Error> {
        let mut pending = tempfile::NamedTempFile::new_in(&self.directory)?;
        private_file(pending.as_file())?;
        let mut writer = BufWriter::new(pending.as_file_mut());
        writer.write_all(&[0; HEADER])?;
        let mut summary = scan::walk(target, root, &mut writer, progress)?;
        writer.flush()?;
        drop(writer);
        summary.indexed = chrono::Utc::now().timestamp();
        let data = serde_json::to_vec(&summary).map_err(|_| Error::Invalid)?;
        if data.len() > HEADER {
            return Err(Error::Limit);
        }
        let mut header = [b' '; HEADER];
        header[..data.len()].copy_from_slice(&data);
        let file = pending.as_file_mut();
        file.rewind()?;
        file.write_all(&header)?;
        file.sync_all()?;
        progress.check()?;
        recheck()?;
        self.verify(target.uuid, expected)?;
        progress.check()?;
        let path = self.directory.join(filename(target.uuid));
        let file = if expected.is_some() {
            pending.persist(path)
        } else {
            pending.persist_noclobber(path)
        }
        .map_err(|e| Error::Io(e.error))?;
        Ok(Row {
            uuid: target.uuid,
            revision: private_file(&file)?,
            summary: Some(summary),
        })
    }

    fn run(&self, request: Request, progress: &Progress) -> Result<Report, Error> {
        let mut report = Report {
            rows: self.inventory(progress)?,
            ..Default::default()
        };
        match request {
            Request::List => (),
            Request::Search(query) => {
                let query = normalize(query.trim());
                for (index, row) in report.rows.iter_mut().enumerate() {
                    progress.check()?;
                    let Some(header) = &row.summary else { continue };
                    let (file, current) = open_index(&self.directory.join(filename(row.uuid)))?;
                    if current != row.revision {
                        return Err(Error::Changed);
                    }
                    let start = report.hits.len();
                    match search(file, header, &query, progress, index, &mut report.hits) {
                        Ok(count) => report.matches += count,
                        Err(Error::Invalid) => {
                            report.hits.truncate(start);
                            row.summary = None;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Request::Delete(row) => {
                self.verify(row.uuid, Some(row.revision))?;
                progress.check()?;
                fs::remove_file(self.directory.join(filename(row.uuid)))?;
                report.rows.retain(|entry| entry.uuid != row.uuid);
            }
            action => {
                let (uuid, selected, expected) = match action {
                    Request::Index(target, previous) => (target.uuid, Some(target), previous),
                    Request::Update(row) => (row.uuid, None, Some(row.revision)),
                    _ => unreachable!(),
                };
                if expected.is_none() && report.rows.len() >= MAX_DISKS {
                    return Err(Error::Full);
                }
                self.verify(uuid, expected)?;
                let target = scan::resolve(uuid, selected.as_ref())?;
                let root = scan::open(&target)?;
                let row = self.publish(&target, expected, &root, progress, || {
                    scan::resolve(uuid, Some(&target))?;
                    scan::verify_mount(&root, &target)
                })?;
                report.rows.retain(|old| old.uuid != uuid);
                report.rows.insert(0, row);
            }
        }
        Ok(report)
    }
}

pub(crate) fn run(request: Request, progress: &Progress) -> Result<Report, Error> {
    // Unit tests use Store::open with a disposable directory instead of the real profile.
    if cfg!(test) {
        return Err(Error::Unsafe);
    }
    let data = dirs::data_local_dir().ok_or(Error::Unsafe)?;
    Store::open(data.join("PawCommander/Volume Catalogs"))?.run(request, progress)
}

fn read_header(file: &mut File, uuid: Id, size: u64) -> Result<Summary, Error> {
    if !(HEADER as u64..=MAX_BYTES).contains(&size) {
        return Err(Error::Invalid);
    }
    let mut buffer = [0; HEADER];
    file.read_exact(&mut buffer)?;
    let value: Summary = serde_json::from_slice(&buffer).map_err(|_| Error::Invalid)?;
    if value.version != 1
        || value.uuid != uuid
        || value.entries > MAX_ENTRIES
        || value.indexed < 0
        || chrono::DateTime::from_timestamp(value.indexed, 0).is_none()
    {
        return Err(Error::Invalid);
    }
    Ok(value)
}

fn search(
    mut file: File,
    header: &Summary,
    query: &str,
    progress: &Progress,
    row: usize,
    hits: &mut Vec<Hit>,
) -> Result<usize, Error> {
    file.seek(io::SeekFrom::Start(HEADER as u64))?;
    let mut reader = BufReader::new(file);
    let mut digest = Sha256::new();
    let mut path = [0u8; MAX_PATH];
    let mut count = 0;
    for _ in 0..header.entries {
        progress.check()?;
        let mut prefix = [0u8; 2];
        reader.read_exact(&mut prefix).map_err(|_| Error::Invalid)?;
        let code = u16::from_le_bytes(prefix);
        let len = usize::from(code & 0x7fff);
        let folder = code & 0x8000 != 0;
        if !(1..=MAX_PATH).contains(&len) {
            return Err(Error::Invalid);
        }
        let raw = &mut path[..len];
        reader.read_exact(raw).map_err(|_| Error::Invalid)?;
        digest.update(prefix);
        digest.update(&*raw);
        let relative = Path::new(OsStr::from_bytes(raw));
        if raw.contains(&0)
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(Error::Invalid);
        }
        progress.count.fetch_add(1, Ordering::Relaxed);
        if normalize(&relative.to_string_lossy()).contains(query) {
            count += 1;
            if hits.len() < MAX_RESULTS {
                hits.push(Hit {
                    row,
                    path: relative.to_owned(),
                    folder,
                });
            }
        }
    }
    let actual: [u8; 32] = digest.finalize().into();
    if actual != header.digest || reader.read(&mut [0])? != 0 {
        return Err(Error::Invalid);
    }
    Ok(count)
}
