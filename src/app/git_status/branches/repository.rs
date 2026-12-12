//! All worktree and reference IO stays on the Git worker. No subprocess, network,
//! external hooks, stash, forced checkout or automatic rollback.
use crate::name_match::normalize;
use git2::{
    build::CheckoutBuilder, BranchType, CheckoutNotificationType, Index, Oid, Repository,
    RepositoryState, StatusOptions,
};
use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::MaybeUninit;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
};
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    Repository,
    FirstCommit,
    LocalOnly,
    InvalidName,
    Exists,
    Dirty,
    Conflict,
    Operation,
    Occupied,
    Locked,
    Changed,
    Unsupported,
    Collision,
    Interrupted,
    Protected,
    Worker,
}

impl From<git2::Error> for Issue {
    fn from(error: git2::Error) -> Self {
        match error.code() {
            git2::ErrorCode::Locked => Self::Locked,
            git2::ErrorCode::Exists => Self::Exists,
            git2::ErrorCode::Conflict | git2::ErrorCode::Unmerged => Self::Conflict,
            _ => Self::Repository,
        }
    }
}

impl From<io::Error> for Issue {
    fn from(_: io::Error) -> Self {
        Self::Repository
    }
}

type Result<T> = std::result::Result<T, Issue>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    root: PathBuf,
    admin: PathBuf,
    common: PathBuf,
    root_id: (u64, u64),
    admin_id: (u64, u64),
    current: Option<String>,
    oid: Oid,
}

#[derive(Clone, Debug)]
pub(super) struct Branch {
    pub name: String,
    pub oid: Oid,
    pub occupied: bool,
}

#[derive(Clone, Debug)]
pub(super) enum Change {
    Create(String),
    Switch(Branch),
}

impl Change {
    pub fn name(&self) -> &str {
        match self {
            Self::Create(name) => name,
            Self::Switch(branch) => &branch.name,
        }
    }
}

#[derive(Debug)]
pub(super) struct View {
    folder: PathBuf,
    identity: Identity,
    pub branches: Vec<Branch>,
    pub blocked: Option<Issue>,
}

impl View {
    pub fn current(&self) -> Option<&str> {
        self.identity.current.as_deref()
    }
    pub fn oid(&self) -> Oid {
        self.identity.oid
    }
    pub fn root(&self) -> &Path {
        &self.identity.root
    }
    pub fn request(&self, change: Change) -> Request {
        Request {
            folder: self.folder.clone(),
            identity: self.identity.clone(),
            change,
        }
    }
}

#[derive(Debug)]
pub(super) struct Request {
    folder: PathBuf,
    identity: Identity,
    pub change: Change,
}

fn local_directory(path: &Path) -> Result<(u64, u64)> {
    let path_bytes = CString::new(path.as_os_str().as_bytes()).map_err(|_| Issue::Repository)?;
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path_bytes is terminated and stat has space for one Darwin statfs.
    if unsafe { libc::statfs(path_bytes.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(Issue::Repository);
    }
    // SAFETY: statfs initialized the value on success.
    if unsafe { stat.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(Issue::LocalOnly);
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(Issue::Repository);
    }
    Ok((metadata.dev(), metadata.ino()))
}

fn identity(repo: &Repository, folder: &Path) -> Result<Identity> {
    let root = repo.workdir().ok_or(Issue::Repository)?.canonicalize()?;
    let admin = repo.path().canonicalize()?;
    let common = repo.commondir().canonicalize()?;
    let canonical = folder.canonicalize()?;
    if !canonical.starts_with(&root)
        || canonical.starts_with(&admin)
        || canonical.starts_with(&common)
    {
        return Err(Issue::Repository);
    }
    let root_id = local_directory(&root)?;
    let admin_id = local_directory(&admin)?;
    local_directory(&common)?;
    let head = repo.find_reference("HEAD")?;
    let current = head
        .symbolic_target_bytes()
        .map(|name| {
            std::str::from_utf8(name)
                .ok()
                .and_then(|n| n.strip_prefix("refs/heads/"))
                .map(str::to_owned)
                .ok_or(Issue::Unsupported)
        })
        .transpose()?;
    let oid = repo
        .head()
        .map_err(|err| {
            if err.code() == git2::ErrorCode::UnbornBranch {
                Issue::FirstCommit
            } else {
                err.into()
            }
        })?
        .peel_to_commit()?
        .id();
    Ok(Identity {
        root,
        admin,
        common,
        root_id,
        admin_id,
        current,
        oid,
    })
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.starts_with('-')
        && !name.starts_with("refs/")
        && !name.eq_ignore_ascii_case("HEAD")
        && name != "@"
        && !name.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && git2::Branch::name_is_valid(name).unwrap_or(false)
}

fn clean(repo: &Repository) -> Result<()> {
    let index = repo.index()?;
    let path = index.path().ok_or(Issue::Unsupported)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.nlink() != 1 || path != repo.path().join("index") {
        return Err(Issue::Unsupported);
    }
    if index.has_conflicts() {
        return Err(Issue::Conflict);
    }
    if repo.state() != RepositoryState::Clean {
        return Err(Issue::Operation);
    }
    // Git status intentionally hides skip-worktree and assume-unchanged files.
    if index.iter().any(|e| {
        e.flags & git2::IndexEntryFlag::VALID.bits() != 0
            || e.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
            || e.mode == 0o160000
    }) {
        return Err(Issue::Unsupported);
    }
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .include_unreadable(true)
        .include_ignored(false)
        .recurse_untracked_dirs(false)
        .update_index(false);
    if !repo.statuses(Some(&mut options))?.is_empty() {
        return Err(Issue::Dirty);
    }
    Ok(())
}

// The main worktree has no entry under worktrees/. Include it when viewing a
// linked checkout, and never assume an unreadable or stale registration is free.
fn other_admins(identity: &Identity) -> Result<Vec<PathBuf>> {
    let mut paths = vec![identity.common.clone()];
    let linked = identity.common.join("worktrees");
    if linked.try_exists()? {
        if !fs::symlink_metadata(&linked)?.is_dir() {
            return Err(Issue::Repository);
        }
        for entry in fs::read_dir(linked)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                return Err(Issue::Repository);
            }
            paths.push(entry.path());
        }
    }
    if !paths.contains(&identity.admin) {
        return Err(Issue::Changed);
    }
    paths.retain(|p| p != &identity.admin);
    paths.sort_unstable();
    Ok(paths)
}

fn read_line(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > 4096 {
        return Err(Issue::Unsupported);
    }
    Ok(fs::read_to_string(path)?.trim_end().to_owned())
}

fn occupied(others: &[PathBuf]) -> Result<HashSet<String>> {
    let mut names = HashSet::new();
    for dir in others {
        let head = read_line(&dir.join("HEAD"))?;
        if let Some(name) = head.strip_prefix("ref: refs/heads/") {
            names.insert(normalize(name).into_owned());
        } else if Oid::from_str(&head).is_err() {
            return Err(Issue::Repository);
        }
        // A detached HEAD during a rebase/bisect still reserves its branch.
        for marker in [
            "rebase-merge/head-name",
            "rebase-apply/head-name",
            "BISECT_START",
        ] {
            let file = dir.join(marker);
            if file.try_exists()? {
                let name = read_line(&file)?;
                names.insert(
                    normalize(name.strip_prefix("refs/heads/").unwrap_or(&name)).into_owned(),
                );
            }
        }
    }
    Ok(names)
}

fn branches(repo: &Repository, taken: &HashSet<String>) -> Result<Vec<Branch>> {
    let mut branches = Vec::new();
    let mut normalized = HashSet::new();
    for branch in repo.branches(Some(BranchType::Local))? {
        let (branch, _) = branch?;
        let name = branch.name()?.ok_or(Issue::Unsupported)?;
        if !valid(name) || !normalized.insert(normalize(name).into_owned()) {
            return Err(Issue::Unsupported);
        }
        branches.push(Branch {
            name: name.to_owned(),
            oid: branch.get().target().ok_or(Issue::Unsupported)?,
            occupied: taken.contains(normalize(name).as_ref()),
        });
    }
    branches.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(branches)
}

pub(super) fn inspect(folder: &Path) -> Result<View> {
    let repo = Repository::discover(folder)?;
    let identity = identity(&repo, folder)?;
    let others = other_admins(&identity)?;
    let branches = branches(&repo, &occupied(&others)?)?;
    let blocked = if identity.admin.join("index.lock").try_exists()?
        || identity.admin.join("HEAD.lock").try_exists()?
    {
        Some(Issue::Locked)
    } else {
        clean(&repo).err()
    };
    Ok(View {
        folder: folder.to_owned(),
        identity,
        branches,
        blocked,
    })
}

/// Standard Git lock names. The file identity check avoids unlinking another
/// writer's replacement if somebody manually removed a live lock.
struct Lock {
    path: PathBuf,
    file: File,
}

impl Lock {
    fn acquire(path: PathBuf) -> Result<Self> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|err| {
                if err.kind() == io::ErrorKind::AlreadyExists {
                    Issue::Locked
                } else {
                    Issue::Repository
                }
            })?;
        Ok(Self { path, file })
    }

    fn owned(&self) -> bool {
        matches!((self.file.metadata(),fs::symlink_metadata(&self.path)),
          (Ok(open),Ok(path)) if open.dev() == path.dev() && open.ino() == path.ino())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.owned() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn check_target(repo: &Repository, owners: &[PathBuf], change: &Change) -> Result<()> {
    let taken = occupied(owners)?;
    if taken.contains(normalize(change.name()).as_ref()) {
        return Err(Issue::Occupied);
    }
    let rows = branches(repo, &taken)?;
    match change {
        Change::Create(name) => {
            if rows
                .iter()
                .any(|entry| normalize(&entry.name) == normalize(name))
            {
                return Err(Issue::Exists);
            }
        }
        Change::Switch(branch) => {
            if !rows
                .iter()
                .any(|entry| entry.name == branch.name && entry.oid == branch.oid)
            {
                return Err(Issue::Changed);
            }
        }
    }
    Ok(())
}

// Refuse ignored files and obstructing directories before the first update.
// Git status alone deliberately excludes ignored paths.
fn check_new_paths(root: &Path, old: &Index, next: &Index) -> Result<()> {
    let mut names = HashSet::new();
    for entry in next.iter() {
        let normalized =
            normalize(std::str::from_utf8(&entry.path).map_err(|_| Issue::Unsupported)?);
        if normalized.split('/').any(|part| part == ".git")
            || !names.insert(normalized.into_owned())
        {
            return Err(Issue::Unsupported);
        }
        let path = Path::new(std::ffi::OsStr::from_bytes(&entry.path));
        if entry.mode == 0o160000
            || !path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(Issue::Unsupported);
        }
        if old.get_path(path, 0).is_some() {
            continue;
        }
        let mut candidate = root.to_path_buf();
        let mut steps = path.components().peekable();
        while let Some(step) = steps.next() {
            candidate.push(step);
            match fs::symlink_metadata(&candidate) {
                Ok(metadata) if steps.peek().is_some() && metadata.is_dir() => (),
                Ok(_) => return Err(Issue::Collision),
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(_) => return Err(Issue::Repository),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn apply(request: &Request) -> Result<()> {
    apply_with_review(request, |_| Ok(()))
}

pub(super) fn apply_with_review(
    request: &Request,
    review: impl FnOnce(&[PathBuf]) -> Result<()>,
) -> Result<()> {
    let expected = &request.identity;
    let change = &request.change;
    if !valid(change.name()) {
        return Err(Issue::InvalidName);
    }
    if expected.current.as_deref() == Some(change.name()) {
        return Err(Issue::Exists);
    }
    let repo = Repository::discover(&request.folder)?;
    if identity(&repo, &request.folder)? != *expected {
        return Err(Issue::Changed);
    }
    let others = other_admins(expected)?;
    check_target(&repo, &others, change)?;
    clean(&repo)?;

    // Do not wait for user input under Git locks. A checkout can rewrite
    // any tracked path in the worktree. Include the real metadata directories
    // for linked worktrees even when they are outside that worktree.
    let mut affected = vec![expected.admin.clone()];
    if expected.common != expected.admin {
        affected.push(expected.common.clone());
    }
    if let Change::Switch(branch) = change
        && repo.find_commit(expected.oid)?.tree_id() != repo.find_commit(branch.oid)?.tree_id()
    {
        affected.push(expected.root.clone());
    }
    review(&affected)?;
    let repo = Repository::discover(&request.folder)?;
    if identity(&repo, &request.folder)? != *expected || other_admins(expected)? != others {
        return Err(Issue::Changed);
    }
    check_target(&repo, &others, change)?;
    clean(&repo)?;

    let index_lock = Lock::acquire(expected.admin.join("index.lock"))?;
    let reservations = others
        .iter()
        .map(|dir| Lock::acquire(dir.join("HEAD.lock")))
        .collect::<Result<Vec<_>>>()?;
    let mut transaction = repo.transaction()?;
    transaction.lock_ref("HEAD")?;
    if let Some(source) = &expected.current {
        transaction.lock_ref(&format!("refs/heads/{source}"))?;
    }
    let target = format!("refs/heads/{}", change.name());
    transaction.lock_ref(&target)?;
    let still_owned = || {
        if !index_lock.owned()
            || reservations.iter().any(|lock| !lock.owned())
            || other_admins(expected)? != others
            || identity(&repo, &request.folder)? != *expected
        {
            return Err(Issue::Changed);
        }
        check_target(&repo, &others, change)
    };
    still_owned()?;
    clean(&repo)?;
    match change {
        Change::Create(_) => {
            transaction.set_target(&target, expected.oid, None, "branch: Created from HEAD")?;
        }
        Change::Switch(branch) => {
            let new_commit = repo.find_commit(branch.oid)?;
            let previous = expected
                .current
                .clone()
                .unwrap_or_else(|| expected.oid.to_string());
            let log = format!("checkout: moving from {previous} to {}", branch.name);
            transaction.set_symbolic_target("HEAD", &target, None, &log)?;
            if repo.find_commit(expected.oid)?.tree_id() != new_commit.tree_id() {
                let tree = new_commit.tree()?;
                let staging = tempfile::Builder::new()
                    .prefix("paw-index-")
                    .tempdir_in(&expected.admin)?;
                let staged = staging.path().join("index");
                let mut next = Index::open(&staged)?;
                next.read_tree(&tree)?;
                check_new_paths(&expected.root, &repo.index()?, &next)?;
                next.write()?;
                let old_index = expected.admin.join("index");
                let previous_index = fs::symlink_metadata(&old_index)?;
                fs::set_permissions(&staged, previous_index.permissions())?;
                File::open(&staged)?.sync_all()?;
                let collision = Cell::new(false);
                let mut options = CheckoutBuilder::new();
                options
                    .safe()
                    .overwrite_ignored(false)
                    .remove_untracked(false)
                    .remove_ignored(false)
                    .allow_conflicts(false)
                    .update_index(false)
                    .notify_on(CheckoutNotificationType::CONFLICT | CheckoutNotificationType::DIRTY)
                    .notify(|_, _, _, _, _| {
                        // A stopped notification can return a positive libgit2
                        // callback status. Check it explicitly before publishing.
                        collision.set(true);
                        false
                    });
                still_owned()?;
                clean(&repo)?;
                // Keep Git's index.lock throughout checkout. libgit2's normal
                // checkout writes its index only *after* modifying the files.
                let result = repo.checkout_tree(tree.as_object(), Some(&mut options));
                if collision.get() {
                    return Err(Issue::Collision);
                }
                result.map_err(|error| {
                    if matches!(
                        error.code(),
                        git2::ErrorCode::Conflict | git2::ErrorCode::User
                    ) {
                        Issue::Collision
                    } else {
                        Issue::Interrupted
                    }
                })?;
                // The selected subfolder can disappear on a branch switch.
                if !index_lock.owned()
                    || reservations.iter().any(|lock| !lock.owned())
                    || other_admins(expected).ok().as_ref() != Some(&others)
                {
                    return Err(Issue::Interrupted);
                }
                if repo
                    .diff_index_to_workdir(Some(&next), None)
                    .map_err(|_| Issue::Interrupted)?
                    .deltas()
                    .next()
                    .is_some()
                {
                    return Err(Issue::Interrupted);
                }
                drop(next);
                let live = fs::symlink_metadata(&old_index).map_err(|_| Issue::Interrupted)?;
                if live.ino() != previous_index.ino()
                    || live.dev() != previous_index.dev()
                    || live.ctime() != previous_index.ctime()
                    || live.ctime_nsec() != previous_index.ctime_nsec()
                {
                    return Err(Issue::Interrupted);
                }
                fs::rename(staged, old_index).map_err(|_| Issue::Interrupted)?;
            }
        }
    }
    transaction.commit().map_err(|_| Issue::Interrupted)?;
    Ok(())
}
