//! Read a local card into a separate local library. A content index lives only
//! for this review. A new review checks every candidate anywhere in the library.
mod execute;
mod metadata;
#[cfg(test)]
mod tests;
mod tree;

use super::{
    guarded_directory::stale,
    photo_sets::{self, Choice, Folder, Index, Part, Set},
    Location,
};
use crate::{
    i18n::text,
    operations::{Progress, TransferError},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use tree::{Identity, Tree};

type Digest = [u8; 32];

pub(crate) fn valid_event(event: &str) -> bool {
    photo_sets::valid_stem(event)
        && event.len() <= 128
        && !event
            .chars()
            .any(|ch| matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn limit() -> TransferError {
    text!("Слишком много снимков, файлов или уровней вложенности. Выберите меньшую папку.")
        .to_owned()
        .into()
}
fn overlap() -> TransferError {
    text!(
        "Карта и медиатека должны находиться в разных, не вложенных друг в друга локальных папках."
    )
    .to_owned()
    .into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    New,
    Duplicate,
    Partial,
    Ambiguous,
    Conflict,
}
impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::New => text!("Новый комплект"),
            Self::Duplicate => text!("Уже учтено по SHA-256"),
            Self::Partial => text!("Часть снимков уже есть"),
            Self::Ambiguous => text!("Неоднозначный комплект"),
            Self::Conflict => text!("Имя занято или недопустимо"),
        }
    }
}

pub(crate) struct Row {
    pub(crate) folder: PathBuf,
    pub(crate) destination: PathBuf,
    pub(crate) status: Status,
    pub(crate) choice: Choice,
    pub(crate) file_date: bool,
    pub(crate) unknown_camera: bool,
}
impl Row {
    fn candidate(folder: &Path, set: Arc<Set>) -> Self {
        Self {
            folder: folder.into(),
            destination: PathBuf::new(),
            status: Status::Ambiguous,
            choice: Choice {
                stem: set.stem.clone(),
                set,
            },
            file_date: false,
            unknown_camera: false,
        }
    }
    fn images(&self) -> impl Iterator<Item = Digest> + '_ {
        self.choice
            .set
            .members
            .iter()
            .filter(|m| m.part != Part::Xmp)
            .filter_map(|m| m.digest)
    }
}

pub(crate) struct Plan {
    card: Folder,
    library: Folder,
    source: Tree,
    target: Tree,
    sizes: HashSet<u64>,
    existing: HashSet<Digest>,
    pub(crate) rows: Vec<Row>,
    pub(crate) bytes: u64,
    pub(crate) new: usize,
    pub(crate) duplicates: usize,
}
impl Plan {
    pub(crate) fn ready(&self) -> bool {
        self.new > 0
    }
    pub(crate) fn target(&self) -> &Location {
        self.library.path()
    }
    fn verify(&self, progress: &mut Progress) -> Result<(), TransferError> {
        self.library.writable()?;
        if self.source != Tree::read(&self.card, true, progress)? {
            return Err(stale(self.card.path()));
        }
        if self.target != Tree::read(&self.library, false, progress)? {
            return Err(stale(self.target()));
        }
        if self.ready() {
            crate::fs_ops::check_local_copy_space(self.bytes, self.target().path())?;
        }
        Ok(())
    }
}

fn inventory(
    card: &Folder,
    tree: &Tree,
    event: &str,
    progress: &mut Progress,
) -> Result<(Vec<Row>, HashSet<u64>), TransferError> {
    let mut rows = Vec::new();
    let mut sizes = HashSet::new();
    let cancel = progress.cancellation().pausable_scan();
    for path in tree.file_folders() {
        let folder = tree.open(card, path, progress)?;
        let index = photo_sets::inspect(&folder, progress)?;
        for mut set in index.sets.into_values() {
            progress.checkpoint()?;
            if rows.len() >= photo_sets::MAX_SETS {
                return Err(limit());
            }
            if !set.available
                || set
                    .members
                    .iter()
                    .any(|m| m.part != Part::Xmp && m.bytes == 0)
            {
                rows.push(Row::candidate(path, set));
                continue;
            }
            for member in &mut Arc::make_mut(&mut set).members {
                let mut file = folder
                    .scope
                    .require_file(Path::new(&member.name), &cancel)?;
                member.digest = Some(file.digest(progress, &cancel)?);
                if member.part != Part::Xmp {
                    sizes.insert(member.bytes);
                }
            }
            let details = metadata::describe(&folder, tree, path, &set, event, progress)?;
            rows.push(Row {
                destination: details.path,
                status: Status::New,
                file_date: details.file_date,
                unknown_camera: details.unknown_camera,
                ..Row::candidate(path, set)
            });
        }
    }
    Ok((rows, sizes))
}

fn known(
    library: &Folder,
    tree: &Tree,
    sizes: &HashSet<u64>,
    progress: &mut Progress,
) -> Result<HashSet<Digest>, TransferError> {
    let mut existing = HashSet::new();
    let cancel = progress.cancellation().pausable_scan();
    for (path, size) in tree.files() {
        progress.checkpoint()?;
        if !sizes.contains(&size) {
            continue;
        }
        existing.insert(
            library
                .scope
                .require_file(path, &cancel)?
                .digest(progress, &cancel)?,
        );
    }
    Ok(existing)
}

fn assign(plan: &mut Plan, progress: &mut Progress) -> Result<(), TransferError> {
    // A JPEG with two sidecars must not displace a RAW + JPEG pair.
    // Prefer image coverage, then sidecars, then stable card order.
    plan.rows
        .sort_by_key(|row| std::cmp::Reverse((row.images().count(), row.choice.set.members.len())));
    let mut occupied = HashSet::new();
    let mut components = HashMap::<PathBuf, PathBuf>::new();
    let mut digests = plan.existing.clone();
    let mut indices = HashMap::<PathBuf, Index>::new();
    for row in &mut plan.rows {
        progress.checkpoint()?;
        if row.status != Status::New {
            continue;
        }
        let matching = row
            .images()
            .filter(|digest| digests.contains(digest))
            .count();
        if matching > 0 {
            row.status = if matching == row.images().count() {
                plan.duplicates += 1;
                Status::Duplicate
            } else {
                Status::Partial
            };
            continue;
        }
        let folder = &row.destination;
        let key = photo_sets::key(folder.to_str().ok_or_else(limit)?);
        if plan.target.blocked(folder)
            || components
                .get(Path::new(&key))
                .is_some_and(|path| path != folder)
        {
            row.status = Status::Conflict;
            continue;
        }
        if !indices.contains_key(folder) {
            let index = if plan.target.id(folder).is_some() {
                let output = plan.target.open(&plan.library, folder, progress)?;
                output.writable()?;
                photo_sets::inspect(&output, progress)?
            } else {
                Index::default()
            };
            indices.insert(folder.clone(), index);
        }
        if indices[folder].conflicts(&row.choice, false).is_some()
            || !occupied.insert((key.clone(), photo_sets::key(&row.choice.stem)))
        {
            row.status = Status::Conflict;
            continue;
        }
        components.insert(PathBuf::from(key), folder.clone());
        digests.extend(row.images());
        plan.bytes = plan
            .bytes
            .checked_add(row.choice.set.bytes()?)
            .ok_or_else(limit)?;
        plan.new += 1;
    }
    plan.rows.sort_by_key(|row| match row.status {
        Status::New => 0,
        Status::Conflict | Status::Partial | Status::Ambiguous => 1,
        Status::Duplicate => 2,
    });
    Ok(())
}

pub(crate) fn prepare(
    source: Location,
    target: Location,
    event: String,
    progress: &mut Progress,
) -> Result<Plan, TransferError> {
    if !valid_event(&event) {
        return Err(text!("Введите одно допустимое имя события без пути.")
            .to_owned()
            .into());
    }
    let card = Folder::open(&source)?;
    let library = Folder::open(&target)?;
    let from = card.path().path();
    let to = library.path().path();
    if from.starts_with(to) || to.starts_with(from) {
        return Err(overlap());
    }
    library.writable()?;
    let source = Tree::read(&card, true, progress)?;
    if source.contains_directory(Identity::directory(&library.directory)?) {
        return Err(overlap());
    }
    let (rows, sizes) = inventory(&card, &source, &event, progress)?;
    let target = Tree::read(&library, false, progress)?;
    if target.contains_directory(Identity::directory(&card.directory)?) {
        return Err(overlap());
    }
    let existing = known(&library, &target, &sizes, progress)?;
    let mut plan = Plan {
        card,
        library,
        source,
        target,
        rows,
        sizes,
        existing,
        bytes: 0,
        new: 0,
        duplicates: 0,
    };
    assign(&mut plan, progress)?;
    plan.verify(progress)?;
    Ok(plan)
}
