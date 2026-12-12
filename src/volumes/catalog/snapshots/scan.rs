use super::{
    Error, Folder, Item, Kind, Measurement, Progress, Result, Store, Summary, Tree, MAX_ENTRIES,
    MAX_PATH, MAX_PATH_BYTES,
};
use rustix::fs::{fstat, openat, statat, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    mem::MaybeUninit,
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

fn flags() -> OFlags {
    OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY
}

fn opened(path: &Path, store: &Store) -> Result<(Folder, File)> {
    if !path.is_absolute() || path.as_os_str().len() > MAX_PATH {
        return Err(Error::Unavailable);
    }
    let dir = File::from(rustix::fs::open(path, flags(), Mode::empty())?);
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: dir is open and stat reserves space for the Darwin output structure.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: fstatfs initialized stat on successful return.
    let stat = unsafe { stat.assume_init() };
    if stat.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(Error::Unavailable);
    }
    let canonical = path.canonicalize()?;
    if canonical.starts_with(store.directory.canonicalize()?) || canonical.to_str().is_none() {
        return Err(Error::Unsafe);
    }
    let current = fs::symlink_metadata(&canonical)?;
    let meta = fstat(&dir)?;
    if !current.is_dir() || current.ino() != meta.st_ino || current.dev() != meta.st_dev as u64 {
        return Err(Error::Changed);
    }
    let volume = crate::vfs::collections::volume_uuid(crate::volumes::field(&stat.f_mntonname));
    Ok((
        Folder {
            path: canonical,
            volume,
            fallback_device: volume.is_none().then_some(current.dev()),
            inode: meta.st_ino,
            birth: (meta.st_birthtime, meta.st_birthtime_nsec),
        },
        dir,
    ))
}

pub(super) fn identify(path: &Path, store: &Store) -> Result<Folder> {
    opened(path, store).map(|(folder, _)| folder)
}

pub(super) fn verify(folder: &Folder, store: &Store) -> Result<()> {
    if identify(&folder.path, store).as_ref().ok() != Some(folder) {
        return Err(Error::Changed);
    }
    Ok(())
}

pub(super) fn read(folder: &Folder, store: &Store, progress: &Progress) -> Result<Measurement> {
    progress.check()?;
    let (observed, dir) = opened(&folder.path, store)?;
    if &observed != folder {
        return Err(Error::Changed);
    }
    let private = fs::symlink_metadata(&store.directory)?;
    let mut scan = Scan {
        progress,
        private: (private.dev(), private.ino()),
        paths: 0,
        nodes: Vec::new(),
    };
    if !scan.walk(&dir, Path::new(""), 0)? {
        // Never publish or compare a partial root as if the folder were empty.
        return Err(Error::Changed);
    }
    let mut tree = Tree::new();
    let mut unreadable = 0;
    for (path, item) in scan.nodes {
        progress.check()?;
        unreadable += usize::from(item.is_none());
        if tree.insert(path, item).is_some() {
            return Err(Error::Changed);
        }
    }
    verify(folder, store)?;
    Ok(Measurement {
        summary: Summary {
            version: 1,
            folder: folder.clone(),
            millis: chrono::Utc::now().timestamp_millis(),
            entries: tree.len(),
            unreadable,
        },
        tree,
    })
}

struct Scan<'a> {
    progress: &'a Progress,
    private: (u64, u64),
    paths: usize,
    nodes: Vec<(PathBuf, Option<Item>)>,
}

fn describe(meta: &Stat) -> Option<Item> {
    let kind = match FileType::from_raw_mode(meta.st_mode) {
        FileType::RegularFile => Kind::File,
        FileType::Directory => Kind::Folder,
        FileType::Symlink => Kind::Link,
        _ => return None,
    };
    Some(Item {
        kind,
        size: meta.st_size.try_into().ok()?,
        allocated: u64::try_from(meta.st_blocks).ok()?.checked_mul(512)?,
        inode: meta.st_ino,
        mode: meta.st_mode & 0o7777,
        modified: (meta.st_mtime, meta.st_mtime_nsec),
        changed: (meta.st_ctime, meta.st_ctime_nsec),
    })
}

fn same_dir(expected: &Stat, current: &Stat) -> bool {
    expected.st_dev == current.st_dev
        && expected.st_ino == current.st_ino
        && (
            expected.st_mtime,
            expected.st_mtime_nsec,
            expected.st_ctime,
            expected.st_ctime_nsec,
        ) == (
            current.st_mtime,
            current.st_mtime_nsec,
            current.st_ctime,
            current.st_ctime_nsec,
        )
}

impl Scan<'_> {
    fn walk(&mut self, dir: &File, prefix: &Path, depth: usize) -> Result<bool> {
        self.progress.check()?;
        if depth > 128 {
            return Err(Error::Limit);
        }
        let Ok(start) = fstat(dir) else {
            return Ok(false);
        };
        let Ok(entries) = Dir::read_from(dir) else {
            return Ok(false);
        };
        for entry in entries {
            self.progress.check()?;
            let Ok(entry) = entry else { return Ok(false) };
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            if self.progress.count.fetch_add(1, Ordering::Relaxed) >= MAX_ENTRIES {
                return Err(Error::Limit);
            }
            let path = prefix.join(name);
            self.paths += path.as_os_str().len();
            if path.as_os_str().len() > MAX_PATH || self.paths > MAX_PATH_BYTES {
                return Err(Error::Limit);
            }
            let index = self.nodes.len();
            self.nodes.push((path.clone(), None));
            let Ok(meta) = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            if meta.st_dev != start.st_dev || (meta.st_dev as u64, meta.st_ino) == self.private {
                continue;
            }
            let Some(item) = describe(&meta) else {
                continue;
            };
            if item.kind == Kind::Folder {
                let Ok(child) = openat(dir, name, flags(), Mode::empty()) else {
                    continue;
                };
                if !fstat(&child).is_ok_and(|opened| same_dir(&meta, &opened)) {
                    continue;
                }
                if !self.walk(&File::from(child), &path, depth + 1)?
                    || !statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)
                        .is_ok_and(|now| same_dir(&meta, &now))
                {
                    // One incomplete parent represents the entire unknown range.
                    self.nodes.truncate(index + 1);
                    continue;
                }
            }
            self.nodes[index].1 = Some(item);
        }
        Ok(fstat(dir).is_ok_and(|end| same_dir(&start, &end)))
    }
}
