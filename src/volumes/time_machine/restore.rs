use super::{
    directory, fstat, openat, statat, AtFlags, Disk, Error, File, Identity, Mode, OFlags, Path,
    PathBuf, Progress, Result, Revision, Version, APFS_BASE,
};
use rustix::fs::{renameat_with, unlinkat, RenameFlags};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, OsStr},
    fs::FileTimes,
    io::{self, Read, Seek, Write},
    os::fd::AsRawFd,
    sync::atomic::Ordering,
};

pub(crate) struct Plan {
    pub(crate) version: Version,
    pub(crate) folder: PathBuf,
    id: Identity,
    disk: Disk,
}

fn allowed(folder: &Path) -> bool {
    !folder.components().any(|p| {
        p.as_os_str().eq_ignore_ascii_case("Backups.backupdb")
            || p.as_os_str().eq_ignore_ascii_case(".timemachine")
    }) && !folder.starts_with(APFS_BASE)
}

impl Plan {
    fn name(&self) -> &OsStr {
        self.version
            .path
            .file_name()
            .expect("a validated backup file always has a name")
    }

    pub(crate) fn target(&self) -> PathBuf {
        self.folder.join(self.name())
    }

    fn check(&self) -> Result<File> {
        let dir = directory(&self.folder)?;
        if Identity::of(&fstat(&dir)?) != self.id || Disk::of(&dir)? != self.disk {
            return Err(Error::Changed);
        }
        match statat(&dir, self.name(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Err(Error::Exists),
            Err(rustix::io::Errno::NOENT) => Ok(dir),
            Err(error) => Err(error.into()),
        }
    }
}

pub(crate) fn prepare(version: Version, folder: PathBuf, progress: &Progress) -> Result<Plan> {
    progress.check()?;
    if !allowed(&folder) {
        return Err(Error::Destination);
    }
    version.reopen()?;
    let dir = directory(&folder)?;
    let plan = Plan {
        version,
        folder,
        id: Identity::of(&fstat(&dir)?),
        disk: Disk::of(&dir)?,
    };
    plan.check()?;
    progress.check()?;
    Ok(plan)
}

struct Pending<'a> {
    parent: &'a File,
    file: File,
    name: String,
    published: bool,
}

impl<'a> Pending<'a> {
    fn create(parent: &'a File) -> Result<Self> {
        let mut salt = [0u8; 16];
        // SAFETY: salt is writable for exactly salt.len() bytes.
        unsafe { libc::arc4random_buf(salt.as_mut_ptr().cast(), salt.len()) };
        let name = format!(".paw-tm-{:032x}.partial", u128::from_be_bytes(salt));
        let flags =
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = File::from(openat(
            parent,
            name.as_str(),
            flags,
            Mode::from_raw_mode(0o600),
        )?);
        Ok(Self {
            parent,
            file,
            name,
            published: false,
        })
    }

    fn verify(&self) -> Result<Revision> {
        let open = fstat(&self.file)?;
        let at_name = statat(self.parent, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
        if open.st_nlink != 1
            || open.st_mode & 0o077 != 0
            || Revision::of(&open)? != Revision::of(&at_name)?
        {
            return Err(Error::Changed);
        }
        Revision::of(&open)
    }

    fn cleanup(&mut self) -> Result<()> {
        if self.published {
            return Ok(());
        }
        self.verify().map_err(|_| Error::Cleanup)?;
        unlinkat(self.parent, self.name.as_str(), AtFlags::empty()).map_err(|_| Error::Cleanup)?;
        self.published = true;
        Ok(())
    }

    fn publish(&mut self, plan: &Plan, verified: Revision, progress: &Progress) -> Result<()> {
        plan.version.reopen()?;
        plan.check()?;
        private_staging(&self.file)?;
        if self.verify()? != verified {
            return Err(Error::Changed);
        }
        progress.check()?;
        // Never fall back to a check-then-replace rename.
        renameat_with(
            self.parent,
            self.name.as_str(),
            self.parent,
            plan.name(),
            RenameFlags::NOREPLACE,
        )?;
        self.published = true;
        if !statat(self.parent, plan.name(), AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|s| Identity::of(&s) == verified.id)
            || !directory(&plan.folder).is_ok_and(|dir| {
                fstat(&dir).is_ok_and(|s| Identity::of(&s) == plan.id)
                    && Disk::of(&dir) == Ok(plan.disk)
            })
        {
            return Err(Error::Published);
        }
        Ok(())
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

fn private_staging(file: &File) -> Result<()> {
    use std::ffi::{c_int, c_void};
    const ACL_TYPE_EXTENDED: c_int = 0x100;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
        fn acl_free(value: *mut c_void) -> c_int;
    }
    // SAFETY: the live descriptor belongs to a newly created file.
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if !acl.is_null() {
        // SAFETY: the allocation came from acl_get_fd_np and is freed once.
        unsafe { acl_free(acl) };
        return Err(Error::Destination);
    }
    // An inherited extended ACL can grant access despite mode 0600.
    if io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
        return Err(Error::Destination);
    }
    Ok(())
}

fn attribute(file: &File, key: &CStr) -> Result<Option<Vec<u8>>> {
    // SAFETY: a null output and a zero size request only the required length.
    let len = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            key.as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    if len < 0 {
        let err = io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ENOATTR) => Ok(None),
            _ => Err(Error::Fork),
        };
    }
    if len > 16 << 20 {
        return Err(Error::Fork);
    }
    let mut buffer = vec![0; len as usize];
    // SAFETY: the live descriptor and attribute name remain valid for the call.
    let count = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            key.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            0,
            0,
        )
    };
    if count != len {
        return Err(Error::Fork);
    }
    Ok(Some(buffer))
}

fn preserve(source: &File, target: &File, key: &CStr) -> Result<()> {
    let Some(value) = attribute(source, key)? else {
        return Ok(());
    };
    // SAFETY: key is NUL terminated, value is stable, target is our staging file.
    if unsafe {
        libc::fsetxattr(
            target.as_raw_fd(),
            key.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    } != 0
        || attribute(target, key)?.as_ref() != Some(&value)
    {
        return Err(Error::Fork);
    }
    Ok(())
}

fn stream(
    from: &mut File,
    mut to: Option<&mut File>,
    size: u64,
    progress: &Progress,
) -> Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    let mut left = size;
    while left > 0 {
        progress.check()?;
        let take = left.min(buffer.len() as u64) as usize;
        let n = from.read(&mut buffer[..take])?;
        if n == 0 {
            return Err(Error::Changed);
        }
        if let Some(output) = to.as_mut() {
            output.write_all(&buffer[..n])?;
        }
        hasher.update(&buffer[..n]);
        progress.completed.fetch_add(n as u64, Ordering::Relaxed);
        left -= n as u64;
    }
    if from.read(&mut [0u8])? != 0 {
        return Err(Error::Changed);
    }
    Ok(hasher.finalize().into())
}

pub(crate) fn restore(plan: &Plan, progress: &Progress) -> Result<PathBuf> {
    run(plan, progress, || {})
}

fn run(plan: &Plan, progress: &Progress, before_publish: impl FnOnce()) -> Result<PathBuf> {
    progress.check()?;
    let mut source = plan.version.reopen()?;
    let folder = plan.check()?;
    let mut pending = Pending::create(&folder)?;
    let operation = (|| {
        pending.verify()?;
        private_staging(&pending.file)?;
        let size = plan.version.size();
        let wanted = stream(&mut source, Some(&mut pending.file), size, progress)?;
        progress.check()?;
        preserve(&source, &pending.file, c"com.apple.ResourceFork")?;
        preserve(&source, &pending.file, c"com.apple.quarantine")?;
        let modified = source.metadata()?.modified()?;
        pending
            .file
            .set_times(FileTimes::new().set_modified(modified))?;
        pending.file.sync_all()?;
        let sealed = pending.verify()?;
        pending.file.rewind()?;
        progress.completed.store(0, Ordering::Relaxed);
        progress.verifying.store(true, Ordering::Release);
        if stream(&mut pending.file, None, size, progress)? != wanted {
            return Err(Error::Verification);
        }
        if Revision::of(&fstat(&source)?)? != plan.version.revision {
            return Err(Error::Changed);
        }
        before_publish();
        pending.publish(plan, sealed, progress)?;
        Ok(plan.target())
    })();
    if operation.is_err() {
        pending.cleanup()?;
    }
    operation
}

#[cfg(test)]
pub(super) fn exercise(
    plan: &Plan,
    progress: &Progress,
    before_publish: impl FnOnce(),
) -> Result<PathBuf> {
    run(plan, progress, before_publish)
}
