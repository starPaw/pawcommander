//! Bounded descriptor-relative snapshots. Never descend into links or other
//! volumes. Reconfirm folder identities when opening the selected files later.
use super::{limit, Folder};
use crate::{
    operations::{Progress, TransferError},
    vfs::{
        compatible_names::photo_key,
        guarded_directory::{stale, Directory},
        read_scope::{local_subdirectory, visit_local_entries},
    },
};
use rustix::fs::{fstat, FileType, Stat};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
};

const LIMIT: usize = 100_000;
const LEVELS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Identity {
    device: libc::dev_t,
    inode: libc::ino_t,
}
impl Identity {
    fn of(meta: &Stat) -> Self {
        Self {
            device: meta.st_dev,
            inode: meta.st_ino,
        }
    }
    pub(super) fn directory(directory: &Directory) -> Result<Self, TransferError> {
        directory.verify()?;
        let meta = fstat(
            directory
                .descriptor
                .as_ref()
                .ok_or_else(|| stale(&directory.location))?,
        )
        .map_err(io::Error::from)?;
        Ok(Self::of(&meta))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version {
    id: Identity,
    mode: libc::mode_t,
    bytes: i64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Version {
    fn of(meta: &Stat) -> Self {
        Self {
            id: Identity::of(meta),
            mode: meta.st_mode,
            bytes: meta.st_size,
            modified: (meta.st_mtime, meta.st_mtime_nsec),
            changed: (meta.st_ctime, meta.st_ctime_nsec),
        }
    }
    fn kind(&self) -> FileType {
        FileType::from_raw_mode(self.mode)
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Tree {
    entries: BTreeMap<PathBuf, Version>,
    aliases: HashSet<PathBuf>,
    root: Identity,
}
fn descriptor(folder: &Folder) -> Result<&OwnedFd, TransferError> {
    folder
        .directory
        .descriptor
        .as_ref()
        .ok_or_else(|| stale(folder.path()))
}

fn folded(path: &Path) -> PathBuf {
    path.with_file_name(photo_key(path.file_name().unwrap_or_default()))
}

impl Tree {
    pub(super) fn read(
        folder: &Folder,
        source: bool,
        progress: &mut Progress,
    ) -> Result<Self, TransferError> {
        folder.verify()?;
        let fd = descriptor(folder)?;
        let cancel = progress.cancellation().pausable_scan();
        let top = Version::of(&fstat(fd).map_err(io::Error::from)?);
        let mut entries = BTreeMap::new();
        let mut aliases = HashSet::new();
        let mut path_budget = 16usize * 1024 * 1024;
        let mut seen = HashSet::from([top.id]);
        let mut todo = vec![(PathBuf::new(), top, 0usize)];
        entries.insert(PathBuf::new(), top);
        while let Some((parent, expected, depth)) = todo.pop() {
            progress.checkpoint()?;
            let location = folder.path().join(&parent);
            progress.item(location.path());
            if depth > LEVELS {
                return Err(limit());
            }
            let held = local_subdirectory(fd, &parent, &cancel)?;
            let dir = held.as_ref().unwrap_or(fd);
            if Version::of(&fstat(dir).map_err(io::Error::from)?) != expected {
                return Err(stale(&location));
            }
            visit_local_entries(&location, dir, &cancel, |name, meta| {
                if entries.len() > LIMIT {
                    return Err(limit());
                }
                let state = Version::of(&meta.map_err(io::Error::from)?);
                let path = parent.join(name);
                path_budget = path_budget
                    .checked_sub(path.as_os_str().len())
                    .ok_or_else(limit)?;
                if state.kind() == FileType::Directory
                    && !crate::vfs::duplicates::is_staging_directory(name)
                    && state.id.device == top.id.device
                    && !(source && name.as_encoded_bytes().starts_with(b"."))
                {
                    if !seen.insert(state.id) {
                        return Err(stale(&location));
                    }
                    todo.push((path.clone(), state, depth + 1));
                }
                if !source {
                    aliases.insert(folded(&path));
                }
                entries.insert(path, state);
                Ok(())
            })?;
        }
        folder.verify()?;
        Ok(Self {
            entries,
            aliases,
            root: top.id,
        })
    }

    pub(super) fn contains_directory(&self, id: Identity) -> bool {
        self.entries
            .values()
            .any(|entry| entry.id == id && entry.kind() == FileType::Directory)
    }

    pub(super) fn id(&self, path: &Path) -> Option<Identity> {
        self.entries
            .get(path)
            .filter(|e| e.kind() == FileType::Directory && e.id.device == self.root.device)
            .map(|e| e.id)
    }

    pub(super) fn file_folders(&self) -> BTreeSet<&Path> {
        self.entries
            .iter()
            .filter(|(_, e)| e.kind() == FileType::RegularFile && e.id.device == self.root.device)
            .filter_map(|(path, _)| path.parent())
            .collect()
    }
    pub(super) fn files(&self) -> impl Iterator<Item = (&Path, u64)> {
        self.entries.iter().filter_map(|(path, e)| {
            (e.kind() == FileType::RegularFile && e.id.device == self.root.device)
                .then(|| {
                    u64::try_from(e.bytes)
                        .ok()
                        .map(|size| (path.as_path(), size))
                })
                .flatten()
        })
    }

    pub(super) fn modified(&self, path: &Path) -> Option<i64> {
        self.entries.get(path).map(|e| e.modified.0)
    }

    /// Missing suffixes are allowed. Existing aliases and non-directory
    /// components always block the assignment.
    pub(super) fn blocked(&self, path: &Path) -> bool {
        path.ancestors()
            .filter(|p| !p.as_os_str().is_empty())
            .any(|p| self.id(p).is_none() && self.aliases.contains(&folded(p)))
    }

    pub(super) fn open(
        &self,
        folder: &Folder,
        path: &Path,
        progress: &mut Progress,
    ) -> Result<Folder, TransferError> {
        let id = self.id(path).ok_or_else(|| stale(folder.path()))?;
        open_known(folder, path, id, progress)
    }
}

pub(super) fn open_known(
    folder: &Folder,
    path: &Path,
    expected: Identity,
    progress: &mut Progress,
) -> Result<Folder, TransferError> {
    folder.verify()?;
    let cancel = progress.cancellation().pausable_scan();
    let fd = descriptor(folder)?;
    let held = local_subdirectory(fd, path, &cancel)?;
    let stat = fstat(held.as_ref().unwrap_or(fd)).map_err(io::Error::from)?;
    if Identity::of(&stat) != expected {
        return Err(stale(folder.path()));
    }
    let child = Folder::open(&folder.path().join(path))?;
    if Identity::directory(&child.directory)? != expected {
        return Err(stale(child.path()));
    }
    Ok(child)
}
