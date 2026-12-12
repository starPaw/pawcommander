use super::{
    known,
    tree::{open_known, Identity},
    Plan, Row, Status,
};
use crate::{
    i18n::text,
    operations::{Progress, TransferError},
    vfs::{
        guarded_directory::stale,
        photo_sets::{
            self,
            execute::{copy_set, record_set},
            Folder,
        },
        protection::Change,
        Location,
    },
};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

impl Plan {
    fn selected(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|row| row.status == Status::New)
    }

    /// The protection gate resolves an existing parent. If the event or a
    /// descendant is missing, protect its first new directory as a whole.
    fn additions(&self) -> BTreeSet<PathBuf> {
        let mut changes = BTreeSet::new();
        for row in self.selected() {
            let mut relative = PathBuf::new();
            for component in row.destination.iter() {
                relative.push(component);
                if self.target.id(&relative).is_none() {
                    break;
                }
            }
            if self.target.id(&relative).is_none() {
                changes.insert(relative);
            } else {
                for member in &row.choice.set.members {
                    changes.insert(relative.join(&member.name));
                }
            }
        }
        changes
    }

    fn destination(
        &self,
        path: &Path,
        created: &mut HashMap<PathBuf, Identity>,
        progress: &mut Progress,
    ) -> Result<Folder, TransferError> {
        let mut relative = PathBuf::new();
        let mut parent = self.target.open(&self.library, &relative, progress)?;
        for name in path.iter() {
            progress.checkpoint()?;
            relative.push(name);
            let id = if let Some(id) = self
                .target
                .id(&relative)
                .or_else(|| created.get(&relative).copied())
            {
                id
            } else {
                parent.writable()?;
                let child = parent.directory.exclusive_directory(name)?;
                let id = Identity::directory(&child)?;
                created.insert(relative.clone(), id);
                id
            };
            parent = open_known(&self.library, &relative, id, progress)?;
        }
        parent.writable()?;
        Ok(parent)
    }

    fn files(&self) -> impl Iterator<Item = (Location, Option<String>)> + '_ {
        self.selected().flat_map(move |row| {
            row.choice.set.members.iter().map(move |member| {
                let source = self.card.path().join(row.folder.join(&member.name));
                let target = self.target().join(row.destination.join(&member.name));
                (source, Some(target.display()))
            })
        })
    }

    pub(crate) fn apply(self, progress: &mut Progress) -> Result<String, TransferError> {
        if !self.ready() {
            return Err(stale(self.target()));
        }
        progress.set_copy_verification(true);
        progress.results.plan(self.files());
        self.verify(progress)?;
        progress.authorize(
            self.additions()
                .into_iter()
                .map(|path| Change::Create(self.target().join(path))),
        )?;
        self.verify(progress)?;
        if known(&self.library, &self.target, &self.sizes, progress)? != self.existing {
            return Err(stale(self.target()));
        }
        self.verify(progress)?;
        let mut created = HashMap::new();
        let mut inspected = BTreeSet::new();
        for row in self.selected() {
            progress.checkpoint()?;
            let source = self.source.open(&self.card, &row.folder, progress)?;
            let target = self.destination(&row.destination, &mut created, progress)?;
            if inspected.insert(&row.destination) {
                let names = photo_sets::inspect(&target, progress)?;
                if self
                    .selected()
                    .filter(|item| item.destination == row.destination)
                    .any(|item| names.conflicts(&item.choice, false).is_some())
                {
                    return Err(stale(target.path()));
                }
            }
            let result = copy_set(&source, &target, &row.choice, progress);
            record_set(
                source.path(),
                target.path(),
                &row.choice,
                false,
                &result,
                progress,
            );
            result?;
        }
        Ok(format!(
            "{} {} · {} {}",
            text!("Импортировано комплектов"),
            self.new,
            text!("Пропущено комплектов"),
            self.rows.len() - self.new
        ))
    }
}
