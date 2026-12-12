//! Recorded instructions are an allowlist of parameter-free operations.
//! No input events, credentials, locations or shell commands are serialized.
mod execute;
#[cfg(test)]
mod tests;

use super::{scan::absent, valid_path, valid_text, Root, Stamp};
use crate::{
    i18n::text,
    name_match::normalize,
    operations::{Cancellation, TransferError},
    vfs::Location,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
};

pub(crate) const MAX_SAVED: usize = 32;
pub(crate) const MAX_STEPS: usize = 12;
const MAX_INPUTS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Step {
    Digest,
    Number,
    Underscores,
    Date,
    Copy,
    Move,
}

impl Step {
    pub(crate) const ALL: [Self; 6] = [
        Self::Digest,
        Self::Copy,
        Self::Number,
        Self::Underscores,
        Self::Date,
        Self::Move,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Digest => text!("Вычислить SHA-256"),
            Self::Number => text!("Добавить номер в начало"),
            Self::Underscores => text!("Заменить пробелы на _"),
            Self::Date => text!("Добавить дату изменения"),
            Self::Copy => text!("Копировать в соседнюю панель"),
            Self::Move => text!("Переместить в соседнюю панель"),
        }
    }

    fn switches_pane(self) -> bool {
        matches!(self, Self::Copy | Self::Move)
    }

    fn target(self, current: &Item, index: usize, stamp: &Stamp) -> Result<Item, TransferError> {
        let mut next = current.clone();
        let name = &current.name;
        match self {
            Self::Digest => {}
            Self::Number => next.name = format!("{:03}-{name}", index + 1),
            Self::Underscores => next.name = name.replace(' ', "_"),
            Self::Date => {
                let date = chrono::DateTime::from_timestamp(stamp.modified.0, 0)
                    .ok_or_else(unsafe_name)?;
                next.name = format!(
                    "{}-{name}",
                    date.with_timezone(&chrono::Local).format("%Y-%m-%d")
                );
            }
            Self::Copy | Self::Move => next.side = 1 - current.side,
        }
        check_name(&next.name)?;
        Ok(next)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub(crate) title: String,
    pub(crate) steps: Vec<Step>,
}

impl Recipe {
    pub(crate) fn valid(&self) -> bool {
        valid_text(&self.title)
            && self.title.chars().count() <= 64
            && !self.title.contains(['/', ':', '\\'])
            && (1..=MAX_STEPS).contains(&self.steps.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    side: usize,
    name: String,
}

impl Item {
    fn path(&self, roots: &[Folder]) -> PathBuf {
        roots[self.side].path.join(&self.name)
    }
    fn key(&self) -> (usize, String) {
        (self.side, normalize(&self.name).into_owned())
    }
}

struct Folder {
    path: PathBuf,
    identity: Root,
}

impl Folder {
    fn open(location: &Location) -> Result<(Self, File), TransferError> {
        let path = location
            .local()
            .filter(|p| valid_path(p))
            .ok_or_else(local_only)?;
        let (identity, dir) = Root::open(path, None)?;
        Ok((
            Self {
                path: path.to_owned(),
                identity,
            },
            dir,
        ))
    }

    fn reopen(&self) -> Result<File, TransferError> {
        Root::open(&self.path, Some(self.identity)).map(|(_, dir)| dir)
    }
}

fn local_only() -> TransferError {
    text!("Макросу нужны обычные локальные файлы одной папки и доступные для записи локальные панели без ссылок.").into()
}
fn unsafe_name() -> TransferError {
    text!("Имя файла недопустимо или слишком длинное для шага макроса.").into()
}
fn stale() -> TransferError {
    text!("Набор файлов или папки изменились. Постройте план макроса заново.").into()
}
fn collision(path: &Path) -> TransferError {
    format!(
        "{} · {}",
        text!("Макрос не заменяет файлы. Имя занято или повторяется"),
        crate::i18n::display::macos_path(path)
    )
    .into()
}

fn check_name(name: &str) -> Result<(), TransferError> {
    if !valid_text(name) || name.len() > 255 || name.starts_with('.') || name.contains(['/', ':']) {
        return Err(unsafe_name());
    }
    Ok(())
}

pub(crate) struct Action {
    pub(crate) step: Step,
    pub(crate) number: usize,
    index: usize,
    source: Item,
    target: Item,
}

impl Action {
    pub(crate) fn unchanged(&self) -> bool {
        self.source == self.target && self.step != Step::Digest
    }
    fn moving(&self) -> bool {
        self.source != self.target && self.step != Step::Copy
    }
}

struct Input {
    original: Location,
    stamp: Stamp,
}

pub(crate) struct Plan {
    folders: Vec<Folder>,
    files: Vec<Input>,
    pub(crate) actions: Vec<Action>,
}

impl Plan {
    pub(crate) fn paths(&self, action: &Action) -> (PathBuf, PathBuf) {
        (
            action.source.path(&self.folders),
            action.target.path(&self.folders),
        )
    }

    pub(crate) fn input_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn build(
        selected: Vec<Location>,
        panes: [Option<Location>; 2],
        steps: &[Step],
        cancel: &Cancellation,
    ) -> Result<Self, TransferError> {
        if !(1..=MAX_INPUTS).contains(&selected.len()) || !(1..=MAX_STEPS).contains(&steps.len()) {
            return Err(
                text!("Выберите от 1 до 128 файлов и запишите от 1 до 12 действий.").into(),
            );
        }
        cancel.check()?;
        let (folder, dir) = Folder::open(panes[0].as_ref().ok_or_else(local_only)?)?;
        let mut folders = vec![folder];
        let mut handles = vec![dir];
        if steps.iter().any(|op| op.switches_pane()) {
            let (other, dir) = Folder::open(panes[1].as_ref().ok_or_else(local_only)?)?;
            if other.identity == folders[0].identity {
                return Err(text!("Откройте разные папки для переноса или копирования.").into());
            }
            folders.push(other);
            handles.push(dir);
        }
        let mut selected = selected;
        selected.sort_unstable();
        let mut occupied = BTreeSet::new();
        let mut files = Vec::new();
        let mut items = Vec::new();
        for original in selected {
            cancel.check()?;
            let path = original.local().ok_or_else(local_only)?;
            if path.parent() != Some(folders[0].path.as_path()) {
                return Err(local_only());
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(unsafe_name)?;
            check_name(name)?;
            let stamp =
                Stamp::read(&handles[0], name, &folders[0].identity).map_err(|_| local_only())?;
            let item = Item {
                side: 0,
                name: name.into(),
            };
            if !occupied.insert(item.key()) {
                return Err(collision(path));
            }
            files.push(Input { original, stamp });
            items.push(item);
        }
        let mut actions = Vec::new();
        for (number, &step) in steps.iter().enumerate() {
            for (index, current) in items.iter_mut().enumerate() {
                cancel.check()?;
                let target = step.target(current, index, &files[index].stamp)?;
                if target != *current {
                    let path = target.path(&folders);
                    if path.as_os_str().len() >= 1024 {
                        return Err(unsafe_name());
                    }
                    if !occupied.insert(target.key())
                        || !absent(&handles[target.side], &target.name)
                    {
                        return Err(collision(&path));
                    }
                    if step == Step::Move
                        && folders[current.side].identity.mount
                            != folders[target.side].identity.mount
                    {
                        return Err(text!("Перемещение в макросе требует одного тома. Между томами используйте копирование.").into());
                    }
                }
                actions.push(Action {
                    number: number + 1,
                    index,
                    step,
                    source: current.clone(),
                    target: target.clone(),
                });
                *current = target;
            }
        }
        let plan = Self {
            folders,
            files,
            actions,
        };
        plan.recheck(cancel)?;
        Ok(plan)
    }

    fn recheck(&self, cancel: &Cancellation) -> Result<Vec<File>, TransferError> {
        cancel.check()?;
        let dirs = self
            .folders
            .iter()
            .map(Folder::reopen)
            .collect::<Result<Vec<_>, _>>()?;
        for file in &self.files {
            cancel.check()?;
            let name = file
                .original
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(unsafe_name)?;
            if Stamp::read(&dirs[0], name, &self.folders[0].identity).ok() != Some(file.stamp) {
                return Err(stale());
            }
        }
        for action in &self.actions {
            cancel.check()?;
            if action.source != action.target
                && !absent(&dirs[action.target.side], &action.target.name)
            {
                return Err(collision(&action.target.path(&self.folders)));
            }
        }
        Ok(dirs)
    }
}
