//! Two read-only Git trees. Names from the repository never become operating
//! system paths. Every descent and blob lookup uses the pinned object IDs.
#[cfg(test)]
mod tests;

use crate::git_history::{self, Preview};
use git2::{Oid, Reference, Repository, RepositoryState, TreeEntry};
use std::path::{Path, PathBuf};

const MAX_CHOICES: usize = 256;
const PAGE: usize = 128;
const MAX_SCAN: usize = 4096;
const MAX_NAME: usize = 4096;
const MAX_DEPTH: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    NoRepository,
    Revision(usize),
    Read,
    Depth,
    Cancelled,
}

fn check(stop: &dyn Fn() -> bool) -> Result<(), Error> {
    if stop() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

impl From<git2::Error> for Error {
    fn from(_: git2::Error) -> Self {
        Self::Read
    }
}

fn display_name(name: &[u8]) -> Result<String, Error> {
    if name.is_empty() || name.len() > MAX_NAME || name.contains(&0) {
        return Err(Error::Read);
    }
    // Keep distinct raw names distinguishable even if one is not UTF-8.
    let Ok(value) = std::str::from_utf8(name) else {
        return Ok(name
            .iter()
            .flat_map(|&byte| std::ascii::escape_default(byte))
            .map(char::from)
            .collect());
    };
    Ok(value.escape_debug().to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Folder,
    File,
    Link,
    Submodule,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Item {
    pub(crate) kind: Kind,
    pub(crate) id: Oid,
    pub(crate) mode: i32,
}

impl Item {
    fn new(entry: &TreeEntry<'_>) -> Result<Self, Error> {
        let mode = entry.filemode();
        let kind = match mode {
            0o040000 => Kind::Folder,
            0o100644 | 0o100755 => Kind::File,
            0o120000 => Kind::Link,
            0o160000 => Kind::Submodule,
            _ => return Err(Error::Read),
        };
        Ok(Self {
            kind,
            id: entry.id(),
            mode,
        })
    }

    fn blob(self) -> Option<Oid> {
        matches!(self.kind, Kind::File | Kind::Link).then_some(self.id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Added,
    Removed,
    Type,
    Changed,
    Mode,
    Same,
}

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) sides: [Option<Item>; 2],
}

impl Row {
    pub(crate) fn status(&self) -> Status {
        match self.sides {
            [None, _] => Status::Added,
            [_, None] => Status::Removed,
            [Some(a), Some(b)] if a.kind != b.kind => Status::Type,
            [Some(a), Some(b)] if a.id != b.id => Status::Changed,
            [Some(a), Some(b)] if a.mode != b.mode => Status::Mode,
            _ => Status::Same,
        }
    }

    pub(crate) fn folder(&self, side: usize) -> Option<Directory> {
        if self.sides.get(side)?.as_ref()?.kind != Kind::Folder {
            return None;
        }
        Some(Directory {
            name: self.name.clone(),
            ids: self
                .sides
                .map(|item| item.filter(|i| i.kind == Kind::Folder).map(|i| i.id)),
        })
    }
}

#[derive(Clone)]
pub(crate) struct Directory {
    pub(crate) name: String,
    ids: [Option<Oid>; 2],
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Cursor {
    side: usize,
    index: usize,
}

pub(crate) struct Page {
    pub(crate) rows: Vec<Row>,
    pub(crate) next: Option<Cursor>,
}

#[derive(Clone)]
pub(crate) struct Level {
    pub(crate) folder: Directory,
    pub(crate) pages: Vec<Cursor>,
}

impl Level {
    pub(crate) fn new(folder: Directory) -> Self {
        Self {
            folder,
            pages: vec![Cursor::default()],
        }
    }
}

#[derive(Clone)]
pub(crate) struct Session {
    root: PathBuf,
    admin: PathBuf,
    pub(crate) choices: Vec<String>,
    pub(crate) truncated: bool,
    pub(crate) busy: bool,
    pub(crate) labels: [String; 2],
    pub(crate) commits: [Oid; 2],
    pub(crate) levels: Vec<Level>,
    pub(crate) changed: bool,
}

fn reference(name: &str) -> bool {
    name.len() <= 1024 && !name.as_bytes().contains(&0) && Reference::is_valid_name(name)
}

fn resolve(repo: &Repository, name: &str) -> Option<Oid> {
    if name == "HEAD" {
        return Some(repo.head().ok()?.peel_to_commit().ok()?.id());
    }
    if name.is_empty() || name.len() > 1024 || name.as_bytes().contains(&0) {
        return None;
    }
    for prefix in ["refs/heads/", "refs/remotes/", "refs/tags/"] {
        let full = if name.starts_with("refs/") {
            if !name.starts_with(prefix) {
                continue;
            }
            name.to_owned()
        } else {
            format!("{prefix}{name}")
        };
        if reference(&full)
            && let Ok(found) = repo.find_reference(&full)
        {
            return Some(found.peel_to_commit().ok()?.id());
        }
    }
    // No revspec language: an abbreviated hash must identify a single commit.
    if !(7..=40).contains(&name.len()) || !name.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let prefix = Oid::from_str(name).ok()?;
    let id = repo.odb().ok()?.exists_prefix(prefix, name.len()).ok()?;
    Some(repo.find_commit(id).ok()?.id())
}

impl Session {
    pub(crate) fn start(
        folder: &Path,
        labels: Option<[String; 2]>,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, Error> {
        check(stop)?;
        let repo = Repository::discover(folder).map_err(|_| Error::NoRepository)?;
        let root = repo
            .workdir()
            .ok_or(Error::NoRepository)?
            .canonicalize()
            .map_err(|_| Error::Read)?;
        if !folder
            .canonicalize()
            .is_ok_and(|folder| folder.starts_with(&root))
        {
            return Err(Error::NoRepository);
        }
        let admin = repo.path().canonicalize().map_err(|_| Error::Read)?;
        let mut choices = vec!["HEAD".into()];
        let mut alternate = None;
        let head = repo.head().ok().and_then(|r| r.peel_to_commit().ok());
        let mut truncated = false;
        for reference in repo.references()? {
            check(stop)?;
            let found = reference?;
            if !found.is_branch() && !found.is_remote() && !found.is_tag() {
                continue;
            }
            let Ok(name) = found.name() else {
                truncated = true;
                continue;
            };
            if name.len() > 1024 || name.chars().any(char::is_control) {
                truncated = true;
                continue;
            }
            if choices.len() >= MAX_CHOICES {
                truncated = true;
                break;
            }
            if found.is_branch()
                && alternate.is_none()
                && found.target() != head.as_ref().map(|h| h.id())
            {
                alternate = Some(name.to_owned());
            }
            choices.push(name.to_owned());
        }
        choices[1..].sort();
        let labels = labels.unwrap_or_else(|| {
            let other = alternate
                .or_else(|| head.as_ref()?.parent_id(0).ok().map(|id| id.to_string()))
                .unwrap_or_else(|| "HEAD".into());
            ["HEAD".into(), other]
        });
        let commits = [
            resolve(&repo, &labels[0]).ok_or(Error::Revision(0))?,
            resolve(&repo, &labels[1]).ok_or(Error::Revision(1))?,
        ];
        let ids = [
            Some(repo.find_commit(commits[0])?.tree_id()),
            Some(repo.find_commit(commits[1])?.tree_id()),
        ];
        Ok(Self {
            root,
            admin,
            choices,
            truncated,
            busy: repo.state() != RepositoryState::Clean,
            labels,
            commits,
            levels: vec![Level::new(Directory {
                name: "/".into(),
                ids,
            })],
            changed: false,
        })
    }

    fn reopen(&self) -> Result<Repository, Error> {
        let repo = Repository::open(&self.root)?;
        if repo.path().canonicalize().ok().as_ref() != Some(&self.admin) {
            return Err(Error::Read);
        }
        Ok(repo)
    }

    pub(crate) fn enter(&mut self, folder: Directory) -> Result<(), Error> {
        if self.levels.len() >= MAX_DEPTH {
            return Err(Error::Depth);
        }
        self.levels.push(Level::new(folder));
        Ok(())
    }

    pub(crate) fn swap(&mut self) {
        self.commits.swap(0, 1);
        self.labels.swap(0, 1);
        for level in &mut self.levels {
            level.folder.ids.swap(0, 1);
            level.pages.truncate(1);
        }
    }

    pub(crate) fn filter(&mut self) {
        self.changed = !self.changed;
        for level in &mut self.levels {
            level.pages.truncate(1);
        }
    }

    /// Left names first, then right-only entries. Exact raw lookup handles a
    /// directory and a file with the same name despite their different Git sort order.
    pub(crate) fn read(&self, stop: &dyn Fn() -> bool) -> Result<Page, Error> {
        check(stop)?;
        let level = self.levels.last().ok_or(Error::Read)?;
        let [left, right] = level.folder.ids;
        let mut cursor = *level.pages.last().ok_or(Error::Read)?;
        let mut rows = Vec::new();
        if self.changed && left == right {
            return Ok(Page { rows, next: None });
        }
        let repo = self.reopen()?;
        let trees = [
            left.map(|id| repo.find_tree(id)).transpose()?,
            right.map(|id| repo.find_tree(id)).transpose()?,
        ];
        let mut scanned = 0;
        while cursor.side < 2 {
            check(stop)?;
            let Some(tree) = trees[cursor.side]
                .as_ref()
                .filter(|tree| cursor.index < tree.len())
            else {
                cursor.side += 1;
                cursor.index = 0;
                continue;
            };
            if scanned == MAX_SCAN {
                return Ok(Page {
                    rows,
                    next: Some(cursor),
                });
            }
            let start = cursor;
            let entry = tree.get(cursor.index).ok_or(Error::Read)?;
            cursor.index += 1;
            scanned += 1;
            let name = entry.name_bytes();
            if name.len() > MAX_NAME || name.contains(&0) {
                return Err(Error::Read);
            }
            let other = trees[1 - cursor.side]
                .as_ref()
                .and_then(|tree| tree.get_name_bytes(name));
            if cursor.side == 1 && other.is_some() {
                continue;
            }
            let mut sides = [None, None];
            sides[cursor.side] = Some(Item::new(&entry)?);
            if let Some(item) = other {
                sides[1 - cursor.side] = Some(Item::new(&item)?);
            }
            let row = Row {
                name: display_name(name)?,
                sides,
            };
            if self.changed && row.status() == Status::Same {
                continue;
            }
            if rows.len() == PAGE {
                return Ok(Page {
                    rows,
                    next: Some(start),
                });
            }
            rows.push(row);
        }
        Ok(Page { rows, next: None })
    }

    pub(crate) fn compare(
        &self,
        row: &Row,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<Preview>, Error> {
        check(stop)?;
        let ids = row.sides.map(|item| item.and_then(Item::blob));
        if ids == [None, None] {
            return Ok(None);
        }
        let repo = self.reopen()?;
        git_history::compare_blobs(&repo, ids, stop)
            .map(Some)
            .map_err(|error| match error {
                git_history::Error::Cancelled => Error::Cancelled,
                _ => Error::Read,
            })
    }
}
