//! Prepare a project against a held local directory. Populate, verify and
//! exclusively publish its complete root in a single rename.
mod model;
#[cfg(test)]
mod tests;

pub(crate) use model::{Issue, Library, Template, MAX_NODES, MAX_TEXT};

use super::{
    compare::scan,
    guarded_directory::{open_bound_staging, stale, Directory},
    read_scope::ReadScope,
    staged_file::StagedFile,
    transfer::with_open_sync_staging,
    Location,
};
use crate::{
    file_error::{AccessError, RecoveryNotice, SmbMutationAction},
    i18n::text,
    operations::{Progress, TransferError},
    result_history::Outcome,
    smb::MutationMount,
};
use icu_normalizer::ComposingNormalizerBorrowed;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ffi::OsStr, io::Write, path::Path};

pub(crate) fn problem(issue: Issue) -> String {
    match issue {
        Issue::Name(name) => crate::tr_format!(
            "Invalid project name or component: {name}. Enter one name of up to 255 bytes.",
            name = name.escape_debug()
        ),
        Issue::Duplicate(name) => crate::tr_format!(
            "Another item in the same folder uses the name {name}.",
            name = name.escape_debug()
        ),
        Issue::Structure => {
            text!("В дереве должно быть не более 128 элементов и 16 уровней вложенности.").into()
        }
        Issue::Text => {
            text!("Допустим текст без нулевых символов до 64 КиБ на файл и до 256 КиБ на проект.")
                .into()
        }
        Issue::Title => text!("Укажите название шаблона длиной до 80 символов.").into(),
        Issue::Library => text!("Библиотека вмещает до 16 шаблонов и до 1 МиБ данных.").into(),
    }
}

pub(crate) struct Plan {
    selected: Location,
    scope: ReadScope,
    destination: Directory,
    mount: MutationMount,
    tree: Template,
}

impl Plan {
    pub(crate) fn prepare(
        selected: Location,
        template: &Template,
        name: &str,
        date: &str,
        progress: &mut Progress,
    ) -> Result<Self, TransferError> {
        progress.checkpoint()?;
        let tree = template.render(name, date).map_err(problem)?;
        let local = text!("Для проекта выберите локальную папку.");
        let path = selected.local().ok_or(local)?;
        let mut mount = MutationMount::new(SmbMutationAction::CreateFolder);
        mount.check(path)?;
        let scope = ReadScope::open_with_smb(&selected, &mut mount)?;
        if mount.is_owned() {
            return Err(local.into());
        }
        let destination = Directory::from_scope(&scope)?;
        let plan = Self {
            selected,
            scope,
            destination,
            mount,
            tree,
        };
        plan.check(progress)?;
        Ok(plan)
    }

    pub(crate) fn tree(&self) -> &Template {
        &self.tree
    }

    pub(crate) fn target(&self) -> Location {
        self.selected.join(&self.tree.nodes[0].name)
    }

    fn check(&self, progress: &mut Progress) -> Result<(), TransferError> {
        progress.checkpoint()?;
        self.scope.verify_selected_root(&self.selected)?;
        self.destination
            .require_absent(OsStr::new(&self.tree.nodes[0].name))?;
        Ok(())
    }

    pub(crate) fn apply(self, progress: &mut Progress) -> Result<String, TransferError> {
        let target = self.target();
        progress.results.plan_selected_items([target.clone()]);
        progress.results.begin(&target);
        let mut published = false;
        let result = self.publish(progress, &mut published);
        if published {
            progress
                .activity
                .record(crate::app::activity::Kind::Created, &target);
        }
        let outcome = match &result {
            Ok(()) => Outcome::Completed,
            Err(_) if published => Outcome::CompletedWithWarning,
            Err(TransferError::Cancelled) => {
                progress.results.cancelled = true;
                Outcome::Cancelled
            }
            Err(TransferError::PublicationUnconfirmed(_)) => Outcome::PublicationUnconfirmed,
            Err(TransferError::Failed(_)) => Outcome::Failed,
        };
        progress
            .results
            .record_with_error(&target, outcome, result.as_ref().err());
        let path = target.display();
        let message = crate::tr_format!("Project created at {path}.", path = path.escape_debug());
        match result {
            Ok(()) => Ok(message),
            Err(error) if published => {
                let warning = crate::tr_format!(
                    "Cleanup warning: {error}",
                    error = crate::i18n::file_error(&error)
                );
                Ok(format!("{message}\n{warning}"))
            }
            Err(error) => Err(error),
        }
    }

    fn publish(&self, progress: &mut Progress, published: &mut bool) -> Result<(), TransferError> {
        self.check(progress)?;
        let root = OsStr::new(&self.tree.nodes[0].name);
        let target = self.destination.location.join(root);
        let parent = self
            .destination
            .descriptor
            .as_ref()
            .ok_or_else(|| stale(&target))?;
        let cancel = progress.cancellation();
        with_open_sync_staging(
            &target,
            &cancel,
            parent,
            None,
            |staging, handle, preserve| {
                *preserve = false;
                self.check(progress)?;
                let scope = open_bound_staging(staging, &self.mount, handle)?;
                let stage = Directory::from_scope(&scope)?;
                let payload = OsStr::new("incoming");
                let incoming = stage.exclusive_directory(payload)?;
                populate(&incoming, &self.tree, 0, &target, progress)?;
                verify(&scope, Path::new(payload), &self.tree, 0, progress)?;
                self.check(progress)?;
                incoming.verify()?;
                stage.verify()?;
                cancel.check()?;
                match stage.rename(payload, &self.destination, root) {
                    Ok(()) => {
                        *published = true;
                        Ok(())
                    }
                    Err(error @ TransferError::PublicationUnconfirmed(_)) => {
                        *preserve = true;
                        Err(error.with_retained_staging(staging, RecoveryNotice::InspectStaging))
                    }
                    Err(error) => Err(error),
                }
            },
        )
    }
}

fn populate(
    parent: &Directory,
    tree: &Template,
    index: usize,
    target: &Location,
    progress: &mut Progress,
) -> Result<(), TransferError> {
    for child in tree.children(index) {
        progress.checkpoint()?;
        let node = &tree.nodes[child];
        let name = OsStr::new(&node.name);
        let path = target.join(name);
        progress.item(path.path());
        if let Some(text) = &node.body {
            let file = parent.exclusive_file(name)?;
            let mut output = StagedFile::from_local(file, &path, progress.cancellation());
            for chunk in text.as_bytes().chunks(16 * 1024) {
                progress.checkpoint()?;
                output
                    .write_all(chunk)
                    .map_err(|error| AccessError::write(&path, error))?;
            }
            output.close()?;
        } else {
            let directory = parent.exclusive_directory(name)?;
            populate(&directory, tree, child, &path, progress)?;
            directory.verify()?;
        }
    }
    Ok(())
}

fn verify(
    scope: &ReadScope,
    relative: &Path,
    tree: &Template,
    index: usize,
    progress: &mut Progress,
) -> Result<(), TransferError> {
    let cancel = progress.cancellation();
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let mut remaining: BTreeMap<_, _> = tree
        .children(index)
        .map(|i| (nfc.normalize(&tree.nodes[i].name).into_owned(), i))
        .collect();
    let folder = scope.parent.location.join(relative);
    scan::visit(scope, relative, &cancel, &mut |name, entry| {
        let path = relative.join(&name);
        let location = folder.join(&name);
        let key = name.to_str().ok_or_else(|| stale(&location))?;
        let child = remaining
            .remove(nfc.normalize(key).as_ref())
            .ok_or_else(|| stale(&location))?;
        match (entry, &tree.nodes[child].body) {
            (scan::Entry::Directory, None) => verify(scope, &path, tree, child, progress),
            (scan::Entry::File(_), Some(text)) => {
                let mut file = scope.require_file(&path, &cancel)?;
                let expected: [u8; 32] = Sha256::digest(text.as_bytes()).into();
                if file.stream().1 != text.len() as u64
                    || file.digest(progress, &cancel)? != expected
                {
                    return Err(stale(&location));
                }
                Ok(())
            }
            (scan::Entry::Unreadable(error), _) => Err(error),
            _ => Err(stale(&location)),
        }
    })?;
    if !remaining.is_empty() {
        return Err(stale(&folder));
    }
    Ok(())
}
