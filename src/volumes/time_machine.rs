//! Read a file chosen inside a mounted Time Machine backup. Never mount a
//! snapshot, ask for privileges, or infer a source volume from a live file.
mod restore;
#[cfg(test)]
mod tests;

use chrono::NaiveDateTime;
pub(crate) use restore::{prepare, restore, Plan};
use rustix::fs::{fstat, openat, statat, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

const MAX_BACKUPS: usize = 4096;
const MAX_ENTRIES: usize = 16384;
const MAX_PATH: usize = 4096;
const APFS_BASE: &str = "/Volumes/.timemachine";

#[derive(Default)]
pub(crate) struct Progress {
    cancel: AtomicBool,
    completed: AtomicU64,
    verifying: AtomicBool,
}

impl Progress {
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub(crate) fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub(crate) fn verifying(&self) -> bool {
        self.verifying.load(Ordering::Acquire)
    }
    pub(crate) fn count(&self) -> u64 {
        self.completed.load(Ordering::Relaxed)
    }
    fn check(&self) -> Result<()> {
        if self.stopped() {
            Err(Error::Stopped)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    ChooseBackup,
    Offline,
    Access,
    Unsafe,
    WrongKind,
    Changed,
    Exists,
    Destination,
    Limit,
    Full,
    Fork,
    Verification,
    Cleanup,
    Published,
    Stopped,
    Io,
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        match err.raw_os_error() {
            Some(libc::ENOENT | libc::ENODEV | libc::ENXIO | libc::ESTALE) => Self::Offline,
            Some(libc::EPERM | libc::EACCES) => Self::Access,
            Some(libc::ENOTDIR | libc::ELOOP) => Self::Unsafe,
            Some(libc::ENOSPC | libc::EDQUOT) => Self::Full,
            Some(libc::EEXIST) => Self::Exists,
            Some(libc::EROFS) => Self::Destination,
            _ => Self::Io,
        }
    }
}

impl From<rustix::io::Errno> for Error {
    fn from(err: rustix::io::Errno) -> Self {
        io::Error::from(err).into()
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scheme {
    Hfs,
    Apfs,
}

#[derive(Debug, Clone)]
struct Layout {
    scheme: Scheme,
    machine: PathBuf,
    stamp: NaiveDateTime,
    item: PathBuf,
}

fn strict_path(path: &Path) -> bool {
    let raw = path.as_os_str().as_bytes();
    path.is_absolute()
        && raw.len() <= MAX_PATH
        && !raw.contains(&0)
        && (raw == b"/"
            || raw[1..]
                .split(|&v| v == b'/')
                .all(|c| !matches!(c, b"" | b"." | b"..")))
        && path.components().count() <= 160
}

fn timestamp(name: &OsStr, scheme: Scheme) -> Option<NaiveDateTime> {
    let raw = name.to_str()?;
    let raw = match scheme {
        Scheme::Apfs => raw.strip_suffix(".backup")?,
        Scheme::Hfs => raw,
    };
    if raw.len() != 17 || !raw.is_ascii() {
        return None;
    }
    let date = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d-%H%M%S").ok()?;
    (date.format("%Y-%m-%d-%H%M%S").to_string() == raw).then_some(date)
}

impl Layout {
    fn parse(path: &Path) -> Result<Self> {
        if !strict_path(path) {
            return Err(Error::ChooseBackup);
        }
        let (scheme, machine) = if let Ok(remainder) = path.strip_prefix(APFS_BASE) {
            let disk = remainder.iter().next().ok_or(Error::ChooseBackup)?;
            (Scheme::Apfs, Path::new(APFS_BASE).join(disk))
        } else {
            let mut cursor = PathBuf::new();
            for component in path.iter() {
                cursor.push(component);
                if component == "Backups.backupdb" {
                    break;
                }
            }
            if cursor.file_name() != Some(OsStr::new("Backups.backupdb")) {
                return Err(Error::ChooseBackup);
            }
            let machine = path
                .strip_prefix(&cursor)
                .ok()
                .and_then(|r| r.iter().next())
                .ok_or(Error::ChooseBackup)?;
            (Scheme::Hfs, cursor.join(machine))
        };
        let mut tail = path
            .strip_prefix(&machine)
            .map_err(|_| Error::ChooseBackup)?
            .components();
        let name = tail.next().ok_or(Error::ChooseBackup)?.as_os_str();
        let stamp = timestamp(name, scheme).ok_or(Error::ChooseBackup)?;
        if scheme == Scheme::Apfs && tail.next().map(|v| v.as_os_str()) != Some(name) {
            return Err(Error::ChooseBackup);
        }
        let item = tail.as_path().to_owned();
        if item.components().count() < 2 {
            return Err(Error::ChooseBackup);
        }
        Ok(Self {
            scheme,
            machine,
            stamp,
            item,
        })
    }

    fn location(&self, stamp: NaiveDateTime) -> PathBuf {
        let date = stamp.format("%Y-%m-%d-%H%M%S").to_string();
        match self.scheme {
            Scheme::Hfs => self.machine.join(date),
            Scheme::Apfs => {
                let name = format!("{date}.backup");
                self.machine.join(&name).join(name)
            }
        }
    }
}

pub(crate) fn backup_path(path: &Path) -> bool {
    Layout::parse(path).is_ok()
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK
}

fn directory(path: &Path) -> Result<File> {
    if !strict_path(path) {
        return Err(Error::Unsafe);
    }
    let mut current = File::from(rustix::fs::open("/", dir_flags(), Mode::empty())?);
    for c in path.components() {
        if let Component::Normal(name) = c {
            current = File::from(openat(&current, name, dir_flags(), Mode::empty())?);
        }
    }
    Ok(current)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Disk {
    uuid: [u8; 16],
    mount: [i32; 2],
}

impl Disk {
    fn of(file: &File) -> Result<Self> {
        let mut stat = MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: file is live and stat is storage for one Darwin statfs.
        if unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: fstatfs initialized the structure on success.
        let stat = unsafe { stat.assume_init() };
        if stat.f_flags & libc::MNT_LOCAL as u32 == 0 {
            return Err(Error::Unsafe);
        }
        // Unit tests operate on disposable files and a synthetic volume UUID.
        #[cfg(test)]
        let uuid = [24; 16];
        #[cfg(not(test))]
        let uuid = crate::vfs::collections::volume_uuid(super::field(&stat.f_mntonname))
            .ok_or(Error::Unsafe)?;
        Ok(Self {
            uuid,
            mount: super::mount_id(&stat),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    birth: (i64, i64),
}

impl Identity {
    fn of(meta: &Stat) -> Self {
        Self {
            device: meta.st_dev as u64,
            inode: meta.st_ino,
            birth: (meta.st_birthtime, meta.st_birthtime_nsec),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Revision {
    id: Identity,
    size: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

impl Revision {
    fn of(meta: &Stat) -> Result<Self> {
        if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile {
            return Err(Error::WrongKind);
        }
        Ok(Self {
            id: Identity::of(meta),
            size: meta.st_size.try_into().map_err(|_| Error::WrongKind)?,
            changed: (meta.st_ctime, meta.st_ctime_nsec),
            modified: (meta.st_mtime, meta.st_mtime_nsec),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub(crate) path: PathBuf,
    pub(crate) date: NaiveDateTime,
    disk: Disk,
    date_root: Identity,
    source_root: Identity,
    revision: Revision,
}

impl Version {
    pub(crate) fn size(&self) -> u64 {
        self.revision.size
    }

    fn reopen(&self) -> Result<File> {
        let layout = Layout::parse(&self.path)?;
        if layout.scheme == Scheme::Apfs && !mounted_dates(&layout)?.contains(&layout.stamp) {
            return Err(Error::Offline);
        }
        let (current, file) = open_version(&layout, self.date)?;
        if &current != self {
            return Err(Error::Changed);
        }
        Ok(file)
    }
}

fn open_version(layout: &Layout, date: NaiveDateTime) -> Result<(Version, File)> {
    let root = layout.location(date);
    let mut current = directory(&root)?;
    let disk = Disk::of(&current)?;
    let date_root = Identity::of(&fstat(&current)?);
    let mut source_root = None;
    let mut parts = layout.item.components().peekable();
    while let Some(Component::Normal(name)) = parts.next() {
        if parts.peek().is_none() {
            let prior = Revision::of(&statat(&current, name, AtFlags::SYMLINK_NOFOLLOW)?)?;
            let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let file = File::from(openat(&current, name, flags, Mode::empty())?);
            let revision = Revision::of(&fstat(&file)?)?;
            if revision != prior || Disk::of(&file)? != disk {
                return Err(Error::Changed);
            }
            return Ok((
                Version {
                    path: root.join(&layout.item),
                    date,
                    disk,
                    date_root,
                    source_root: source_root.ok_or(Error::Unsafe)?,
                    revision,
                },
                file,
            ));
        }
        current = File::from(openat(&current, name, dir_flags(), Mode::empty())?);
        let id = Identity::of(&fstat(&current)?);
        if id.device != date_root.device {
            return Err(Error::Unsafe);
        }
        source_root.get_or_insert(id);
    }
    Err(Error::Unsafe)
}

fn mounted_dates(layout: &Layout) -> Result<Vec<NaiveDateTime>> {
    #[cfg(test)]
    let mounts: Vec<libc::statfs> = Vec::new();
    #[cfg(not(test))]
    let mounts = super::mounted_filesystems()?;
    dates_from_mounts(layout, mounts)
}

fn dates_from_mounts(layout: &Layout, mounts: Vec<libc::statfs>) -> Result<Vec<NaiveDateTime>> {
    let mut dates = Vec::new();
    for stat in mounts {
        let root = super::mount_path(&stat);
        if stat.f_flags & libc::MNT_LOCAL as u32 != 0
            && stat.f_flags & libc::MNT_RDONLY as u32 != 0
            && super::field(&stat.f_fstypename) == c"apfs"
            && root.parent() == Some(&layout.machine)
            && let Some(date) = root
                .file_name()
                .and_then(|name| timestamp(name, Scheme::Apfs))
        {
            dates.push(date);
        }
    }
    if dates.len() > MAX_BACKUPS {
        return Err(Error::Limit);
    }
    Ok(dates)
}

pub(crate) struct History {
    pub(crate) versions: Vec<Version>,
    pub(crate) skipped: usize,
}

pub(crate) fn history(anchor: &Path, progress: &Progress) -> Result<History> {
    progress.check()?;
    let layout = Layout::parse(anchor)?;
    let mut dates = Vec::new();
    let mut skipped = 0;
    let mut machine = None;
    match layout.scheme {
        Scheme::Hfs => {
            let dir = directory(&layout.machine)?;
            let id = Identity::of(&fstat(&dir)?);
            let disk = Disk::of(&dir)?;
            for (index, entry) in Dir::read_from(&dir)?.enumerate() {
                progress.check()?;
                if index >= MAX_ENTRIES {
                    return Err(Error::Limit);
                }
                let entry = entry?;
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if let Some(date) = timestamp(name, Scheme::Hfs) {
                    if dates.len() >= MAX_BACKUPS {
                        return Err(Error::Limit);
                    }
                    dates.push(date);
                }
            }
            machine = Some((id, disk));
        }
        Scheme::Apfs => dates = mounted_dates(&layout)?,
    }
    if !dates.contains(&layout.stamp) {
        return Err(Error::Offline);
    }
    let (selected, _) = open_version(&layout, layout.stamp)?;
    if machine.is_some_and(|(_, disk)| disk != selected.disk) {
        return Err(Error::Unsafe);
    }
    dates.sort_unstable_by(|a, b| b.cmp(a));
    dates.dedup();
    let mut versions = Vec::new();
    for date in dates {
        progress.check()?;
        progress.completed.fetch_add(1, Ordering::Relaxed);
        match open_version(&layout, date) {
            Ok((version, _)) if version.disk.uuid == selected.disk.uuid => {
                if date == layout.stamp && version != selected {
                    return Err(Error::Changed);
                }
                versions.push(version);
            }
            Err(Error::Offline) if date != layout.stamp => (),
            _ if date == layout.stamp => return Err(Error::Changed),
            _ => skipped += 1,
        }
    }
    if let Some((id, disk)) = machine {
        let current = directory(&layout.machine)?;
        if id != Identity::of(&fstat(&current)?) || disk != Disk::of(&current)? {
            return Err(Error::Changed);
        }
    }
    progress.check()?;
    selected.reopen()?;
    Ok(History { versions, skipped })
}
