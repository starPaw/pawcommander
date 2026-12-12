use super::{absent, collision, stale, Action, Item, Location, Plan, Stamp, Step, TransferError};
use crate::{
    i18n::text,
    operations::{CopyReader, Progress},
    result_history::Outcome,
    vfs::{protection::Change, with_open_file_staging, FILE_STAGING_PAYLOAD},
};
use rustix::fs::{openat, renameat_with, Mode, OFlags, RenameFlags};
use std::{
    fs::{File, Permissions},
    io::{self, Read, Seek},
    os::unix::fs::PermissionsExt,
};

impl Plan {
    /// A step runs on every input before the next step can start. The
    /// continuation for each file is bound to the identity just published.
    pub(crate) fn execute(
        &self,
        progress: &mut Progress,
        mut complete: impl FnMut(usize, Option<String>, Option<Location>),
    ) -> Result<(), TransferError> {
        progress.results.plan_selected_items_with_targets(
            self.files.iter().map(|file| (file.original.clone(), None)),
        );
        let cancel = progress.cancellation();
        self.recheck(&cancel)?;
        progress.authorize(self.actions.iter().filter(|a| a.moving()).map(|action| {
            let (source, target) = self.paths(action);
            Change::Move(Location::Local(source), Location::Local(target))
        }))?;
        progress.checkpoint()?;
        let dirs = self.recheck(&cancel)?;
        let mut stamps: Vec<_> = self.files.iter().map(|file| file.stamp).collect();
        let steps = self.actions.len() / self.files.len();
        let run = Run {
            plan: self,
            dirs: &dirs,
        };
        for (index, action) in self.actions.iter().enumerate() {
            progress.checkpoint()?;
            let initial = &self.files[action.index].original;
            progress.results.begin(initial);
            let (source, target) = self.paths(action);
            progress.item(&source);
            let status = run.apply(action, stamps[action.index], progress);
            match status {
                Ok((stamp, digest)) => {
                    stamps[action.index] = stamp;
                    if action.moving() || action.step == Step::Copy {
                        use crate::app::activity::Kind;
                        let kind = match action.step {
                            Step::Copy => Kind::Copied,
                            Step::Move => Kind::Moved,
                            _ => Kind::Renamed,
                        };
                        progress.activity.change(
                            kind,
                            &Location::Local(source.clone()),
                            &Location::Local(target.clone()),
                        );
                    }
                    let partial = action.number < steps;
                    progress.results.record(
                        initial,
                        Some(Location::Local(target).display()),
                        if partial {
                            Outcome::CompletedWithWarning
                        } else {
                            Outcome::Completed
                        },
                        partial.then(|| {
                            format!(
                                "{} {} / {}",
                                text!("Макрос выполнен частично"),
                                action.number,
                                steps
                            )
                        }),
                    );
                    complete(
                        index,
                        digest,
                        action.moving().then_some(Location::Local(source)),
                    );
                }
                Err(error) => {
                    let outcome = match &error {
                        TransferError::Cancelled => Outcome::Cancelled,
                        TransferError::PublicationUnconfirmed(_) => Outcome::PublicationUnconfirmed,
                        TransferError::Failed(_) => Outcome::Failed,
                    };
                    let reason = format!(
                        "{} {} / {} · {} · {}",
                        text!("Шаг макроса"),
                        action.number,
                        steps,
                        action.step.label(),
                        crate::i18n::file_error(&error)
                    );
                    progress.results.record(
                        initial,
                        Some(Location::Local(target).display()),
                        outcome,
                        Some(reason),
                    );
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

struct Run<'a> {
    plan: &'a Plan,
    dirs: &'a [File],
}

impl Run<'_> {
    fn verify(&self, item: &Item, expected: Stamp) -> Result<(), TransferError> {
        let folder = &self.plan.folders[item.side];
        folder.identity.verify(&folder.path)?;
        if Stamp::read(&self.dirs[item.side], &item.name, &folder.identity).ok() != Some(expected) {
            return Err(stale());
        }
        Ok(())
    }

    fn input(&self, item: &Item, expected: Stamp) -> Result<File, TransferError> {
        let fd = openat(
            &self.dirs[item.side],
            item.name.as_str(),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        let file = File::from(fd);
        if super::super::Identity::held(&file)? != expected.id {
            return Err(stale());
        }
        self.verify(item, expected)?;
        Ok(file)
    }

    fn vacant(&self, item: &Item) -> Result<(), TransferError> {
        let folder = &self.plan.folders[item.side];
        folder.identity.verify(&folder.path)?;
        if !absent(&self.dirs[item.side], &item.name) {
            return Err(collision(&folder.path.join(&item.name)));
        }
        Ok(())
    }

    fn confirm(
        &self,
        item: &Item,
        id: super::super::Identity,
        bytes: u64,
    ) -> Result<Stamp, TransferError> {
        let folder = &self.plan.folders[item.side];
        let stamp = Stamp::read(&self.dirs[item.side], &item.name, &folder.identity).ok();
        if let Some(stamp) = stamp
            && stamp.id == id
            && stamp.bytes == bytes
            && folder.identity.verify(&folder.path).is_ok()
        {
            return Ok(stamp);
        }
        Err(TransferError::from(text!(
            "Не удалось подтвердить результат шага макроса. Проверьте обе папки."
        ))
        .with_unconfirmed_publication())
    }

    fn apply(
        &self,
        action: &Action,
        expected: Stamp,
        progress: &mut Progress,
    ) -> Result<(Stamp, Option<String>), TransferError> {
        let item = &action.source;
        self.verify(item, expected)?;
        if action.unchanged() {
            return Ok((expected, None));
        }
        let target = &action.target;
        if action.step == Step::Digest {
            let mut input = self.input(item, expected)?;
            let digest = progress
                .hash_file(&item.path(&self.plan.folders), expected.bytes, &mut input)?
                .ok_or_else(stale)?;
            self.verify(item, expected)?;
            let mut hex = String::with_capacity(64);
            for byte in digest {
                use std::fmt::Write;
                write!(&mut hex, "{byte:02x}").expect("writing to a String");
            }
            return Ok((expected, Some(hex)));
        }
        self.vacant(target)?;
        if action.step == Step::Copy {
            return self
                .copy(action, expected, progress)
                .map(|result| (result, None));
        }
        self.verify(item, expected)?;
        progress.check_cancelled()?;
        renameat_with(
            &self.dirs[item.side],
            item.name.as_str(),
            &self.dirs[target.side],
            target.name.as_str(),
            RenameFlags::NOREPLACE,
        )
        .map_err(io::Error::from)?;
        self.confirm(target, expected.id, expected.bytes)
            .map(|stamp| (stamp, None))
    }

    fn copy(
        &self,
        action: &Action,
        expected: Stamp,
        progress: &mut Progress,
    ) -> Result<Stamp, TransferError> {
        let (source, destination) = self.plan.paths(action);
        let target = Location::Local(destination);
        let input = self.input(&action.source, expected)?;
        let metadata = input.metadata()?;
        let cancel = progress.cancellation();
        let parent = rustix::io::dup(&self.dirs[action.target.side]).map_err(io::Error::from)?;
        let mut published = None;
        with_open_file_staging(target.path(), Some(&cancel), &parent, |stage, dir, _| {
            crate::vfs::transfer::check_copy_space(expected.bytes, &target, stage)?;
            let payload = FILE_STAGING_PAYLOAD;
            let mut output = File::from(
                openat(
                    dir,
                    payload,
                    OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::RDWR
                        | OFlags::CLOEXEC,
                    Mode::from_raw_mode(0o600),
                )
                .map_err(io::Error::from)?,
            );
            let size = expected.bytes;
            let mut reader = CopyReader::new((&input).take(size), true);
            if progress.copy(&source, Some(size), &mut reader, &mut output)? != size {
                return Err(stale());
            }
            let digest = reader.finish().ok_or_else(stale)?;
            output.set_permissions(Permissions::from_mode(
                metadata.permissions().mode() & 0o777,
            ))?;
            progress.checkpoint()?;
            use std::os::fd::AsRawFd;
            // SAFETY: both handles remain open for the duration of this
            // metadata-only call. A null state requests system-managed storage.
            let result = unsafe {
                libc::fcopyfile(
                    input.as_raw_fd(),
                    output.as_raw_fd(),
                    std::ptr::null_mut(),
                    libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
                )
            };
            if result != 0 {
                return Err(io::Error::last_os_error().into());
            }
            output.set_modified(metadata.modified()?)?;
            output.sync_all()?;
            output.rewind()?;
            progress.verify_copy(&source, &target, size, digest, &mut output)?;
            let id = super::super::Identity::held(&output)?;
            self.vacant(&action.target)?;
            self.verify(&action.source, expected)?;
            let temp = Stamp::read(
                dir,
                payload,
                &self.plan.folders[action.target.side].identity,
            )
            .map_err(|_| stale())?;
            if temp.id != id || temp.bytes != size {
                return Err(stale());
            }
            progress.check_cancelled()?;
            renameat_with(
                dir,
                payload,
                &self.dirs[action.target.side],
                action.target.name.as_str(),
                RenameFlags::NOREPLACE,
            )
            .map_err(io::Error::from)?;
            published = Some(self.confirm(&action.target, id, size)?);
            Ok(())
        })?;
        published.ok_or_else(stale)
    }
}
