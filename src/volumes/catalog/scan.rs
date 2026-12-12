use super::{Error, Id, Progress, Summary, Target, HEADER, MAX_BYTES, MAX_ENTRIES, MAX_PATH};
use crate::volumes;
use rustix::fs::{fstat, openat, statat, AtFlags, Dir, FileType, Mode, OFlags};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::Path,
    sync::atomic::Ordering,
};

pub(super) fn resolve(uuid: Id, selected: Option<&Target>) -> Result<Target, Error> {
    let rows = volumes::scan()?;
    unique(
        rows.into_iter().filter_map(|row| row.catalog),
        uuid,
        selected,
    )
}

pub(super) fn unique(
    targets: impl Iterator<Item = Target>,
    uuid: Id,
    selected: Option<&Target>,
) -> Result<Target, Error> {
    let mut matching = targets.filter(|target| target.uuid == uuid);
    let current = matching.next().ok_or(Error::Unavailable)?;
    if matching.next().is_some() {
        return Err(Error::Ambiguous);
    }
    if selected.is_some_and(|expected| expected != &current) {
        return Err(Error::Changed);
    }
    Ok(current)
}

fn flags() -> OFlags {
    OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY
}

pub(super) fn open(target: &Target) -> Result<File, Error> {
    let file = File::from(rustix::fs::open(&target.path, flags(), Mode::empty())?);
    verify_mount(&file, target)?;
    Ok(file)
}

pub(super) fn verify_mount(root: &File, target: &Target) -> Result<(), Error> {
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: root is open and stat provides space for exactly one Darwin statfs.
    if unsafe { libc::fstatfs(root.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: Darwin initialized stat on successful return.
    let stat = unsafe { stat.assume_init() };
    if volumes::mount_path(&stat) != target.path
        || volumes::field(&stat.f_mntfromname) != target.device.as_c_str()
        || volumes::mount_id(&stat) != target.fsid
    {
        return Err(Error::Changed);
    }
    Ok(())
}

pub(super) fn walk(
    target: &Target,
    root: &File,
    writer: &mut impl Write,
    progress: &Progress,
) -> Result<Summary, Error> {
    let mut scan = Scan {
        progress,
        writer,
        entries: 0,
        skipped: 0,
        bytes: HEADER as u64,
        digest: Sha256::new(),
    };
    scan.visit(root, Path::new(""), 0)?;
    progress.check()?;
    Ok(Summary {
        version: 1,
        uuid: target.uuid,
        name: target.name.clone(),
        indexed: 0,
        entries: scan.entries,
        skipped: scan.skipped,
        digest: scan.digest.finalize().into(),
    })
}

struct Scan<'a, W> {
    progress: &'a Progress,
    writer: &'a mut W,
    entries: usize,
    skipped: usize,
    bytes: u64,
    digest: Sha256,
}

fn inaccessible(errno: rustix::io::Errno) -> bool {
    matches!(errno, rustix::io::Errno::ACCESS | rustix::io::Errno::PERM)
}

impl<W: Write> Scan<'_, W> {
    fn visit(&mut self, current: &File, prefix: &Path, depth: usize) -> Result<(), Error> {
        if depth > 128 {
            return Err(Error::Limit);
        }
        self.progress.check()?;
        let directory = fstat(current)?;
        for entry in Dir::read_from(current)? {
            self.progress.check()?;
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            if self.progress.count.fetch_add(1, Ordering::Relaxed) >= MAX_ENTRIES {
                return Err(Error::Limit);
            }
            let metadata = match statat(current, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(metadata) => metadata,
                Err(error) if inaccessible(error) => {
                    self.skipped += 1;
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let kind = FileType::from_raw_mode(metadata.st_mode);
            if metadata.st_dev != directory.st_dev
                || !matches!(kind, FileType::Directory | FileType::RegularFile)
            {
                self.skipped += 1;
                continue;
            }
            let path = prefix.join(name);
            let folder = kind == FileType::Directory;
            self.record(&path, folder)?;
            if folder {
                self.progress.check()?;
                let child = match openat(current, name, flags(), Mode::empty()) {
                    Ok(file) => File::from(file),
                    Err(error) if inaccessible(error) => {
                        self.skipped += 1;
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                };
                let opened = fstat(&child)?;
                if opened.st_dev != directory.st_dev || opened.st_ino != metadata.st_ino {
                    return Err(Error::Changed);
                }
                self.visit(&child, &path, depth + 1)?;
            }
        }
        Ok(())
    }

    fn record(&mut self, relative: &Path, folder: bool) -> Result<(), Error> {
        let raw = relative.as_os_str().as_bytes();
        self.bytes += 2 + raw.len() as u64;
        if raw.len() > MAX_PATH || self.bytes > MAX_BYTES {
            return Err(Error::Limit);
        }
        // Two-byte length, with its high bit reserved for directories.
        let code = (raw.len() as u16) | if folder { 0x8000 } else { 0 };
        let prefix = code.to_le_bytes();
        self.writer.write_all(&prefix)?;
        self.writer.write_all(raw)?;
        self.digest.update(prefix);
        self.digest.update(raw);
        self.entries += 1;
        Ok(())
    }
}
