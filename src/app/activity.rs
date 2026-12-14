//! An opt-in local journal. Writers receive typed receipts, never operation
//! descriptions, command lines, clipboard contents or remote addresses.
mod panel;
#[cfg(test)]
mod tests;

use super::state::SavedPath;
use crate::vfs::Location;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

const KEY: &str = "pawcommander.activity.v1";
const LIMIT: usize = 200;
const MAX_PROJECTS: usize = 16;
const MAX_PATH: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(crate) enum Kind {
    Opened,
    Created,
    Copied,
    Replaced,
    ArchiveUpdated,
    FinderTagsChanged,
    Restored,
    VersionRestored,
    Renamed,
    Moved,
}

#[derive(Clone)]
struct Entry {
    opened_file: bool,
    time: i64,
    kind: Kind,
    path: PathBuf,
    from: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct StoredEntry {
    #[serde(default)]
    opened_file: bool,
    time: i64,
    kind: Kind,
    path: SavedPath,
    from: Option<SavedPath>,
}

#[derive(Serialize, Deserialize)]
struct Profile {
    enabled: bool,
    projects: Vec<SavedPath>,
    entries: Vec<StoredEntry>,
}

fn valid(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    path.is_absolute()
        && bytes.len() <= MAX_PATH
        && !bytes.contains(&0)
        && !path.components().any(|c| matches!(c, Component::ParentDir))
}

impl Entry {
    fn restore(item: StoredEntry) -> Option<Self> {
        let path = item.path.into_path()?;
        let from = match item.from {
            Some(path) => Some(path.into_path().filter(|path| valid(path))?),
            None => None,
        };
        (valid(&path) && chrono::DateTime::from_timestamp(item.time, 0).is_some()).then_some(Self {
            opened_file: item.opened_file,
            time: item.time,
            kind: item.kind,
            path,
            from,
        })
    }

    fn stored(&self) -> StoredEntry {
        StoredEntry {
            opened_file: self.opened_file,
            time: self.time,
            kind: self.kind,
            path: self.path.as_path().into(),
            from: self.from.as_deref().map(SavedPath::from),
        }
    }
}

type Entries = Mutex<VecDeque<Entry>>;

/// A job started while recording is off has an empty writer. Clearing or
/// stopping retires every outstanding writer, even after recording resumes.
#[derive(Clone, Default)]
pub(crate) struct Writer(Weak<Entries>);

impl Writer {
    pub(in crate::app) fn opened(&self, path: &Path) {
        self.append(Kind::Opened, path, None, true);
    }

    pub(crate) fn record(&self, kind: Kind, target: &Location) {
        if let Location::Local(path) = target {
            self.append(kind, path, None, false);
        }
    }

    pub(crate) fn change(&self, kind: Kind, source: &Location, target: &Location) {
        if let (Location::Local(source), Location::Local(target)) = (source, target)
            && source != target
        {
            self.append(kind, target, Some(source), false);
        }
    }

    fn append(&self, kind: Kind, path: &Path, from: Option<&Path>, opened_file: bool) {
        let Some(entries) = self.0.upgrade() else {
            return;
        };
        if !valid(path) || from.is_some_and(|source| !valid(source)) {
            return;
        }
        let entry = Entry {
            opened_file,
            time: chrono::Utc::now().timestamp(),
            kind,
            path: path.into(),
            from: from.map(PathBuf::from),
        };
        let mut entries = entries.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() == LIMIT {
            entries.pop_back();
        }
        entries.push_front(entry);
    }
}

#[derive(Default)]
pub(super) struct Feed {
    pub(super) open: bool,
    enabled: bool,
    entries: Arc<Entries>,
    projects: Vec<PathBuf>,
    grouped: bool,
    query: String,
    confirm_clear: bool,
}

impl Feed {
    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let Some(saved) = storage.and_then(|s| eframe::get_value::<Profile>(s, KEY)) else {
            return Self::default();
        };
        let mut projects = Vec::new();
        for path in saved
            .projects
            .into_iter()
            .take(MAX_PROJECTS)
            .filter_map(SavedPath::into_path)
        {
            if valid(&path) && !projects.contains(&path) {
                projects.push(path);
            }
        }
        let entries = saved
            .entries
            .into_iter()
            .take(LIMIT)
            .filter_map(Entry::restore)
            .collect();
        Self {
            enabled: saved.enabled,
            projects,
            entries: Arc::new(Mutex::new(entries)),
            ..Default::default()
        }
    }

    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        let entries = self.snapshot();
        if !self.enabled && entries.is_empty() && self.projects.is_empty() {
            storage.remove_string(KEY);
            return;
        }
        eframe::set_value(
            storage,
            KEY,
            &Profile {
                enabled: self.enabled,
                projects: self.projects.iter().map(|p| p.as_path().into()).collect(),
                entries: entries.iter().map(Entry::stored).collect(),
            },
        );
    }

    pub(super) fn writer(&self) -> Writer {
        if self.enabled {
            Writer(Arc::downgrade(&self.entries))
        } else {
            Writer::default()
        }
    }

    pub(super) fn recent_files(&self, limit: usize) -> Option<Vec<PathBuf>> {
        if !self.enabled {
            return None;
        }
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut files = Vec::new();
        for entry in entries.iter() {
            if files.len() == limit {
                break;
            }
            if entry.opened_file
                && entry.kind == Kind::Opened
                && entry.path.file_name().is_some()
                && !files.contains(&entry.path)
            {
                files.push(entry.path.clone());
            }
        }
        Some(files)
    }
    fn snapshot(&self) -> VecDeque<Entry> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn toggle(&mut self) {
        if self.enabled {
            self.entries = Arc::new(Mutex::new(self.snapshot()));
        }
        self.enabled = !self.enabled;
    }

    fn clear(&mut self) {
        self.entries = Arc::default();
        self.projects.clear();
        self.query.clear();
        self.confirm_clear = false;
    }

    fn project<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.projects
            .iter()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
            .map(PathBuf::as_path)
            .or_else(|| path.parent())
            .unwrap_or(path)
    }
}
