//! An additive merge is separate from mirror sync. Only explicit file choices can
//! replace an object, and neither a link nor a type conflict can hide a deletion.
mod selection;
#[cfg(test)]
pub(super) mod tests;

use super::{
    apply::{finish, Execution},
    check_new_name, observe_folders, revalidate_folders, validate_sftp_source_path,
    verify_snapshot_mounts, Exclusions, Kind, Location, Observed, Progress, Snapshot, SyncChange,
    SyncReport, SyncRow, TransferError, ONE_WAY_ROLES,
};
pub(crate) use selection::{Decision, Entry, Item};
use std::{collections::BTreeSet, path::Path};

fn describe(entry: Option<&Observed>) -> Item {
    match entry.map(|entry| &entry.kind) {
        None => Item::Missing,
        Some(Kind::Directory) => Item::Folder,
        Some(Kind::Link(_)) => Item::Link,
        Some(Kind::File(digest)) => Item::File(*digest),
    }
}

pub(crate) struct MergePlan {
    folders: [Location; 2],
    observed: [Snapshot; 2],
    entries: Vec<Entry>,
    selected: [usize; 2],
}

impl MergePlan {
    pub(crate) fn build(
        folders: [Location; 2],
        progress: &mut Progress,
    ) -> Result<Self, TransferError> {
        let (_, observed) = observe_folders(
            &folders,
            ONE_WAY_ROLES,
            &Exclusions::default(),
            None,
            progress,
        )?;
        let cancel = progress.cancellation();
        let mut paths = BTreeSet::new();
        for path in observed.iter().flat_map(|tree| tree.entries.keys()) {
            cancel.check()?;
            if !path.as_os_str().is_empty() {
                paths.insert(path);
            }
        }
        let mut entries = Vec::with_capacity(paths.len());
        let mut paths = paths.into_iter().peekable();
        let mut barrier: Option<&Path> = None;
        while let Some(path) = paths.next() {
            cancel.check()?;
            let sides = observed
                .each_ref()
                .map(|tree| describe(tree.entries.get(path)));
            let branch = paths.peek().is_some_and(|next| next.starts_with(path));
            barrier = barrier.filter(|parent| path.starts_with(parent));
            let row = Entry::new(path.clone(), sides, branch, barrier.is_some());
            if branch && matches!(row.decision, Decision::Mismatch | Decision::Link) {
                barrier = Some(path);
            }
            entries.push(row);
        }
        drop(paths);
        verify_snapshot_mounts(&observed, &folders, ONE_WAY_ROLES, &cancel)?;
        Ok(Self {
            folders,
            observed,
            entries,
            selected: [0, 0],
        })
    }

    pub(crate) fn folders(&self) -> &[Location; 2] {
        &self.folders
    }
    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub(crate) fn selected(&self) -> [usize; 2] {
        self.selected
    }

    pub(crate) fn details(&self, index: usize) -> [(Item, Option<u64>); 2] {
        let path = &self.entries[index].path;
        self.observed.each_ref().map(|tree| {
            let item = tree.entries.get(path);
            let size =
                item.and_then(|entry| entry.version.metadata.details(&tree.root.join(path)).size);
            (describe(item), size)
        })
    }

    pub(crate) fn select(&mut self, index: usize, checked: bool) {
        let row = &mut self.entries[index];
        if row.selected != checked && row.decision.selectable() {
            let count = &mut self.selected[usize::from(row.decision == Decision::Replace)];
            if checked {
                *count += 1;
            } else {
                *count -= 1;
            }
            row.selected = checked;
        }
    }

    /// The bulk action never grants permission to replace a file.
    pub(crate) fn select_new(&mut self) {
        for index in 0..self.entries.len() {
            if self.entries[index].decision == Decision::Add {
                self.select(index, true);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.selected = [0, 0];
        for row in &mut self.entries {
            row.selected = false;
        }
    }

    pub(crate) fn apply(mut self, progress: &mut Progress) -> SyncReport {
        let mut completed = 0;
        let result = self.execute(progress, &mut completed);
        finish(result, completed, progress)
    }

    fn execute(
        &mut self,
        progress: &mut Progress,
        completed: &mut usize,
    ) -> Result<(), TransferError> {
        let cancel = progress.cancellation();
        cancel.check()?;
        let chosen = selection::included(&self.entries);
        let mut rows = Vec::with_capacity(chosen.len());
        let mut exclusions = Exclusions::default();
        for row in &self.entries {
            cancel.check()?;
            let change = match row.decision {
                Decision::Parent | Decision::Add if chosen.contains(row.path.as_path()) => {
                    SyncChange::Copy
                }
                Decision::Replace if row.selected => SyncChange::Replace,
                _ => continue,
            };
            rows.push(SyncRow {
                path: row.path.clone(),
                change,
                destination: 1,
            });
        }
        if rows.is_empty() {
            return Ok(());
        }
        let full = Execution {
            folders: &self.folders,
            observed: &self.observed,
            roles: ONE_WAY_ROLES,
            rows: &rows,
            exclusions: &exclusions,
        };
        full.plan_history(progress);
        full.authorize(progress)?;
        // A queue delay, confirmation prompt or external editor may have
        // invalidated even an unselected sibling. Check both complete trees.
        let scopes = revalidate_folders(
            &self.folders,
            ONE_WAY_ROLES,
            &self.observed,
            &exclusions,
            progress,
        )?;
        let [source, destination] = &mut self.observed;
        let mut new_names = BTreeSet::new();
        for row in &rows {
            cancel.check()?;
            if row.change == SyncChange::Copy {
                check_new_name(destination, &row.path, &mut new_names)?;
            }
            if source.root.remote() || destination.root.remote() {
                validate_sftp_source_path(&source.root, &row.path)?;
            }
        }
        // stage_source copies whole subtrees. Restrict its immutable input AND
        // the subsequent per-group source check to the same exact path set.
        // Never encode user filenames as globs, even for non-UTF-8 names.
        source.entries.retain(|path, _| {
            if path.as_os_str().is_empty() || chosen.contains(path.as_path()) {
                true
            } else {
                exclusions.omitted_for_merge.insert(path.clone());
                false
            }
        });
        let execution = Execution {
            folders: &self.folders,
            observed: &self.observed,
            roles: ONE_WAY_ROLES,
            rows: &rows,
            exclusions: &exclusions,
        };
        execution.apply_groups(&scopes, progress, completed, None)
    }
}
