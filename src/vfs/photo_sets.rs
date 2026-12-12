//! Local photo sets share one reviewed stem. Never overwrite another image or
//! attach sidecars to unrelated destination files. Worker-only I/O.
pub(super) mod execute;
mod format;
mod membership;
#[cfg(test)]
mod tests;

use super::{
    compatible_names::photo_key,
    guarded_directory::{stale, Directory},
    read_scope::ReadScope,
    transfer::{checked_smb_mount, entry_metadata, mounted_smb, TransferSourceEntry},
    Location,
};
use crate::{
    file_error::SmbTransferRole,
    i18n::text,
    operations::{Progress, TransferError},
};
pub(crate) use format::Part;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsStr,
    fs,
    sync::Arc,
};

const MAX_ENTRIES: usize = 100_000;
pub(crate) const MAX_SETS: usize = 4096;

pub(crate) struct Folder {
    requested: Location,
    pub(super) scope: ReadScope,
    pub(super) directory: Directory,
}
impl Folder {
    pub(crate) fn open(path: &Location) -> Result<Self, TransferError> {
        if path.local().is_none()
            || !path.path().is_absolute()
            || checked_smb_mount(path, SmbTransferRole::Source)?.is_some()
            || mounted_smb(path)
            || !entry_metadata(path)?.is_some_and(|meta| meta.is_directory())
        {
            return Err(text!("Выберите обычную локальную папку без ссылок.")
                .to_owned()
                .into());
        }
        let scope = ReadScope::open(path)?;
        let directory = Directory::from_scope(&scope)?;
        if directory.descriptor.is_none() || mounted_smb(&directory.location) {
            return Err(stale(path));
        }
        let folder = Self {
            requested: path.clone(),
            scope,
            directory,
        };
        if folder.flags()? & libc::MNT_LOCAL as u32 == 0 {
            return Err(text!("Выберите обычную локальную папку без ссылок.")
                .to_owned()
                .into());
        }
        Ok(folder)
    }
    fn flags(&self) -> Result<u32, TransferError> {
        use std::os::fd::AsRawFd;
        let fd = self
            .directory
            .descriptor
            .as_ref()
            .ok_or_else(|| stale(self.path()))?;
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: fd is borrowed from a live directory and stat holds one statfs.
        if unsafe { libc::fstatfs(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: fstatfs initialized stat on success.
        Ok(unsafe { stat.assume_init() }.f_flags)
    }
    pub(super) fn writable(&self) -> Result<(), TransferError> {
        self.verify()?;
        if self.flags()? & libc::MNT_RDONLY as u32 != 0 {
            return Err(text!("Диск назначения доступен только для чтения.")
                .to_owned()
                .into());
        }
        Ok(())
    }
    pub(crate) fn path(&self) -> &Location {
        &self.directory.location
    }
    pub(crate) fn verify(&self) -> Result<(), TransferError> {
        self.scope.verify_selected_root(&self.requested)?;
        self.directory.verify()
    }
}

#[derive(Clone)]
pub(crate) struct Member {
    pub(crate) name: String,
    pub(crate) suffix: String,
    pub(crate) part: Part,
    pub(crate) bytes: u64,
    pub(crate) digest: Option<[u8; 32]>,
    stamp: Option<TransferSourceEntry>,
}

#[derive(Clone)]
pub(crate) struct Set {
    pub(crate) stem: String,
    pub(crate) members: Vec<Member>,
    pub(crate) available: bool,
}

impl Set {
    pub(crate) fn bytes(&self) -> Result<u64, TransferError> {
        self.members.iter().try_fold(0u64, |sum, file| {
            sum.checked_add(file.bytes).ok_or_else(too_many)
        })
    }
    pub(crate) fn verify(&self, source: &Folder, seen: &Index) -> Result<(), TransferError> {
        let error = || stale(&source.path().join(&self.stem));
        let current = seen.sets.get(&self.stem).ok_or_else(error)?;
        if !self.available || !current.available || current.members.len() != self.members.len() {
            return Err(error());
        }
        for (old, new) in self.members.iter().zip(&current.members) {
            if old.name != new.name || old.suffix != new.suffix || old.part != new.part {
                return Err(error());
            }
            let expected = old.stamp.as_ref().ok_or_else(error)?;
            expected.verify_metadata(
                &source.path().join(&old.name),
                &new.stamp.as_ref().ok_or_else(error)?.metadata,
            )?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Index {
    pub(crate) sets: BTreeMap<String, Arc<Set>>,
    keys: HashMap<String, usize>,
    names: HashSet<String>,
}

pub(super) fn too_many() -> TransferError {
    text!("В папке слишком много файлов или комплектов для одной операции.")
        .to_owned()
        .into()
}
pub(crate) fn key(name: &str) -> String {
    photo_key(OsStr::new(name))
}

pub(crate) fn inspect(folder: &Folder, progress: &mut Progress) -> Result<Index, TransferError> {
    folder.verify()?;
    progress.item(folder.path().path());
    let mut names = HashSet::new();
    let mut groups = BTreeMap::<String, Vec<Member>>::new();
    for (index, entry) in fs::read_dir(folder.path().path())?.enumerate() {
        progress.checkpoint()?;
        if index >= MAX_ENTRIES {
            return Err(too_many());
        }
        let entry = entry?;
        let native = entry.file_name();
        names.insert(photo_key(&native));
        let Some(name) = native.to_str() else {
            continue;
        };
        let Some((stem, suffix, part)) = format::split(name) else {
            continue;
        };
        let location = folder.path().join(name);
        let stamp = entry_metadata(&location)?
            .filter(|m| m.is_file())
            .map(|metadata| TransferSourceEntry {
                metadata,
                children: None,
            });
        let bytes = stamp.as_ref().map_or(0, TransferSourceEntry::size);
        let group = groups.entry(stem.to_owned()).or_default();
        group.push(Member {
            name: name.to_owned(),
            suffix: suffix.into(),
            part,
            bytes,
            stamp,
            digest: None,
        });
    }
    let mut keys = HashMap::<String, usize>::new();
    for stem in groups.keys() {
        *keys.entry(key(stem)).or_default() += 1;
    }
    let sets = groups
        .into_iter()
        .map(|(stem, mut members)| {
            members.sort_by(|a, b| (a.part, &a.name).cmp(&(b.part, &b.name)));
            let available = keys[&key(&stem)] == 1
                && members.iter().all(|member| member.stamp.is_some())
                && format::coherent(
                    members
                        .iter()
                        .map(|member| (member.suffix.as_str(), member.part)),
                );
            (
                stem.clone(),
                Arc::new(Set {
                    stem,
                    members,
                    available,
                }),
            )
        })
        .collect();
    folder.verify()?;
    Ok(Index { sets, keys, names })
}

pub(crate) fn scan(
    folder: Location,
    progress: &mut Progress,
) -> Result<Vec<Arc<Set>>, TransferError> {
    let source = Folder::open(&folder)?;
    Ok(inspect(&source, progress)?.sets.into_values().collect())
}

pub(crate) struct Choice {
    pub(crate) set: Arc<Set>,
    pub(crate) stem: String,
}
impl Choice {
    pub(crate) fn name(&self, file: &Member) -> String {
        format!("{}{}", self.stem, file.suffix)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Conflict {
    BadName,
    Existing,
    Duplicate,
}
impl Conflict {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::BadName => text!("Недопустимое или неизменённое имя"),
            Self::Existing => text!("Такое имя или комплект уже есть"),
            Self::Duplicate => text!("Повтор имени в плане"),
        }
    }
}

pub(crate) fn valid_stem(name: &str) -> bool {
    crate::fs_ops::validate_name(name).is_ok()
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && name.trim() == name
        && !name.contains(':')
        && !name.chars().any(char::is_control)
        && name.len() <= 255
}

impl Index {
    pub(crate) fn conflicts(&self, choice: &Choice, rename: bool) -> Option<Conflict> {
        if !valid_stem(&choice.stem) || rename && key(&choice.stem) == key(&choice.set.stem) {
            return Some(Conflict::BadName);
        }
        if self.keys.contains_key(&key(&choice.stem)) {
            return Some(Conflict::Existing);
        }
        for file in &choice.set.members {
            let name = choice.name(file);
            if name.len() > 255
                || format::split(&name).is_none_or(|(stem, _, _)| stem != choice.stem)
            {
                return Some(Conflict::BadName);
            }
            if self.names.contains(&key(&name)) || self.names.contains(&key(&format!("._{name}"))) {
                return Some(Conflict::Existing);
            }
        }
        None
    }
}

pub(crate) struct Line {
    pub(crate) before: String,
    pub(crate) after: String,
    pub(crate) conflict: Option<Conflict>,
}
pub(crate) struct Plan {
    source: Folder,
    target: Folder,
    choices: Vec<Choice>,
    pub(crate) rename: bool,
    pub(crate) lines: Vec<Line>,
    pub(crate) blocked: usize,
}
impl Plan {
    pub(crate) fn target(&self) -> &Location {
        self.target.path()
    }
    pub(crate) fn ready(&self) -> bool {
        self.blocked == 0 && !self.choices.is_empty() && !self.lines.is_empty()
    }
    fn check(&self, progress: &mut Progress) -> Result<(), TransferError> {
        if !self.ready() {
            return Err(stale(self.target()));
        }
        self.target.writable()?;
        let current = inspect(&self.source, progress)?;
        let output = inspect(&self.target, progress)?;
        for choice in &self.choices {
            progress.checkpoint()?;
            choice.set.verify(&self.source, &current)?;
            if output.conflicts(choice, self.rename).is_some() {
                return Err(stale(self.target()));
            }
        }
        Ok(())
    }
}

/// A missing destination means rename in the source folder.
pub(crate) fn prepare(
    folder: Location,
    destination: Option<Location>,
    choices: Vec<Choice>,
    progress: &mut Progress,
) -> Result<Plan, TransferError> {
    if choices.is_empty() || choices.len() > MAX_SETS {
        return Err(too_many());
    }
    let rename = destination.is_none();
    let source = Folder::open(&folder)?;
    let target = Folder::open(destination.as_ref().unwrap_or(&folder))?;
    target.writable()?;
    if !rename && source.path() == target.path() {
        return Err(
            text!("Для копирования выберите другую папку во второй панели.")
                .to_owned()
                .into(),
        );
    }
    let current = inspect(&source, progress)?;
    let output = inspect(&target, progress)?;
    let mut stems = HashMap::<String, usize>::new();
    let mut originals = HashSet::new();
    let mut bytes = 0u64;
    for choice in &choices {
        progress.checkpoint()?;
        choice.set.verify(&source, &current)?;
        if !originals.insert(&choice.set.stem) {
            return Err(stale(source.path()));
        }
        *stems.entry(key(&choice.stem)).or_default() += 1;
        bytes = bytes
            .checked_add(choice.set.bytes()?)
            .ok_or_else(too_many)?;
    }
    let mut lines = Vec::new();
    let mut blocked = 0;
    for choice in &choices {
        progress.checkpoint()?;
        let conflict = if stems[&key(&choice.stem)] != 1 {
            Some(Conflict::Duplicate)
        } else {
            output.conflicts(choice, rename)
        };
        if conflict.is_some() {
            blocked += 1;
        }
        for member in &choice.set.members {
            lines.push(Line {
                before: member.name.clone(),
                after: choice.name(member),
                conflict,
            });
        }
    }
    if blocked == 0 && !rename {
        crate::fs_ops::check_local_copy_space(bytes, target.path().path())?;
    }

    if rename && blocked == 0 && lines.len() >= 2 {
        let sources = lines
            .iter()
            .map(|line| source.path().join(&line.before))
            .collect::<Vec<_>>();
        let names = lines
            .iter()
            .map(|line| line.after.clone())
            .collect::<Vec<_>>();
        let table = super::BatchRenamePreview::build_table(
            &sources,
            &names,
            &progress.cancellation().pausable_scan(),
        )?;
        let mut invalid = HashSet::new();
        for (row, line) in table.rows.iter().zip(&lines) {
            if row.problem.is_some()
                && let Some((stem, _, _)) = format::split(&line.before)
            {
                invalid.insert(stem.to_owned());
            }
        }
        if !invalid.is_empty() {
            blocked = invalid.len();
            for line in &mut lines {
                if format::split(&line.before).is_some_and(|(stem, _, _)| invalid.contains(stem)) {
                    line.conflict = Some(Conflict::BadName);
                }
            }
        }
    }

    lines.sort_by_key(|row| row.conflict.is_none());
    Ok(Plan {
        source,
        target,
        choices,
        rename,
        lines,
        blocked,
    })
}
