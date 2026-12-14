use super::{
    changed, first_match, limit, valid_text, Destination, Identity, Preview, Profile, Root, Row,
    Stamp, TransferError, MAX_ENTRIES, MAX_MATCHES,
};
use crate::{i18n::text, operations::Cancellation};
use rustix::fs::{fstat, openat, statat, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io,
    mem::{self, MaybeUninit},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
};

fn unavailable() -> TransferError {
    text!("Выберите обычную локальную папку без ссылок с доступом на чтение и запись.").into()
}

impl Identity {
    fn of(s: &Stat) -> Self {
        Self {
            dev: s.st_dev,
            inode: s.st_ino,
            birth: (s.st_birthtime, s.st_birthtime_nsec),
        }
    }
    pub(super) fn held(dir: &File) -> Result<Self, TransferError> {
        Ok(Self::of(&fstat(dir).map_err(io::Error::from)?))
    }
}

impl Stamp {
    fn of(s: &Stat, root: &Root) -> Option<Self> {
        if s.st_dev != root.dir.dev
            || s.st_nlink != 1
            || FileType::from_raw_mode(s.st_mode) != FileType::RegularFile
        {
            return None;
        }
        Some(Self {
            id: Identity::of(s),
            bytes: s.st_size.try_into().ok()?,
            modified: (s.st_mtime, s.st_mtime_nsec),
            changed: (s.st_ctime, s.st_ctime_nsec),
        })
    }

    pub(super) fn read(dir: &File, name: &str, root: &Root) -> Result<Self, TransferError> {
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| changed())?;
        Self::of(&stat, root).ok_or_else(changed)
    }
}

impl Root {
    pub(super) fn open(path: &Path, expected: Option<Self>) -> Result<(Self, File), TransferError> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
            .open(path)
            .map_err(|_| unavailable())?;
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: dir is held open and info is an appropriately sized output buffer.
        if unsafe { libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) } != 0 {
            return Err(unavailable());
        }
        // SAFETY: successful fstatfs initialized info.
        let info = unsafe { info.assume_init() };
        if info.f_flags & (libc::MNT_LOCAL | libc::MNT_RDONLY) as u32 != libc::MNT_LOCAL as u32
            || path.canonicalize().map_err(|_| unavailable())? != path
        {
            return Err(unavailable());
        }
        // SAFETY: fsid_t is the Darwin pair of 32-bit file system identifiers.
        let mount = unsafe { mem::transmute::<libc::fsid_t, [i32; 2]>(info.f_fsid) };
        let current = Self {
            dir: Identity::held(&dir)?,
            mount,
        };
        if expected.is_some_and(|id| id != current) {
            return Err(changed());
        }
        Ok((current, dir))
    }

    pub(super) fn verify(self, path: &Path) -> Result<(), TransferError> {
        Self::open(path, Some(self)).map(|_| ())
    }

    pub(super) fn child(
        self,
        dir: &File,
        name: &str,
    ) -> Result<Option<(Identity, File)>, TransferError> {
        let initial = match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(_) => return Err(changed()),
            Ok(stat) => stat,
        };
        let id = Identity::of(&initial);
        if id.dev != self.dir.dev
            || id == self.dir
            || FileType::from_raw_mode(initial.st_mode) != FileType::Directory
        {
            return Err(changed());
        }
        let fd = File::from(
            openat(
                dir,
                name,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
                Mode::empty(),
            )
            .map_err(|_| changed())?,
        );
        if Identity::held(&fd)? != id {
            return Err(changed());
        }
        Ok(Some((id, fd)))
    }
}

pub(super) fn absent(dir: &File, name: &str) -> bool {
    matches!(
        statat(dir, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(rustix::io::Errno::NOENT)
    )
}

/// Planning reads only direct entry metadata. Do not follow symlinks,
/// descend into subdirectories or open file contents on the watch timer.
pub(crate) fn preview(
    profile: Profile,
    expected: Option<Root>,
    cancel: &Cancellation,
) -> Result<Preview, TransferError> {
    cancel.check()?;
    let filters = profile.compile()?;
    let (root, dir) = Root::open(&profile.path, expected)?;
    let now = chrono::Utc::now().timestamp();
    let mut rows = Vec::new();
    let mut inspected = 0;
    let mut folders = BTreeMap::new();
    for entry in Dir::read_from(&dir).map_err(io::Error::from)? {
        cancel.check()?;
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        inspected += 1;
        if inspected > MAX_ENTRIES {
            return Err(limit());
        }
        let Ok(name) = name.to_str() else { continue };
        if !valid_text(name) || name.starts_with('.') || name.starts_with("~$") {
            continue;
        }
        let meta = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => continue,
            Err(error) => return Err(io::Error::from(error).into()),
            Ok(value) => value,
        };
        let Some(stamp) = Stamp::of(&meta, &root) else {
            continue;
        };
        let Some(rule) = first_match(&filters, name, &stamp, now) else {
            continue;
        };
        if rows.len() >= MAX_MATCHES {
            return Err(limit());
        }
        let folder = &profile.rules[rule].folder;
        let child = folders
            .entry(folder.clone())
            .or_insert_with(|| root.child(&dir, folder));
        let (parent, destination) = match child {
            Err(_) => (None, Destination::Blocked),
            Ok(None) => (None, Destination::Create),
            Ok(Some((id, fd))) if absent(fd, name) => (Some(*id), Destination::Existing),
            Ok(Some(_)) => (None, Destination::Conflict),
        };
        rows.push(Row {
            name: name.into(),
            rule,
            stamp,
            folder: folder.clone(),
            parent,
            destination,
        });
    }
    cancel.check()?;
    root.verify(&profile.path)?;
    rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(Preview {
        profile,
        root,
        rows,
        inspected,
    })
}
