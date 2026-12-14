use super::{
    descriptor, identity, measure, metadata, root_scope, version, Budget, Candidate, Directory,
    Parent, ReadScope,
};
use crate::{
    file_error::{AccessAction, AccessError, MutationError, PublicationError},
    macos_file_url,
    operations::{Cancellation, Progress, TransferError},
    result_history::Outcome,
    vfs::{
        guarded_directory::{open_staging, retained, stale},
        transfer::{entry_metadata, with_preserved_empty_staging},
        Location,
    },
};
use objc2::rc::autoreleasepool;
use objc2_foundation::NSFileManager;
use rustix::fs::{statat, AtFlags, Stat};
use std::{ffi::OsStr, io, os::fd::OwnedFd, path::Path};

pub(crate) struct Plan {
    pub(super) root: Parent,
    pub(super) items: Vec<Candidate>,
}

#[derive(Default, Debug)]
pub(crate) struct Report {
    pub(crate) completed: usize,
    pub(crate) warnings: usize,
    pub(crate) cancelled: bool,
}

impl Plan {
    pub(crate) fn root(&self) -> &Path {
        self.root.location.path()
    }

    pub(crate) fn count(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn apply(self, progress: &mut Progress) -> Result<Report, TransferError> {
        self.apply_with(progress, system_trash)
    }

    pub(super) fn apply_with(
        self,
        progress: &mut Progress,
        mut trash: impl FnMut(&Path, &Path) -> Result<(), TransferError>,
    ) -> Result<Report, TransferError> {
        let root = &self.root.location;
        progress
            .results
            .plan_selected_items(self.items.iter().map(|item| root.join(&item.path)));
        let mut report = Report::default();
        let cancel = progress.cancellation();
        let result = (|| {
            progress.authorize(
                self.items
                    .iter()
                    .map(|item| crate::vfs::protection::Change::Delete(root.join(&item.path))),
            )?;
            let scope = root_scope(root, &cancel)?;
            self.root.verify().map_err(|_| stale(root))?;
            // If any planned item already changed while the job was queued,
            // do not even temporarily move the first item.
            for item in &self.items {
                cancel.check()?;
                let location = root.join(&item.path);
                let check = item
                    .parent_directory(&scope, &cancel)
                    .and_then(|_| item.verify_tree(&scope, &item.path, progress));
                if let Err(error) = check {
                    record_failure(progress, &location, &error);
                    return Err(error);
                }
            }
            for item in &self.items {
                progress.checkpoint()?;
                let source = root.join(&item.path);
                progress.item(source.path());
                progress.results.begin(&source);
                let result = item.move_checked(&scope, progress, &mut trash);
                let warning = match result {
                    Ok(warning) => warning,
                    Err(error) => {
                        record_failure(progress, &source, &error);
                        return Err(error);
                    }
                };
                report.completed += 1;
                let outcome = if warning.is_some() {
                    report.warnings += 1;
                    Outcome::CompletedWithWarning
                } else {
                    Outcome::Completed
                };
                progress
                    .results
                    .record_with_error(&source, outcome, warning.as_ref());
            }
            Ok(())
        })();
        match result {
            Ok(()) => Ok(report),
            Err(TransferError::Cancelled) => {
                progress.results.cancelled = true;
                report.cancelled = true;
                Ok(report)
            }
            Err(error) => Err(error),
        }
    }
}

fn record_failure(progress: &mut Progress, location: &Location, error: &TransferError) {
    let outcome = match error {
        TransferError::Cancelled => Outcome::Cancelled,
        TransferError::PublicationUnconfirmed(_) => Outcome::PublicationUnconfirmed,
        TransferError::Failed(_) => Outcome::Failed,
    };
    progress
        .results
        .record_with_error(location, outcome, Some(error));
}

fn system_trash(original: &Path, held: &Path) -> Result<(), TransferError> {
    autoreleasepool(|_| {
        let url = macos_file_url::from_path(held, true).map_err(|source| {
            AccessError::new(
                &Location::Local(held.into()),
                AccessAction::ResolvePath,
                io::Error::from(source),
            )
        })?;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| {
                MutationError::Trash {
                    path: original.into(),
                    source: ::trash::Error::Unknown {
                        description: error.localizedDescription().to_string(),
                    },
                }
                .into()
            })
    })
}

fn handle(dir: &Directory) -> Result<&OwnedFd, TransferError> {
    dir.descriptor.as_ref().ok_or_else(|| stale(&dir.location))
}

fn child(dir: &Directory, name: &OsStr) -> Result<Stat, TransferError> {
    statat(handle(dir)?, name, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|_| stale(&dir.location.join(name)))
}

impl Candidate {
    fn verify_parent(&self, parent: &Directory) -> Result<(), TransferError> {
        parent.verify()?;
        if identity(&metadata(handle(parent)?)?) != self.parent {
            return Err(stale(&parent.location));
        }
        if let Some(marker) = &self.marker
            && version(&child(parent, &marker.name)?, true) != marker.version
        {
            return Err(stale(&parent.location.join(&marker.name)));
        }
        Ok(())
    }

    fn parent_directory(
        &self,
        scope: &ReadScope,
        cancel: &Cancellation,
    ) -> Result<Directory, TransferError> {
        let root = &scope.parent.location;
        let relative = self.path.parent().ok_or_else(|| stale(root))?;
        let location = root.join(relative);
        let expected = entry_metadata(&location)?.ok_or_else(|| stale(&location))?;
        let parent = Directory::at(scope, relative, &expected, cancel)?;
        self.verify_parent(&parent)?;
        let name = self.path.file_name().ok_or_else(|| stale(root))?;
        if version(&child(&parent, name)?, true) != self.version {
            return Err(stale(&root.join(&self.path)));
        }
        Ok(parent)
    }

    fn verify_tree(
        &self,
        scope: &ReadScope,
        path: &Path,
        progress: &mut Progress,
    ) -> Result<(), TransferError> {
        let observed = measure(scope, path, self.id, &mut Budget::default(), progress)?;
        if observed.digest != self.tree {
            return Err(stale(&scope.parent.location.join(path)));
        }
        Ok(())
    }

    fn move_checked(
        &self,
        scope: &ReadScope,
        progress: &mut Progress,
        trash: &mut impl FnMut(&Path, &Path) -> Result<(), TransferError>,
    ) -> Result<Option<TransferError>, TransferError> {
        let original = scope.parent.location.join(&self.path);
        let name = self.path.file_name().ok_or_else(|| stale(&original))?;
        let cancel = progress.cancellation();
        let parent = self.parent_directory(scope, &cancel)?;
        let mut committed = false;
        // Empty-only cleanup must never recursively remove a retained folder,
        // even on cancellation, application failure or a rollback collision.
        let result =
            with_preserved_empty_staging(&original, &cancel, None, |stage, _, preserve| {
                *preserve = false;
                let held_scope = open_staging(stage)?;
                let backup = Directory::from_scope(&held_scope)?;
                if metadata(descriptor(&held_scope)?)?.st_dev != self.id.0 {
                    return Err(stale(stage));
                }
                self.verify_parent(&parent)?;
                backup.verify()?;
                if version(&child(&parent, name)?, true) != self.version {
                    return Err(stale(&original));
                }
                cancel.check()?;
                *preserve = true;
                if let Err(error) = parent.rename(name, &backup, name) {
                    if matches!(error, TransferError::PublicationUnconfirmed(_)) {
                        return Err(retained(error, stage));
                    }
                    *preserve = false;
                    return Err(error);
                }
                let held = backup.location.join(name);
                let send = (|| {
                    self.verify_tree(&held_scope, Path::new(name), progress)?;
                    scope.verify_root()?;
                    self.verify_parent(&parent)?;
                    parent.verify_absent(name)?;
                    backup.verify()?;
                    if identity(&child(&backup, name)?) != self.id {
                        return Err(stale(&held));
                    }
                    progress.item(original.path());
                    cancel.check()?;
                    trash(original.path(), held.path())
                })();
                if let Err(cause) = send {
                    let restore = (|| {
                        backup.verify()?;
                        parent.verify_absent(name)?;
                        if identity(&child(&backup, name)?) != self.id {
                            return Err(stale(&held));
                        }
                        backup.rename(name, &parent, name)?;
                        parent.verify()?;
                        if identity(&child(&parent, name)?) != self.id {
                            return Err(stale(&original));
                        }
                        Ok(())
                    })();
                    if let Err(restore) = restore {
                        return Err(TransferError::from(PublicationError::Rollback {
                            target: original.clone(),
                            backup: held,
                            cause,
                            restore,
                        })
                        .with_unconfirmed_publication());
                    }
                    *preserve = false;
                    return Err(cause);
                }
                committed = true;
                *preserve = false;
                Ok(())
            });
        match result {
            Ok(()) => Ok(None),
            Err(warning) if committed => Ok(Some(warning)),
            Err(error) => Err(error),
        }
    }
}
