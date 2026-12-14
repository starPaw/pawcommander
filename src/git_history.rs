//! Read committed blobs directly. No checkout, index, clean/smudge filters,
//! hooks, shell calls or execution of data read from a repository.
mod changes;
#[cfg(test)]
mod tests;

pub(crate) use changes::{compare_blobs, preview, Body, Preview};
use git2::{Delta, DiffFindOptions, DiffOptions, ErrorCode, ObjectType, Oid, Repository, Tree};
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_COMMITS: usize = 6_000;
const MAX_ROWS: usize = 300;
const MAX_PARENTS: usize = 24;
pub(crate) const MAX_COPY: usize = 32 * 1024 * 1024;
const MAX_DIFF: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    NoRepository,
    NotTracked,
    Read,
    StaleFolder,
    Large,
    Cancelled,
}

impl From<git2::Error> for Error {
    fn from(_: git2::Error) -> Self {
        Self::Read
    }
}

fn check(stop: &dyn Fn() -> bool) -> Result<(), Error> {
    if stop() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Scope {
    pub(crate) folder: PathBuf,
    filename: String,
    workdir: PathBuf,
    parent_id: (u64, u64),
}

impl Scope {
    fn open(path: &Path) -> Result<(Self, Repository, PathBuf), Error> {
        if !path.is_absolute() || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
            return Err(Error::NotTracked);
        }
        let name = path.file_name().ok_or(Error::NotTracked)?;
        let folder = path
            .parent()
            .ok_or(Error::NotTracked)?
            .canonicalize()
            .map_err(|_| Error::Read)?;
        let repo = Repository::discover(&folder).map_err(|_| Error::NoRepository)?;
        let workdir = repo
            .workdir()
            .ok_or(Error::NoRepository)?
            .canonicalize()
            .map_err(|_| Error::Read)?;
        let relative = folder
            .strip_prefix(&workdir)
            .map_err(|_| Error::NotTracked)?
            .join(name);
        if relative
            .iter()
            .any(|name| name.eq_ignore_ascii_case(".git"))
        {
            return Err(Error::NotTracked);
        }
        let info = fs::metadata(&folder).map_err(|_| Error::Read)?;
        Ok((
            Self {
                folder,
                filename: name.to_string_lossy().into_owned(),
                workdir,
                parent_id: (info.dev(), info.ino()),
            },
            repo,
            relative,
        ))
    }

    fn repository(&self) -> Result<Repository, Error> {
        let info = fs::symlink_metadata(&self.folder).map_err(|_| Error::StaleFolder)?;
        if !info.is_dir()
            || (info.dev(), info.ino()) != self.parent_id
            || self.folder.canonicalize().ok().as_ref() != Some(&self.folder)
        {
            return Err(Error::StaleFolder);
        }
        let repo = Repository::open(&self.workdir)?;
        if repo
            .workdir()
            .and_then(|path| path.canonicalize().ok())
            .as_ref()
            != Some(&self.workdir)
        {
            return Err(Error::StaleFolder);
        }
        Ok(repo)
    }
}

#[derive(Clone)]
pub(crate) struct Version {
    pub(crate) path: PathBuf,
    pub(crate) blob: Oid,
    pub(crate) mode: i32,
}

impl Version {
    fn lookup(tree: &Tree<'_>, path: &Path) -> Result<Option<Self>, Error> {
        match tree.get_path(path) {
            Ok(entry) if matches!(entry.filemode(), 0o100644 | 0o100755) => Ok(Some(Self {
                path: path.to_owned(),
                blob: entry.id(),
                mode: entry.filemode(),
            })),
            Ok(_) => Ok(None),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.blob == other.blob && self.mode == other.mode && self.path == other.path
    }
}

#[derive(Clone)]
pub(crate) struct Record {
    pub(crate) id: Oid,
    pub(crate) time: i64,
    pub(crate) author: String,
    pub(crate) subject: String,
    pub(crate) current: Version,
    pub(crate) previous: Option<Version>,
}

pub(crate) struct History {
    pub(crate) scope: Scope,
    pub(crate) rows: Vec<Record>,
    pub(crate) partial: bool,
}

fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(*ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .take(160)
        .collect()
}

fn blob_size(repo: &Repository, oid: Oid) -> Result<usize, Error> {
    let (size, kind) = repo.odb()?.read_header(oid)?;
    if kind != ObjectType::Blob {
        return Err(Error::Read);
    }
    Ok(size)
}

// Consult the full tree diff only at a possible creation boundary. An exact
// rename needs no object contents. Similarity work is bounded separately.
fn renamed(
    repo: &Repository,
    parent: &Tree<'_>,
    tree: &Tree<'_>,
    current: &Version,
    partial: &mut bool,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Version>, Error> {
    let mut options = DiffOptions::new();
    options.skip_binary_check(true).max_size(MAX_DIFF as i64);
    let mut diff = repo.diff_tree_to_tree(Some(parent), Some(tree), Some(&mut options))?;
    check(stop)?;
    // A single deletion can feed several identical additions. Check both
    // sides before libgit2 pairs up the deltas and loses that information.
    let regular = |mode| matches!(mode, git2::FileMode::Blob | git2::FileMode::BlobExecutable);
    let mut exact = None;
    let mut has_deletions = false;
    let mut additions = 0usize;
    for delta in diff.deltas() {
        check(stop)?;
        match delta.status() {
            Delta::Added
                if delta.new_file().id() == current.blob && regular(delta.new_file().mode()) =>
            {
                additions += 1;
            }
            Delta::Deleted if regular(delta.old_file().mode()) => {
                has_deletions = true;
                let old = delta.old_file();
                if old.id() == current.blob {
                    if exact.is_some() {
                        *partial = true;
                        return Ok(None);
                    }
                    exact = Version::lookup(parent, old.path().ok_or(Error::Read)?)?;
                }
            }
            _ => {}
        }
    }
    if !has_deletions {
        return Ok(None);
    }
    if additions != 1 {
        *partial = true;
        return Ok(None);
    }
    if exact.is_some() {
        return Ok(exact);
    }
    if diff.deltas().len() > 64 {
        *partial = true;
        return Ok(None);
    }
    // Retain at most 64 candidate IDs. A similarity match is ambiguous
    // too if multiple removed files had the same contents.
    let mut deleted = Vec::new();
    let mut total = 0usize;
    for delta in diff.deltas() {
        check(stop)?;
        let file = match delta.status() {
            Delta::Deleted => {
                let old = delta.old_file();
                if regular(old.mode()) {
                    deleted.push(old.id());
                }
                old
            }
            Delta::Added => delta.new_file(),
            _ => continue,
        };
        let Ok(size) = blob_size(repo, file.id()) else {
            *partial = true;
            return Ok(None);
        };
        total = total.saturating_add(size);
        if size > MAX_DIFF || total > 4 * 1024 * 1024 {
            *partial = true;
            return Ok(None);
        }
    }
    let mut find = DiffFindOptions::new();
    find.renames(true).rename_threshold(55).rename_limit(64);
    check(stop)?;
    diff.find_similar(Some(&mut find))?;
    check(stop)?;
    for delta in diff.deltas() {
        check(stop)?;
        if delta.status() == Delta::Renamed && delta.new_file().path() == Some(&current.path) {
            let old = delta.old_file();
            if deleted.iter().filter(|&&id| id == old.id()).count() != 1 {
                *partial = true;
                return Ok(None);
            }
            return Version::lookup(parent, old.path().ok_or(Error::Read)?);
        }
    }
    Ok(None)
}

/// Walk the history of this path, not every commit in the repository.
/// A merge inherited unchanged from a parent follows that parent. A merge
/// resolution follows both lineages and compares against its first parent.
pub(crate) fn history(path: &Path, stop: &dyn Fn() -> bool) -> Result<History, Error> {
    check(stop)?;
    let (scope, repo, relative) = Scope::open(path)?;
    let head = repo
        .head()
        .map_err(|e| {
            if matches!(e.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) {
                Error::NotTracked
            } else {
                Error::Read
            }
        })?
        .peel_to_commit()?;
    let version = Version::lookup(&head.tree()?, &relative)?.ok_or(Error::NotTracked)?;
    let mut queue = VecDeque::from([(head.id(), version)]);
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut partial = false;
    while let Some((id, current)) = queue.pop_front() {
        check(stop)?;
        if seen.len() >= MAX_COMMITS || rows.len() >= MAX_ROWS || queue.len() >= MAX_COMMITS {
            partial = true;
            break;
        }
        if !seen.insert((id, current.path.clone())) {
            continue;
        }
        let commit = repo.find_commit(id)?;
        let tree = commit.tree()?;
        let mut lineage = Vec::new();
        let mut same = None;
        let mut previous = None;
        let count = commit.parent_count();
        if count > MAX_PARENTS {
            partial = true;
        }
        for index in 0..count.min(MAX_PARENTS) {
            check(stop)?;
            let Ok(parent) = commit.parent(index) else {
                partial = true;
                continue;
            };
            let old = parent.tree()?;
            let parent_version = match Version::lookup(&old, &current.path)? {
                Some(version) => Some(version),
                None => renamed(&repo, &old, &tree, &current, &mut partial, stop)?,
            };
            if let Some(version) = parent_version {
                if version.same(&current) {
                    same = Some((parent.id(), version));
                    break;
                }
                if index == 0 {
                    previous = Some(version.clone());
                }
                lineage.push((parent.id(), version));
            }
        }
        if let Some(parent) = same {
            queue.push_back(parent);
            continue;
        }
        queue.extend(lineage);
        rows.push(Record {
            id,
            time: commit.time().seconds(),
            author: clean(commit.author().name_bytes()),
            subject: clean(commit.summary_bytes().unwrap_or_default()),
            current,
            previous,
        });
    }
    Ok(History {
        scope,
        rows,
        partial,
    })
}

#[derive(Clone)]
pub(crate) struct Extraction {
    scope: Scope,
    blob: Oid,
}

impl Extraction {
    pub(crate) fn new(scope: &Scope, row: &Record) -> Self {
        Self {
            scope: scope.clone(),
            blob: row.current.blob,
        }
    }

    pub(crate) fn read(&self, stop: &dyn Fn() -> bool) -> Result<Vec<u8>, Error> {
        check(stop)?;
        let repo = self.scope.repository()?;
        if blob_size(&repo, self.blob)? > MAX_COPY {
            return Err(Error::Large);
        }
        let blob = repo.find_blob(self.blob)?;
        check(stop)?;
        if blob.content().len() > MAX_COPY {
            return Err(Error::Large);
        }
        Ok(blob.content().to_vec())
    }
}
