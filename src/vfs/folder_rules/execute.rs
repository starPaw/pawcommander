//! Run only inside the ordinary file queue, using its current protection gate.
//! All changes stay on one local volume and use no-replace descriptor renames.
use super::{
    changed, first_match, scan::absent, Filter, Identity, Plan, Root, Row, Stamp, TransferError,
};
use crate::{
    operations::Progress,
    result_history::Outcome,
    vfs::{protection::Change, Location},
};
use rustix::fs::{mkdirat, renameat_with, Mode, RenameFlags};
use std::{collections::BTreeMap, fs::File, io, path::Path};

impl Row {
    fn source(&self, path: &Path) -> Location {
        Location::Local(path.join(&self.name))
    }
    fn target(&self, path: &Path) -> Location {
        Location::Local(path.join(&self.folder).join(&self.name))
    }

    fn change(&self, path: &Path) -> Change {
        // A missing destination's parent cannot be canonicalized by the gate.
        // Cover the new directory itself and every descendant before mkdirat.
        let target = if self.parent.is_none() {
            Location::Local(path.join(&self.folder))
        } else {
            self.target(path)
        };
        Change::Move(self.source(path), target)
    }

    fn verify_source(
        &self,
        dir: &File,
        root: &Root,
        filters: &[Filter],
    ) -> Result<(), TransferError> {
        if first_match(
            filters,
            &self.name,
            &self.stamp,
            chrono::Utc::now().timestamp(),
        ) != Some(self.rule)
            || Stamp::read(dir, &self.name, root)? != self.stamp
        {
            return Err(changed());
        }
        Ok(())
    }

    fn verify_target(
        &self,
        dir: &File,
        root: Root,
        expected: Option<Identity>,
    ) -> Result<Option<File>, TransferError> {
        match root.child(dir, &self.folder)? {
            None if expected.is_none() => Ok(None),
            Some((id, child)) if Some(id) == expected && absent(&child, &self.name) => {
                Ok(Some(child))
            }
            _ => Err(changed()),
        }
    }
}

impl Plan {
    /// Never change the set of sources or retarget after preview. Validate the
    /// entire batch after the queue wait and again following the protection prompt.
    fn recheck(&self, p: &mut Progress, filters: &[Filter]) -> Result<File, TransferError> {
        p.checkpoint()?;
        let (_, dir) = Root::open(self.path(), Some(self.root))?;
        for row in &self.rows {
            p.checkpoint()?;
            p.results.begin(&row.source(self.path()));
            row.verify_source(&dir, &self.root, filters)?;
            row.verify_target(&dir, self.root, row.parent)?;
            p.results.clear_active();
        }
        self.root.verify(self.path())?;
        Ok(dir)
    }

    pub(crate) fn execute(
        &self,
        progress: &mut Progress,
        mut moved: impl FnMut(Location),
    ) -> Result<(), TransferError> {
        progress.results.plan_selected_items_with_targets(
            self.rows
                .iter()
                .map(|r| (r.source(self.path()), Some(r.target(self.path()).display()))),
        );
        let filters = self.profile.compile()?;
        self.recheck(progress, &filters)?;
        progress.authorize(self.rows.iter().map(|r| r.change(self.path())))?;
        let dir = self.recheck(progress, &filters)?;
        let mut created = BTreeMap::new();
        for row in &self.rows {
            let source = row.source(self.path());
            progress.checkpoint()?;
            progress.item(source.path());
            progress.results.begin(&source);
            let mut expected = row.parent.or_else(|| created.get(&row.folder).copied());
            self.root.verify(self.path())?;
            if expected.is_none() {
                row.verify_source(&dir, &self.root, &filters)?;
                progress.check_cancelled()?;
                mkdirat(&dir, row.folder.as_str(), Mode::from_raw_mode(0o700))
                    .map_err(io::Error::from)?;
                let (id, _) = self.root.child(&dir, &row.folder)?.ok_or_else(changed)?;
                created.insert(row.folder.clone(), id);
                expected = Some(id);
            }
            progress.checkpoint()?;
            self.root.verify(self.path())?;
            let child = row
                .verify_target(&dir, self.root, expected)?
                .ok_or_else(changed)?;
            row.verify_source(&dir, &self.root, &filters)?;
            progress.check_cancelled()?;
            renameat_with(
                &dir,
                row.name.as_str(),
                &child,
                row.name.as_str(),
                RenameFlags::NOREPLACE,
            )
            .map_err(io::Error::from)?;
            // A concurrent external rename cannot safely be reversed. Preserve
            // the published entry, report uncertainty and stop the batch.
            if Stamp::read(&child, &row.name, &self.root)
                .map(|s| s.id)
                .ok()
                != Some(row.stamp.id)
                || self.root.verify(self.path()).is_err()
                || self
                    .root
                    .child(&dir, &row.folder)
                    .ok()
                    .flatten()
                    .map(|v| v.0)
                    != expected
            {
                let message = crate::i18n::text!(
                    "Перенос выполнен, но результат не подтверждён. Проверьте обе папки."
                );
                progress.results.record(
                    &source,
                    None,
                    Outcome::PublicationUnconfirmed,
                    Some(message.into()),
                );
                return Err(message.into());
            }
            progress
                .results
                .record(&source, None, Outcome::Completed, None);
            progress.activity.change(
                crate::app::activity::Kind::Moved,
                &source,
                &row.target(self.path()),
            );
            moved(source);
        }
        Ok(())
    }
}
