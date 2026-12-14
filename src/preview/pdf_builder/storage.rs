use super::{check, Cancellation, Plan, Problem, Saved, Source};
use crate::vfs::{with_preserved_empty_staging, Location, FILE_STAGING_PAYLOAD};
use rustix::{
    fs::{
        fstat, fstatfs, open, openat, renameat_with, statat, unlinkat, AtFlags, FileType, Mode,
        OFlags, RenameFlags, Stat,
    },
    io::Errno,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::fd::OwnedFd,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity(i32, u64, i64, i64);
impl From<&Stat> for Identity {
    fn from(s: &Stat) -> Self {
        Self(s.st_dev, s.st_ino, s.st_birthtime, s.st_birthtime_nsec)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    id: Identity,
    size: usize,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Stamp {
    fn of(s: &Stat) -> Result<Self, Problem> {
        if FileType::from_raw_mode(s.st_mode) != FileType::RegularFile {
            return Err(Problem::Local);
        }
        Ok(Self {
            id: Identity::from(s),
            size: s.st_size.try_into().map_err(|_| Problem::Read)?,
            modified: (s.st_mtime, s.st_mtime_nsec),
            changed: (s.st_ctime, s.st_ctime_nsec),
        })
    }
    fn named(directory: &OwnedFd, path: &Path) -> Result<Self, Problem> {
        let name = path.file_name().ok_or(Problem::Local)?;
        Self::of(&statat(directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| Problem::Read)?)
    }
}

#[derive(Clone)]
pub(super) struct Folder {
    path: PathBuf,
    id: Identity,
}

fn local(path: &Path) -> Result<(OwnedFd, Identity), Problem> {
    if !path.is_absolute() {
        return Err(Problem::Local);
    }
    let dir = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Problem::Local)?;
    if fstatfs(&dir).map_err(|_| Problem::Local)?.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(Problem::Local);
    }
    let stat = fstat(&dir).map_err(|_| Problem::Local)?;
    Ok((dir, Identity::from(&stat)))
}

impl Folder {
    pub(super) fn capture(path: &Path) -> Result<Self, Problem> {
        let (_, id) = local(path)?;
        Ok(Self {
            path: path.to_owned(),
            id,
        })
    }
    pub(super) fn reopen(&self) -> Result<OwnedFd, Problem> {
        let (dir, id) = local(&self.path)?;
        if id != self.id {
            return Err(Problem::Changed);
        }
        Ok(dir)
    }
    pub(super) fn check(&self, sources: &[Source], stop: &Cancellation) -> Result<(), Problem> {
        let dir = self.reopen()?;
        for source in sources {
            check(stop)?;
            if Stamp::named(&dir, &source.path) != Ok(source.revision.stamp) {
                return Err(Problem::Changed);
            }
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Revision {
    stamp: Stamp,
    digest: [u8; 32],
}
impl Revision {
    pub(super) fn read(
        dir: &OwnedFd,
        path: &Path,
        max: usize,
        stop: &Cancellation,
    ) -> Result<(Self, Vec<u8>), Problem> {
        check(stop)?;
        let stamp = Stamp::named(dir, path)?;
        if stamp.size > max {
            return Err(Problem::TooLarge);
        }
        if stamp.size == 0 {
            return Err(Problem::Invalid);
        }
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let mut file = File::from(
            openat(
                dir,
                path.file_name().ok_or(Problem::Local)?,
                flags,
                Mode::empty(),
            )
            .map_err(|_| Problem::Read)?,
        );
        let same = |file: &File| -> Result<bool, Problem> {
            Ok(
                Stamp::of(&fstat(file).map_err(|_| Problem::Read)?)? == stamp
                    && Stamp::named(dir, path)? == stamp,
            )
        };
        if !same(&file)? {
            return Err(Problem::Changed);
        }
        let result = stop.read_up_to(&mut file, stamp.size + 1);
        check(stop)?;
        let bytes = result.map_err(|_| Problem::Read)?;
        if bytes.len() != stamp.size || !same(&file)? {
            return Err(Problem::Changed);
        }
        Ok((
            Self {
                stamp,
                digest: Sha256::digest(&bytes).into(),
            },
            bytes,
        ))
    }
}

pub(super) fn available(dir: &OwnedFd, name: &str) -> Result<(), Problem> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Err(Problem::Exists),
        Err(Errno::NOENT) => Ok(()),
        Err(_) => Err(Problem::Write),
    }
}

fn read_back(file: &mut File, bytes: &[u8], stop: &Cancellation) -> Result<Stamp, Problem> {
    file.rewind().map_err(|_| Problem::Verify)?;
    let held = Stamp::of(&fstat(&*file).map_err(|_| Problem::Verify)?)?;
    if held.size != bytes.len() {
        return Err(Problem::Verify);
    }
    let mut block = [0; 64 * 1024];
    for expected in bytes.chunks(block.len()) {
        check(stop)?;
        let part = &mut block[..expected.len()];
        file.read_exact(part).map_err(|_| Problem::Verify)?;
        if part != expected {
            return Err(Problem::Verify);
        }
    }
    let after = fstat(&*file).map_err(|_| Problem::Verify)?;
    if after.st_nlink != 1 || Stamp::of(&after)? != held {
        return Err(Problem::Verify);
    }
    Ok(held)
}

fn owned(stage: &File, file: &File) -> Result<Stamp, Problem> {
    let held = fstat(file).map_err(|_| Problem::Verify)?;
    let named = statat(stage, FILE_STAGING_PAYLOAD, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|_| Problem::Verify)?;
    let stamp = Stamp::of(&held)?;
    if held.st_nlink != 1 || named.st_nlink != 1 || Stamp::of(&named)? != stamp {
        return Err(Problem::Verify);
    }
    Ok(stamp)
}

// The exclusive open succeeded. The name may still have been replaced
// while writing. Keep anything that no longer matches the held file.
fn discard(stage: &File, file: &File, expected: Option<Stamp>) -> Result<(), Problem> {
    let current = owned(stage, file).map_err(|_| Problem::Cleanup)?;
    if expected.is_some_and(|stamp| stamp != current) {
        return Err(Problem::Cleanup);
    }
    unlinkat(stage, FILE_STAGING_PAYLOAD, AtFlags::empty()).map_err(|_| Problem::Cleanup)
}

struct Publication<'a> {
    plan: &'a Plan,
    dir: &'a OwnedFd,
    name: &'a str,
    bytes: &'a [u8],
}

impl Publication<'_> {
    fn write(&self, stage: &File, stop: &Cancellation) -> Result<(File, Stamp), Problem> {
        let flags =
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut file = File::from(
            openat(
                stage,
                FILE_STAGING_PAYLOAD,
                flags,
                Mode::from_raw_mode(0o600),
            )
            .map_err(|_| Problem::Write)?,
        );
        let mut written = None;
        let result = (|| {
            for chunk in self.bytes.chunks(64 * 1024) {
                check(stop)?;
                file.write_all(chunk).map_err(|_| Problem::Write)?;
            }
            file.sync_all().map_err(|_| Problem::Write)?;
            let expected = read_back(&mut file, self.bytes, stop)?;
            written = Some(expected);
            self.plan.folder.check(&self.plan.sources, stop)?;
            check(stop)?;
            if owned(stage, &file)? != expected {
                return Err(Problem::Verify);
            }
            renameat_with(
                stage,
                FILE_STAGING_PAYLOAD,
                self.dir,
                self.name,
                RenameFlags::NOREPLACE,
            )
            .map_err(|error| {
                if error == Errno::EXIST {
                    Problem::Exists
                } else {
                    Problem::Write
                }
            })?;
            Ok(expected)
        })();
        match result {
            Ok(expected) => Ok((file, expected)),
            Err(error) => {
                discard(stage, &file, written)?;
                Err(error)
            }
        }
    }

    // Publication is irreversible here. Never remove the destination, even
    // if it does not match. A late stop must not hide a successful save.
    fn confirm(&self, mut file: File, expected: Stamp) -> Result<(), Problem> {
        let finish = Cancellation::default();
        let mut verify = || -> Result<(), Problem> {
            let dir = self.plan.folder.reopen()?;
            let path = Path::new(self.name);
            let named = Stamp::named(&dir, path)?;
            // Renaming may update ctime. Retain the identity and verify
            // every byte again through the original descriptor.
            if named.id != expected.id
                || named.size != expected.size
                || read_back(&mut file, self.bytes, &finish)? != named
            {
                return Err(Problem::Verify);
            }
            self.plan.folder.check(&self.plan.sources, &finish)?;
            let current = self.plan.folder.reopen()?;
            if Stamp::named(&current, path)? != named
                || Stamp::of(&fstat(&file).map_err(|_| Problem::Verify)?)? != named
            {
                return Err(Problem::Verify);
            }
            Ok(())
        };
        verify().map_err(|_| Problem::Unconfirmed)
    }
}

impl Plan {
    pub(super) fn publish(
        &self,
        dir: &OwnedFd,
        name: &str,
        pages: usize,
        bytes: &[u8],
        stop: &Cancellation,
    ) -> Result<Saved, Problem> {
        check(stop)?;
        if !bytes.starts_with(b"%PDF-") {
            return Err(Problem::Verify);
        }
        let path = self.folder.path.join(name);
        let mut mount =
            crate::smb::MutationMount::new(crate::file_error::SmbMutationAction::CreateFile);
        mount.check(&self.folder.path).map_err(|_| Problem::Local)?;
        let publication = Publication {
            plan: self,
            dir,
            name,
            bytes,
        };
        let mut result = None;
        let cleanup = with_preserved_empty_staging(
            &Location::Local(path.clone()),
            stop,
            Some((dir, &mount)),
            |_, stage, preserve| {
                if let Some(stage) = stage {
                    result = Some(publication.write(stage, stop));
                    // The VFS may only rmdir an empty directory, even when
                    // create_new refused a pre-existing, unrelated payload.
                    *preserve = false;
                }
                Ok(())
            },
        );
        match result {
            Some(Ok((file, expected))) => {
                publication.confirm(file, expected)?;
                Ok(Saved {
                    path,
                    pages,
                    cleanup_warning: cleanup.is_err(),
                })
            }
            Some(Err(problem)) if cleanup.is_ok() => Err(problem),
            Some(Err(_)) => Err(Problem::Cleanup),
            None if stop.is_requested() => Err(Problem::Cancelled),
            None => Err(Problem::Write),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};
    const PDF: &[u8] = b"%PDF-synthetic";

    fn setup(base: &Path) -> (Plan, OwnedFd) {
        let input = base.join("source.pdf");
        fs::write(&input, b"input").unwrap();
        let folder = Folder::capture(base).unwrap();
        let dir = folder.reopen().unwrap();
        let (revision, _) = Revision::read(&dir, &input, 32, &Cancellation::default()).unwrap();
        (
            Plan {
                folder,
                sources: vec![Source {
                    path: input,
                    revision,
                    count: 1,
                }],
            },
            dir,
        )
    }

    #[test]
    fn exclusive_open_and_empty_stage_cleanup_preserve_a_foreign_payload() {
        let root = tempfile::tempdir().unwrap();
        let (plan, dir) = setup(root.path());
        let target = root.path().join("result.pdf");
        let mut mount =
            crate::smb::MutationMount::new(crate::file_error::SmbMutationAction::CreateFile);
        mount.check(root.path()).unwrap();
        let stop = Cancellation::default();
        let publication = Publication {
            plan: &plan,
            dir: &dir,
            name: "result.pdf",
            bytes: PDF,
        };
        let mut foreign = PathBuf::new();
        let result = with_preserved_empty_staging(
            &Location::Local(target.clone()),
            &stop,
            Some((&dir, &mount)),
            |location, stage, preserve| {
                foreign = location.local().unwrap().join(FILE_STAGING_PAYLOAD);
                fs::write(&foreign, b"foreign").unwrap();
                assert!(matches!(
                    publication.write(stage.unwrap(), &stop),
                    Err(Problem::Write)
                ));
                *preserve = false;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read(foreign).unwrap(), b"foreign");
        assert!(!target.exists());
    }

    #[test]
    fn failed_export_never_discards_a_replacement_or_foreign_link() {
        for kind in ["regular", "symlink", "hardlink", "modified"] {
            let root = tempfile::tempdir().unwrap();
            let stage = File::open(root.path()).unwrap();
            let path = root.path().join(FILE_STAGING_PAYLOAD);
            let held = File::create_new(&path).unwrap();
            let original = owned(&stage, &held).unwrap();
            let other = root.path().join("other");
            fs::write(&other, b"other").unwrap();
            if kind != "modified" {
                fs::rename(&path, root.path().join("moved")).unwrap();
            }
            match kind {
                "symlink" => symlink(&other, &path).unwrap(),
                "hardlink" => fs::hard_link(&other, &path).unwrap(),
                _ => fs::write(&path, b"other").unwrap(),
            }
            assert_eq!(
                discard(&stage, &held, Some(original)),
                Err(Problem::Cleanup)
            );
            assert_eq!(fs::read(&other).unwrap(), b"other");
            assert_eq!(fs::read(&path).unwrap(), b"other");
        }
    }

    #[test]
    fn late_changes_after_exclusive_publication_are_never_reported_as_verified() {
        for kind in ["folder", "output", "bytes", "source", "link"] {
            let root = tempfile::tempdir().unwrap();
            let base = root.path().join("project");
            fs::create_dir(&base).unwrap();
            let (plan, dir) = setup(&base);
            let stage = tempfile::tempdir_in(&base).unwrap();
            let stage_fd = File::open(stage.path()).unwrap();
            let name = "out.pdf";
            let target = base.join(name);
            let publication = Publication {
                plan: &plan,
                dir: &dir,
                name,
                bytes: PDF,
            };
            let (held, before) = publication
                .write(&stage_fd, &Cancellation::default())
                .unwrap();
            drop(stage_fd);
            stage.close().unwrap();
            let mut observed = PDF;
            match kind {
                "folder" => {
                    fs::rename(&base, root.path().join("original")).unwrap();
                    fs::create_dir(&base).unwrap();
                    fs::write(&target, PDF).unwrap();
                }
                "output" => {
                    fs::rename(&target, base.join("retained.pdf")).unwrap();
                    fs::write(&target, PDF).unwrap();
                }
                "link" => {
                    fs::rename(&target, base.join("retained.pdf")).unwrap();
                    symlink("retained.pdf", &target).unwrap();
                }
                "bytes" => {
                    observed = b"%PDF-synthEtic";
                    assert_eq!(observed.len(), PDF.len());
                    fs::write(&target, observed).unwrap();
                }
                "source" => fs::write(base.join("source.pdf"), b"new input").unwrap(),
                _ => unreachable!(),
            }
            assert_eq!(publication.confirm(held, before), Err(Problem::Unconfirmed));
            assert_eq!(fs::read(&target).unwrap(), observed);
        }
    }

    #[test]
    fn cancelled_stage_removes_its_own_payload_only() {
        let root = tempfile::tempdir().unwrap();
        let (plan, dir) = setup(root.path());
        let stage = tempfile::tempdir_in(root.path()).unwrap();
        let stage_fd = File::open(stage.path()).unwrap();
        fs::write(stage.path().join("other"), b"unrelated").unwrap();
        let stop = Cancellation::default();
        stop.request();
        let publication = Publication {
            plan: &plan,
            dir: &dir,
            name: "out.pdf",
            bytes: PDF,
        };
        assert!(matches!(
            publication.write(&stage_fd, &stop),
            Err(Problem::Cancelled)
        ));
        assert_eq!(fs::read(stage.path().join("other")).unwrap(), b"unrelated");
        assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 1);
    }

    #[test]
    fn unchanged_source_and_exclusive_output_after_collision_cancellation_or_change() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let source = base.join("input.pdf");
        let target = base.join("result.pdf");
        fs::write(&source, b"source").unwrap();
        fs::write(&target, b"existing").unwrap();
        let folder = Folder::capture(base).unwrap();
        let dir = folder.reopen().unwrap();
        let stop = Cancellation::default();
        let (revision, _) = Revision::read(&dir, &source, 32, &stop).unwrap();
        let plan = Plan {
            folder,
            sources: vec![Source {
                path: source.clone(),
                revision,
                count: 1,
            }],
        };
        assert_eq!(available(&dir, "result.pdf"), Err(Problem::Exists));
        let save = |name: &str| plan.publish(&dir, name, 1, b"%PDF-synthetic", &stop);
        assert!(matches!(save("result.pdf"), Err(Problem::Exists)));
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert_eq!(fs::read(&source).unwrap(), b"source");
        fs::write(&source, b"change").unwrap();
        assert!(matches!(save("changed.pdf"), Err(Problem::Changed)));
        stop.request();
        assert!(matches!(save("cancelled.pdf"), Err(Problem::Cancelled)));
        assert_eq!(fs::read_dir(base).unwrap().count(), 2);
    }
    #[test]
    fn rejects_file_links_replaced_directories_and_oversize_inputs() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("project");
        fs::create_dir(&base).unwrap();
        fs::write(base.join("source.png"), b"example").unwrap();
        symlink("source.png", base.join("alias.png")).unwrap();
        let folder = Folder::capture(&base).unwrap();
        let dir = folder.reopen().unwrap();
        let stop = Cancellation::default();
        assert!(matches!(
            Revision::read(&dir, &base.join("alias.png"), 32, &stop),
            Err(Problem::Local)
        ));
        assert!(matches!(
            Revision::read(&dir, &base.join("source.png"), 3, &stop),
            Err(Problem::TooLarge)
        ));
        fs::rename(&base, root.path().join("original")).unwrap();
        fs::create_dir(&base).unwrap();
        assert!(matches!(folder.reopen(), Err(Problem::Changed)));
    }
}
