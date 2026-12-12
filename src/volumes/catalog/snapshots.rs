//! Dated, immutable folder measurements. A persisted path never authorizes a scan.
mod scan;
mod storage;
#[cfg(test)]
mod tests;
pub(crate) mod usage;

use super::{Error, Progress, Revision, Store};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const MAX_SNAPSHOTS: usize = 128;
const MAX_ENTRIES: usize = 250_000;
const MAX_BYTES: u64 = 128 << 20;
const MAX_PATH: usize = 4096;
const MAX_PATH_BYTES: usize = 32 << 20;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Folder {
    pub(crate) path: PathBuf,
    volume: Option<[u8; 16]>,
    fallback_device: Option<u64>,
    inode: u64,
    birth: (i64, i64),
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Summary {
    version: u8,
    pub(crate) folder: Folder,
    pub(crate) millis: i64,
    pub(crate) entries: usize,
    pub(crate) unreadable: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub(crate) id: String,
    revision: Revision,
    pub(crate) summary: Option<Summary>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) enum Kind {
    File,
    Folder,
    Link,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Item {
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    pub(crate) modified: (i64, i64),
    pub(crate) mode: u16,
    inode: u64,
    // Darwin st_blocks uses 512-byte blocks. Keep inode as well, so future
    // per-directory measurements can count hard-linked files just once.
    allocated: u64,
    changed: (i64, i64),
}

// None marks an unreadable object or the root of a partially observed subtree.
// Keep raw path bytes, not a normalized or lossy display string, as the key.
type Tree = BTreeMap<PathBuf, Option<Item>>;

struct Measurement {
    summary: Summary,
    tree: Tree,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Group {
    Added,
    Missing,
    Modified,
    Unreadable,
}

pub(crate) struct Difference {
    pub(crate) path: PathBuf,
    pub(crate) before: Option<Item>,
    pub(crate) after: Option<Item>,
}

pub(crate) struct Changes {
    pub(crate) before: i64,
    pub(crate) after: i64,
    pub(crate) groups: [Vec<Difference>; 4],
}

impl Changes {
    fn between(old: Measurement, new: Measurement, progress: &Progress) -> Result<Self> {
        if old.summary.folder != new.summary.folder {
            return Err(Error::Changed);
        }
        let mut changes = Self {
            before: old.summary.millis,
            after: new.summary.millis,
            groups: Default::default(),
        };
        let mut old = old.tree.into_iter().peekable();
        let mut new = new.tree.into_iter().peekable();
        let mut hidden: Option<PathBuf> = None;
        loop {
            progress.check()?;
            // Path order treats each subtree as one contiguous range.
            let order = match (old.peek(), new.peek()) {
                (Some((a, _)), Some((b, _))) => a.cmp(b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => break,
            };
            let (path, before, after) = match order {
                Ordering::Less => {
                    let (path, item) = old.next().ok_or(Error::Invalid)?;
                    (path, Some(item), None)
                }
                Ordering::Greater => {
                    let (path, item) = new.next().ok_or(Error::Invalid)?;
                    (path, None, Some(item))
                }
                Ordering::Equal => {
                    let (path, before) = old.next().ok_or(Error::Invalid)?;
                    let (_, after) = new.next().ok_or(Error::Invalid)?;
                    (path, Some(before), Some(after))
                }
            };
            if hidden
                .as_ref()
                .is_some_and(|parent| path.starts_with(parent))
            {
                continue;
            }
            hidden = None;
            let group = match (before, after) {
                (Some(None), _) | (_, Some(None)) => {
                    hidden = Some(path.clone());
                    Group::Unreadable
                }
                (None, Some(_)) => Group::Added,
                (Some(_), None) => Group::Missing,
                (Some(a), Some(b)) if a != b => Group::Modified,
                _ => continue,
            };
            changes.groups[group as usize].push(Difference {
                path,
                before: before.flatten(),
                after: after.flatten(),
            });
        }
        Ok(changes)
    }
}

#[derive(Default)]
pub(crate) struct Report {
    pub(crate) current: Option<Folder>,
    pub(crate) rows: Vec<Row>,
    pub(crate) changes: Option<Changes>,
    pub(crate) trend: Option<usage::Trend>,
}

pub(crate) enum Request {
    List(Option<PathBuf>),
    Save(Folder),
    Compare(Folder, Box<Row>),
    Delete(Box<Row>),
    Usage(Box<Row>, usage::Period),
}

fn run_in(store: &Store, request: Request, progress: &Progress) -> Result<Report> {
    let mut report = Report {
        rows: storage::inventory(store, progress)?,
        ..Report::default()
    };
    match request {
        Request::List(path) => {
            // Deletion and inventory must remain usable with a missing disk.
            report.current = path
                .as_deref()
                .and_then(|path| scan::identify(path, store).ok());
        }
        Request::Save(folder) => {
            if report.rows.len() >= MAX_SNAPSHOTS {
                return Err(Error::Full);
            }
            let measurement = scan::read(&folder, store, progress)?;
            let row = storage::publish(store, measurement, progress)?;
            report.rows.insert(0, row);
            report.current = Some(folder);
        }
        Request::Compare(folder, row) => {
            let old = storage::load(store, &row, progress)?;
            if old.summary.folder != folder {
                return Err(Error::Changed);
            }
            let new = scan::read(&folder, store, progress)?;
            report.changes = Some(Changes::between(old, new, progress)?);
            report.current = Some(folder);
        }
        Request::Usage(row, period) => {
            report.trend = Some(usage::read(store, &report.rows, row, period, progress)?);
        }
        Request::Delete(row) => {
            storage::remove(store, &row, progress)?;
            report.rows.retain(|other| other.id != row.id);
        }
    }
    Ok(report)
}

pub(crate) fn run(request: Request, progress: &Progress) -> Result<Report> {
    if cfg!(test) {
        return Err(Error::Unsafe);
    }
    let data = dirs::data_local_dir().ok_or(Error::Unsafe)?;
    let store = Store::open(data.join("PawCommander/Folder Snapshots"))?;
    run_in(&store, request, progress)
}

fn relative(bytes: &[u8]) -> Result<&Path> {
    if bytes.len() > MAX_PATH
        || bytes.contains(&0)
        || bytes
            .split(|&v| v == b'/')
            .any(|part| matches!(part, b"" | b"." | b".."))
    {
        return Err(Error::Invalid);
    }
    Ok(Path::new(OsStr::from_bytes(bytes)))
}
