//! Only a reviewed local photo rename registers a group. Ordinary moves and
//! all non-photo receipts stay on the original per-entry undo path.
use super::{
    entry_metadata, EntryMetadata, Location, Outcome, Progress, TransferError, UndoBatch,
    UndoEntry, UndoError, UndoOutcome,
};
use crate::vfs::{
    guarded_directory::stale,
    photo_sets::{
        execute::{rename_group, Step},
        Folder,
    },
};

impl UndoBatch {
    pub(in crate::vfs) fn push_photo_set(
        &mut self,
        receipts: Vec<UndoEntry>,
    ) -> Result<(), TransferError> {
        if receipts.is_empty()
            || !self.can_fit(receipts.len())
            || receipts.iter().any(|entry| entry.entries.len() != 1)
        {
            return Err(crate::vfs::photo_sets::too_many());
        }
        let count = receipts.len();
        self.weight += count;
        self.entries.extend(receipts);
        self.photo_groups.insert(self.entries.len(), count);
        Ok(())
    }

    pub(super) fn restore_photo_group(
        &mut self,
        count: usize,
        restored: usize,
        progress: &mut Progress,
        read_restored: &mut impl FnMut(&Location) -> Result<Option<EntryMetadata>, TransferError>,
    ) -> Result<Option<UndoOutcome>, TransferError> {
        let end = self.entries.len();
        let start = end - count;
        let entries = &self.entries[start..end];
        let result = restore_set(entries, progress, read_restored);
        let outcome = match &result {
            Ok(()) => Outcome::Completed,
            Err(TransferError::Cancelled) => {
                progress.results.cancelled = true;
                Outcome::Cancelled
            }
            Err(TransferError::PublicationUnconfirmed(_)) => Outcome::PublicationUnconfirmed,
            Err(TransferError::Failed(_)) => Outcome::Failed,
        };
        for entry in entries.iter().rev() {
            let capture = &entry.capture;
            progress
                .results
                .record_with_error(&capture.current, outcome, result.as_ref().err());
            if result.is_ok() {
                progress.activity.change(
                    crate::app::activity::Kind::Restored,
                    &capture.current,
                    &capture.original,
                );
            }
        }
        match result {
            Ok(()) => {
                self.entries.truncate(start);
                self.photo_groups.remove(&end);
                self.weight -= count;
                Ok(None)
            }
            Err(TransferError::Cancelled) => Ok(Some(UndoOutcome::Stopped {
                restored,
                remaining: end,
            })),
            Err(cause) => {
                // Keep the entire receipt on failure. A partial set cannot
                // pass the next preflight, even if a single name is now free.
                let uncertain = matches!(cause, TransferError::PublicationUnconfirmed(_));
                let error = TransferError::from(UndoError::Incomplete {
                    restored,
                    remaining: end,
                    cause,
                });
                Err(if uncertain {
                    error.with_unconfirmed_publication()
                } else {
                    error
                })
            }
        }
    }
}

fn restore_set(
    entries: &[UndoEntry],
    progress: &mut Progress,
    read_restored: &mut impl FnMut(&Location) -> Result<Option<EntryMetadata>, TransferError>,
) -> Result<(), TransferError> {
    let first = &entries[0].capture.current;
    let parent = first.parent().ok_or_else(|| stale(first))?;
    let folder = Folder::open(&parent)?;
    let cancel = progress.cancellation();
    let mut steps = Vec::with_capacity(entries.len());
    for entry in entries.iter().rev() {
        let current = &entry.capture.current;
        let original = &entry.capture.original;
        progress.results.begin(current);
        progress.item(current.path());
        entry.verify(&cancel)?;
        // A group contains individual local files in one directory only.
        let name = |location: &Location| {
            let value = location
                .path()
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(|| stale(location))?;
            if folder.path().join(value) != *location {
                return Err(stale(location));
            }
            Ok(value.to_owned())
        };
        let expected = entry
            .entries
            .get(current)
            .ok_or_else(|| stale(current))?
            .clone();
        if !expected.metadata.is_file() || expected.children.is_some() {
            return Err(stale(current));
        }
        let actual = entry_metadata(current)?.ok_or_else(|| stale(current))?;
        expected.verify_metadata(current, &actual)?;
        steps.push(Step {
            from: name(current)?,
            to: name(original)?,
            expected,
        });
    }
    rename_group(&folder, &steps, &cancel, || {
        for entry in entries.iter().rev() {
            entry.verify_restored(progress, read_restored)?;
        }
        Ok(())
    })
}
