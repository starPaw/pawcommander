use super::{membership, Choice, Folder, Member, Plan};
use crate::{
    app::activity::Kind,
    i18n::text,
    operations::{AccessStream, Cancellation, CopyReader, Progress, TransferError},
    result_history::Outcome,
    vfs::{
        copy_metadata,
        guarded_directory::{open_staging, stale, Directory},
        protection::Change,
        transfer::{
            entry_metadata, with_preserved_empty_staging, EntryMetadata, LocalEntryMetadata,
            TransferSourceEntry, TransferSourceManifest,
        },
        undo::Capture,
        Location,
    },
};
use std::{
    ffi::OsStr,
    io::{Read, Seek},
    path::Path,
};

pub(in crate::vfs) struct Step {
    pub(in crate::vfs) from: String,
    pub(in crate::vfs) to: String,
    pub(in crate::vfs) expected: TransferSourceEntry,
}

fn moved(step: &Step, folder: &Directory) -> Result<(), TransferError> {
    folder.verify()?;
    let path = folder.location.join(&step.to);
    if entry_metadata(&path)?.is_some_and(|meta| step.expected.matches_after_rename(&meta)) {
        Ok(())
    } else {
        Err(stale(&path))
    }
}

fn rollback(steps: &[Step], from: &Directory, to: &Directory) -> Result<(), TransferError> {
    let mut failure = None;
    for step in steps.iter().rev() {
        let restore = || {
            moved(step, to)?;
            from.require_absent(OsStr::new(&step.from))?;
            to.rename(OsStr::new(&step.to), from, OsStr::new(&step.from))?;
            let old = from.location.join(&step.from);
            if !entry_metadata(&old)?
                .is_some_and(|actual| step.expected.matches_after_rename(&actual))
            {
                return Err(stale(&old));
            }
            Ok(())
        };
        if let Err(error) = restore() {
            failure = Some(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Stop requests are honored before the first rename. Do not pause between
/// siblings or during rollback. Neither direction ever overwrites a file.
fn commit<T>(
    steps: &[Step],
    from: &Directory,
    to: &Directory,
    finish: impl FnOnce() -> Result<T, TransferError>,
) -> Result<T, TransferError> {
    let mut published = 0;
    let result = (|| {
        for step in steps {
            from.verify()?;
            let original = from.location.join(&step.from);
            let current = entry_metadata(&original)?.ok_or_else(|| stale(&original))?;
            step.expected.verify_metadata(&original, &current)?;
            to.require_absent(OsStr::new(&step.to))?;
            from.rename(OsStr::new(&step.from), to, OsStr::new(&step.to))?;
            published += 1;
        }
        for step in steps {
            moved(step, to)?;
        }
        finish()
    })();
    if let Err(ref cause) = result
        && let Err(problem) = rollback(&steps[..published], from, to)
    {
        return Err(TransferError::from(format!(
            "{} · {} · {}",
            text!("Не удалось вернуть весь комплект. Проверьте обе папки."),
            crate::i18n::file_error(cause),
            crate::i18n::file_error(&problem)
        ))
        .with_unconfirmed_publication());
    }
    result
}

// Undo uses the same no-replacement transaction in reverse. Nothing below
// the last cancellation check may stop between siblings or during rollback.
pub(in crate::vfs) fn rename_group<T>(
    folder: &Folder,
    steps: &[Step],
    cancel: &Cancellation,
    finish: impl FnOnce() -> Result<T, TransferError>,
) -> Result<T, TransferError> {
    folder.writable()?;
    let before = steps.iter().map(|s| s.from.as_str()).collect::<Vec<_>>();
    let after = steps.iter().map(|s| s.to.as_str()).collect::<Vec<_>>();
    membership::check(folder, &before, &after, Some(cancel))?;
    if cancel.is_requested() {
        return Err(TransferError::Cancelled);
    }
    commit(steps, &folder.directory, &folder.directory, || {
        let value = finish()?;
        membership::check(folder, &after, &before, None)?;
        for step in steps {
            moved(step, &folder.directory)?;
        }
        Ok(value)
    })
}

fn rename(folder: &Folder, choice: &Choice, progress: &mut Progress) -> Result<(), TransferError> {
    let mut receipts = Vec::new();
    let mut steps = Vec::new();
    let cancel = progress.cancellation().pausable_scan();
    if !progress.undo.can_fit(choice.set.members.len()) {
        return Err(super::too_many());
    }
    for member in &choice.set.members {
        progress.checkpoint()?;
        let source = folder.path().join(&member.name);
        let to = choice.name(member);
        let target = folder.path().join(&to);
        progress.item(source.path());
        let expected = member.stamp.clone().ok_or_else(|| stale(&source))?;
        expected.verify(&source, &cancel, true)?;
        let capture = Capture::before(&source, &target, None)?;
        let manifest =
            TransferSourceManifest::capture_move_observed(&source, &cancel, &mut |_, _| {})?;
        manifest.verify(&cancel, |_, _| {})?;
        receipts.push((capture, source, manifest));
        steps.push(Step {
            from: member.name.clone(),
            to,
            expected,
        });
    }
    progress.checkpoint()?;
    let verified = rename_group(folder, &steps, &cancel, || {
        let mut verified = Vec::new();
        for (capture, source, manifest) in receipts {
            verified.push(capture.finish(&source, &manifest)?);
        }
        Ok(verified)
    })?;
    progress.undo.push_photo_set(verified)
}

fn stage_file(
    input: &Folder,
    output: &Directory,
    member: &Member,
    name: &str,
    owned: &mut Vec<(String, std::fs::File)>,
    progress: &mut Progress,
) -> Result<TransferSourceEntry, TransferError> {
    let cancel = progress.cancellation().pausable_scan();
    let mut source = input.scope.require_file(Path::new(&member.name), &cancel)?;
    let path = input.path().join(&member.name);
    let stamp = member.stamp.as_ref().ok_or_else(|| stale(&path))?;
    stamp.verify_metadata(&path, &source.stamp().metadata)?;
    progress.results.begin(&path);
    progress.item(path.path());
    let mut file = output.exclusive_file(OsStr::new(name))?;
    owned.push((name.to_owned(), file.try_clone()?));
    let size = member.bytes;
    let (_, actual, reader) = source.stream();
    if actual != size {
        return Err(stale(&path));
    }
    let mut data = CopyReader::new(AccessStream::new(reader, &path).take(size), true);
    let location = output.location.join(name);
    let written = progress.copy(
        path.path(),
        Some(size),
        &mut data,
        &mut AccessStream::new(&mut file, &location),
    )?;
    let digest = data.finish().ok_or_else(|| stale(&path))?;
    if written != size || member.digest.is_some_and(|expected| digest != expected) {
        return Err(stale(&path));
    }
    file.sync_all()?;
    if file.metadata()?.len() != size {
        return Err(stale(&location));
    }
    file.rewind()?;
    progress.verify_copy(
        path.path(),
        &location,
        size,
        digest,
        &mut AccessStream::new(&mut file, &location),
    )?;
    source.verify(&cancel)?;
    let wanted = copy_metadata::Attributes::from_entry(&stamp.metadata);
    let warning = copy_metadata::finish_local_file(&location, &wanted, &file)?;
    progress.results.note_metadata(&path, warning);
    file.sync_all()?;
    Ok(TransferSourceEntry {
        metadata: EntryMetadata::Local(LocalEntryMetadata::from_file(&file, file.metadata()?)),
        children: None,
    })
}

// Never recursively clear the stage. Drop only the named payloads that
// still refer to the open files we created, then ask for an empty rmdir.
fn discard_owned(
    stage: &Directory,
    owned: &[(String, std::fs::File)],
) -> Result<(), TransferError> {
    use rustix::fs::{unlinkat, AtFlags};
    let parent = stage
        .descriptor
        .as_ref()
        .ok_or_else(|| stale(&stage.location))?;
    for (name, file) in owned {
        stage.verify()?;
        let path = stage.location.join(name);
        let identity = EntryMetadata::Local(LocalEntryMetadata::from_file(file, file.metadata()?));
        if !entry_metadata(&path)?.is_some_and(|current| identity.same_object(&current)) {
            return Err(stale(&path));
        }
        unlinkat(parent, name.as_str(), AtFlags::empty()).map_err(std::io::Error::from)?;
    }
    Ok(())
}

pub(in crate::vfs) fn copy_set(
    input: &Folder,
    output: &Folder,
    choice: &Choice,
    progress: &mut Progress,
) -> Result<(), TransferError> {
    input.verify()?;
    output.verify()?;
    let cancel = progress.cancellation().pausable_scan();
    crate::fs_ops::check_local_copy_space(choice.set.bytes()?, output.path().path())?;
    let target = output.path().join(&choice.stem);
    let parent = output
        .directory
        .descriptor
        .as_ref()
        .ok_or_else(|| stale(output.path()))?;
    let mut published = false;
    let mut mount =
        crate::smb::MutationMount::new(crate::file_error::SmbMutationAction::CreateFile);
    mount.check(output.path().path())?;
    let result = with_preserved_empty_staging(
        &target,
        &cancel,
        Some((parent, &mount)),
        |location, held, preserve| {
            let held = held.ok_or_else(|| stale(location))?;
            let stage = Directory::from_scope(&open_staging(location)?)?;
            let expected =
                EntryMetadata::Local(LocalEntryMetadata::from_file(held, held.metadata()?));
            if !stage.current_metadata()?.same_object(&expected) {
                return Err(stale(location));
            }
            let mut owned = Vec::new();
            let result = (|| {
                let mut steps = Vec::new();
                for (index, member) in choice.set.members.iter().enumerate() {
                    progress.checkpoint()?;
                    let from = format!("member-{index}");
                    let expected = stage_file(input, &stage, member, &from, &mut owned, progress)?;
                    steps.push(Step {
                        from,
                        to: choice.name(member),
                        expected,
                    });
                }
                for member in &choice.set.members {
                    let path = input.path().join(&member.name);
                    member
                        .stamp
                        .as_ref()
                        .ok_or_else(|| stale(&path))?
                        .verify(&path, &cancel, true)?;
                }
                input.verify()?;
                output.verify()?;
                for step in &steps {
                    output.directory.require_absent(OsStr::new(&step.to))?;
                }
                progress.checkpoint()?;
                // A pause during staging can let an unrelated XMP or another image
                // arrive without occupying any of our exact output filenames.
                let before = choice
                    .set
                    .members
                    .iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>();
                let after = steps.iter().map(|s| s.to.as_str()).collect::<Vec<_>>();
                membership::check(input, &before, &[], Some(&cancel))?;
                membership::check(output, &[], &after, Some(&cancel))?;
                if cancel.is_requested() {
                    return Err(TransferError::Cancelled);
                }
                commit(&steps, &stage, &output.directory, || {
                    membership::check(input, &before, &[], None)?;
                    let uninterrupted = Cancellation::default();
                    for member in &choice.set.members {
                        let path = input.path().join(&member.name);
                        member.stamp.as_ref().ok_or_else(|| stale(&path))?.verify(
                            &path,
                            &uninterrupted,
                            true,
                        )?;
                    }
                    membership::check(output, &after, &[], None)?;
                    for step in &steps {
                        moved(step, &output.directory)?;
                    }
                    Ok(())
                })
            })();
            published = result.is_ok();
            if matches!(result, Err(TransferError::PublicationUnconfirmed(_))) {
                return result;
            }
            if result.is_err() {
                discard_owned(&stage, &owned)?;
            }
            *preserve = false;
            result
        },
    );
    if published {
        result.map_err(TransferError::with_unconfirmed_publication)
    } else {
        result
    }
}

pub(in crate::vfs) fn record_set(
    input: &Location,
    output: &Location,
    choice: &Choice,
    rename: bool,
    result: &Result<(), TransferError>,
    progress: &mut Progress,
) {
    let outcome = match result {
        Ok(()) => Outcome::Completed,
        Err(TransferError::Cancelled) => Outcome::Cancelled,
        Err(TransferError::PublicationUnconfirmed(_)) => Outcome::PublicationUnconfirmed,
        Err(_) => Outcome::Failed,
    };
    for member in &choice.set.members {
        let source = input.join(&member.name);
        let target = output.join(choice.name(member));
        if result.is_ok() {
            if rename {
                progress.activity.change(Kind::Renamed, &source, &target);
            } else {
                progress.activity.record(Kind::Copied, &target);
            }
        }
        progress
            .results
            .record_with_error(&source, outcome, result.as_ref().err());
    }
}

impl Plan {
    pub(crate) fn apply(self, progress: &mut Progress) -> Result<String, TransferError> {
        let input = self.source.path();
        let output = self.target.path();
        progress.set_copy_verification(true);
        progress.results.plan(self.lines.iter().map(|line| {
            (
                input.join(&line.before),
                Some(output.join(&line.after).display()),
            )
        }));
        self.check(progress)?;
        progress.authorize(self.lines.iter().map(|line| {
            let target = output.join(&line.after);
            if self.rename {
                Change::Move(input.join(&line.before), target)
            } else {
                Change::Create(target)
            }
        }))?;
        self.check(progress)?;
        if !self.rename {
            let bytes = self.choices.iter().try_fold(0u64, |sum, row| {
                sum.checked_add(row.set.bytes()?)
                    .ok_or_else(super::too_many)
            })?;
            crate::fs_ops::check_local_copy_space(bytes, output.path())?;
        }
        for choice in &self.choices {
            progress.checkpoint()?;
            let result = if self.rename {
                rename(&self.source, choice, progress)
            } else {
                copy_set(&self.source, &self.target, choice, progress)
            };
            record_set(input, output, choice, self.rename, &result, progress);
            result?;
        }
        Ok(format!(
            "{} {}",
            if self.rename {
                text!("Переименовано комплектов")
            } else {
                text!("Скопировано комплектов")
            },
            self.choices.len()
        ))
    }
}

#[test]
fn photo_sets_late_second_collision_restores_first_without_touching_the_intruder() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Folder::open(&Location::Local(temp.path().canonicalize().unwrap())).unwrap();
    let files = ["one.CR3", "one.jpg"];
    let mut steps = Vec::new();
    for file in files {
        let source = folder.path().join(file);
        std::fs::write(source.path(), file).unwrap();
        let expected = TransferSourceEntry {
            metadata: entry_metadata(&source).unwrap().unwrap(),
            children: None,
        };
        steps.push(Step {
            from: file.into(),
            to: file.replace("one", "new"),
            expected,
        });
    }
    std::fs::write(folder.path().join("new.jpg").path(), "foreign").unwrap();
    assert!(commit(&steps, &folder.directory, &folder.directory, || Ok(())).is_err());
    assert_eq!(
        std::fs::read(folder.path().join("one.CR3").path()).unwrap(),
        b"one.CR3"
    );
    assert_eq!(
        std::fs::read(folder.path().join("new.jpg").path()).unwrap(),
        b"foreign"
    );
    assert!(!folder.path().join("new.CR3").path().exists());
}
