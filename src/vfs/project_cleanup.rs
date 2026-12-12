//! Local build output discovery. A folder name alone never authorizes removal.
mod trash;

use super::{
    compare::scan_limit,
    guarded_directory::{stale, Directory},
    read_scope::{local_subdirectory, visit_local_entries, ReadScope},
    undo::Parent,
    Location,
};
use crate::{
    file_error::{AccessAction, AccessError, Failure, ScanError},
    operations::{Cancellation, Progress, TransferError},
};
use rustix::fs::{fstat, fstatfs, open, FileType, Mode, OFlags, Stat};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
};

pub(crate) use trash::Plan;

type Identity = (i32, u64, i64, i64);
type Entries = BTreeMap<OsString, Stat>;
type DigestBytes = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Node,
    Cargo,
    Python,
    Xcode,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Node => "Node.js",
            Self::Cargo => "Cargo",
            Self::Python => "Python",
            Self::Xcode => "Xcode",
        }
    }
}

#[derive(Clone)]
struct Marker {
    name: OsString,
    version: DigestBytes,
}

#[derive(Clone)]
pub(crate) struct Candidate {
    pub(crate) path: PathBuf,
    pub(crate) kind: Kind,
    pub(crate) allocated: u64,
    parent: Identity,
    marker: Option<Marker>,
    id: Identity,
    version: DigestBytes,
    tree: DigestBytes,
}

pub(crate) struct Scan {
    root: Parent,
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) skipped: usize,
    pub(crate) first_issue: Option<TransferError>,
}

impl Scan {
    pub(crate) fn plan(&self, selected: &BTreeSet<usize>) -> Option<Plan> {
        if selected.is_empty() {
            return None;
        }
        let items = selected
            .iter()
            .map(|&index| self.candidates.get(index).cloned())
            .collect::<Option<Vec<_>>>()?;
        Some(Plan {
            root: self.root.clone(),
            items,
        })
    }

    fn skip(&mut self, error: TransferError) -> Result<(), TransferError> {
        if matches!(&error, TransferError::Cancelled)
            || matches!(&error, TransferError::Failed(Failure::Scan(reason))
                if matches!(reason.as_ref(), ScanError::DiskUsageLimit(_)))
        {
            return Err(error);
        }
        self.skipped += 1;
        self.first_issue.get_or_insert(error);
        Ok(())
    }
}

fn protected(name: &OsStr) -> bool {
    let name = name.as_encoded_bytes();
    [".git", ".hg", ".svn", ".Trash", ".Trashes"]
        .iter()
        .any(|entry| name.eq_ignore_ascii_case(entry.as_bytes()))
        || name.starts_with(b".pawcommander-")
}

fn identity(stat: &Stat) -> Identity {
    (
        stat.st_dev,
        stat.st_ino,
        stat.st_birthtime,
        stat.st_birthtime_nsec,
    )
}

// Access times may change during inspection. A rename changes only the held
// folder's ctime, so check that separately before the no-replacement rename.
fn version(stat: &Stat, include_change: bool) -> DigestBytes {
    let mut hash = Sha256::new();
    hash.update(stat.st_dev.to_le_bytes());
    hash.update(stat.st_ino.to_le_bytes());
    hash.update(stat.st_birthtime.to_le_bytes());
    hash.update(stat.st_birthtime_nsec.to_le_bytes());
    hash.update(stat.st_mode.to_le_bytes());
    hash.update(stat.st_uid.to_le_bytes());
    hash.update(stat.st_gid.to_le_bytes());
    hash.update(stat.st_nlink.to_le_bytes());
    hash.update(stat.st_size.to_le_bytes());
    hash.update(stat.st_mtime.to_le_bytes());
    hash.update(stat.st_mtime_nsec.to_le_bytes());
    if include_change {
        hash.update(stat.st_ctime.to_le_bytes());
        hash.update(stat.st_ctime_nsec.to_le_bytes());
    }
    hash.finalize().into()
}

fn descriptor(scope: &ReadScope) -> Result<&OwnedFd, TransferError> {
    scope
        .descriptor
        .as_ref()
        .ok_or_else(|| stale(&scope.parent.location))
}

fn metadata(fd: &OwnedFd) -> Result<Stat, TransferError> {
    Ok(fstat(fd).map_err(io::Error::from)?)
}

fn root_scope(folder: &Location, cancel: &Cancellation) -> Result<ReadScope, TransferError> {
    cancel.check()?;
    let local = || ScanError::DiskUsageRequiresLocalFolder(folder.clone());
    let path = folder.local().ok_or_else(local)?;
    let relative = path.strip_prefix("/").map_err(|_| local())?;
    if relative.iter().any(protected) {
        return Err(ScanError::FolderUnavailable(folder.clone()).into());
    }
    // ReadScope normally canonicalizes a selected symlink. Here even the
    // selected folder and its ancestors must be direct directory entries.
    let slash = open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let opened = local_subdirectory(&slash, relative, cancel)
        .map_err(|error| AccessError::new(folder, AccessAction::ReadChildren, error))?;
    let fd = opened.as_ref().unwrap_or(&slash);
    if fstatfs(fd).map_err(io::Error::from)?.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(local().into());
    }
    let scope = ReadScope::open(folder)?;
    if scope.parent.location != *folder
        || identity(&metadata(fd)?) != identity(&metadata(descriptor(&scope)?)?)
    {
        return Err(stale(folder));
    }
    Directory::from_scope(&scope)?;
    Ok(scope)
}

fn subfolder(
    scope: &ReadScope,
    path: &Path,
    expected: Identity,
    cancel: &Cancellation,
) -> Result<OwnedFd, TransferError> {
    let root = descriptor(scope)?;
    let handle = local_subdirectory(root, path, cancel)?
        .map_or_else(|| rustix::io::dup(root).map_err(io::Error::from), Ok)?;
    if identity(&metadata(&handle)?) != expected {
        return Err(stale(&scope.parent.location.join(path)));
    }
    Ok(handle)
}

#[derive(Default)]
struct Budget {
    entries: usize,
    path_bytes: usize,
}

impl Budget {
    fn entries(
        &mut self,
        scope: &ReadScope,
        path: &Path,
        handle: &OwnedFd,
        cancel: &Cancellation,
    ) -> Result<Entries, TransferError> {
        let root = &scope.parent.location;
        let folder = root.join(path);
        let mut entries = Entries::new();
        visit_local_entries(&folder, handle, cancel, |name, stat| {
            let item = path.join(name);
            self.entries += 1;
            self.path_bytes += item.as_os_str().len();
            if let Some(limit) = scan_limit(root, &item, self.entries, self.path_bytes) {
                return Err(ScanError::DiskUsageLimit(limit).into());
            }
            let stat = stat.map_err(|error| {
                AccessError::new(
                    &folder.join(name),
                    AccessAction::ReadMetadata,
                    io::Error::from(error),
                )
            })?;
            if entries.insert(name.to_owned(), stat).is_some() {
                return Err(ScanError::DuplicateEntry {
                    directory: folder.clone(),
                    name: name.into(),
                }
                .into());
            }
            Ok(())
        })?;
        Ok(entries)
    }
}

fn marker(entries: &Entries, names: &[&str], device: i32) -> Option<Marker> {
    names.iter().find_map(|name| {
        let stat = entries.get(OsStr::new(name))?;
        (stat.st_dev == device && FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile)
            .then(|| Marker {
                name: (*name).into(),
                version: version(stat, true),
            })
    })
}

fn classify(
    folder: &Path,
    name: &OsStr,
    entries: &Entries,
    device: i32,
) -> Option<(Kind, Option<Marker>)> {
    // A shared Xcode DerivedData root holds unrelated projects. Offer each
    // proven project directory separately, never the entire shared parent.
    if folder.file_name() == Some(OsStr::new("DerivedData")) {
        return Some((Kind::Xcode, None));
    }
    let (kind, marker) = match name.to_str()? {
        "node_modules" => (Kind::Node, marker(entries, &["package.json"], device)?),
        "target" => (Kind::Cargo, marker(entries, &["Cargo.toml"], device)?),
        ".venv" => (
            Kind::Python,
            marker(
                entries,
                &[
                    "pyproject.toml",
                    "requirements.txt",
                    "setup.py",
                    "setup.cfg",
                    "Pipfile",
                    "uv.lock",
                ],
                device,
            )?,
        ),
        "DerivedData" => {
            let (name, stat) = entries.iter().find(|(name, stat)| {
                stat.st_dev == device
                    && FileType::from_raw_mode(stat.st_mode) == FileType::Directory
                    && matches!(
                        Path::new(name).extension().and_then(OsStr::to_str),
                        Some("xcodeproj" | "xcworkspace")
                    )
            })?;
            (
                Kind::Xcode,
                Marker {
                    name: name.clone(),
                    version: version(stat, true),
                },
            )
        }
        _ => return None,
    };
    Some((kind, Some(marker)))
}

#[derive(Default)]
struct Layout {
    node_package: bool,
    cargo_marker: bool,
    cargo_output: bool,
    venv_config: bool,
    venv_bin: bool,
    venv_lib: bool,
    xcode_info: bool,
    shared_xcode_cache: bool,
    xcode_output: bool,
}

impl Layout {
    fn record(&mut self, path: &Path, kind: FileType) {
        let Some(name) = path.to_str() else { return };
        match (kind, name) {
            (
                FileType::RegularFile,
                ".package-lock.json" | ".modules.yaml" | ".yarn-integrity" | ".yarn-state.yml",
            ) => self.node_package = true,
            (FileType::RegularFile, ".rustc_info.json" | "CACHEDIR.TAG") => {
                self.cargo_marker = true
            }
            (FileType::Directory, "debug" | "release" | "doc" | "build") => {
                self.cargo_output = true
            }
            (FileType::RegularFile, "pyvenv.cfg") => self.venv_config = true,
            (FileType::Directory, "bin") => self.venv_bin = true,
            (FileType::Directory, "lib") => self.venv_lib = true,
            (FileType::RegularFile, "info.plist") => self.xcode_info = true,
            (FileType::RegularFile, _)
                if path.file_name() == Some(OsStr::new("info.plist"))
                    && path.components().count() == 2 =>
            {
                self.shared_xcode_cache = true;
            }
            (FileType::Directory, "Build/Products" | "Build/Intermediates.noindex") => {
                self.xcode_output = true
            }
            (FileType::RegularFile, _) if path.file_name() == Some(OsStr::new("package.json")) => {
                let depth = path.components().count();
                self.node_package |= depth == 2 || (depth == 3 && name.starts_with('@'));
            }
            _ => {}
        }
    }

    fn confirms(&self, kind: Kind, sibling: bool) -> bool {
        match kind {
            Kind::Node => self.node_package,
            Kind::Cargo => self.cargo_marker && self.cargo_output,
            Kind::Python => self.venv_config && self.venv_bin && self.venv_lib,
            Kind::Xcode => {
                (sibling || self.xcode_info) && !self.shared_xcode_cache && self.xcode_output
            }
        }
    }
}

struct Tree {
    digest: DigestBytes,
    layout: Layout,
    allocated: u64,
}

fn allocated(stat: &Stat) -> u64 {
    u64::try_from(stat.st_blocks)
        .unwrap_or_default()
        .saturating_mul(512)
}

fn measure(
    scope: &ReadScope,
    base: &Path,
    expected: Identity,
    budget: &mut Budget,
    progress: &mut Progress,
) -> Result<Tree, TransferError> {
    let cancel = progress.cancellation();
    let mut stack = vec![(PathBuf::new(), expected)];
    let mut digest = Sha256::new();
    let mut layout = Layout::default();
    let mut bytes = 0u64;
    let root = &scope.parent.location;
    while let Some((relative, id)) = stack.pop() {
        cancel.check()?;
        let path = base.join(&relative);
        progress.item(&root.path().join(&path));
        let handle = subfolder(scope, &path, id, &cancel)?;
        if relative.as_os_str().is_empty() {
            let stat = metadata(&handle)?;
            digest.update(version(&stat, false));
            bytes = allocated(&stat);
        }
        for (name, stat) in budget.entries(scope, &path, &handle, &cancel)? {
            cancel.check()?;
            let child = relative.join(&name);
            if stat.st_dev != expected.0 {
                return Err(ScanError::OtherVolume(root.join(path.join(name))).into());
            }
            if protected(&name) {
                return Err(ScanError::FolderUnavailable(root.join(path.join(name))).into());
            }
            let kind = FileType::from_raw_mode(stat.st_mode);
            digest.update(child.as_os_str().len().to_le_bytes());
            digest.update(child.as_os_str().as_encoded_bytes());
            digest.update(version(&stat, true));
            layout.record(&child, kind);
            match kind {
                FileType::Directory => stack.push((child, identity(&stat))),
                FileType::RegularFile if stat.st_nlink > 1 => continue,
                FileType::RegularFile | FileType::Symlink => {}
                _ => return Err(ScanError::FolderUnavailable(root.join(path.join(name))).into()),
            }
            bytes = bytes.saturating_add(allocated(&stat));
        }
    }
    Ok(Tree {
        digest: digest.finalize().into(),
        layout,
        allocated: bytes,
    })
}

pub(crate) fn scan(folder: &Location, progress: &mut Progress) -> Result<Scan, TransferError> {
    let cancel = progress.cancellation();
    let scope = root_scope(folder, &cancel)?;
    let id = identity(&metadata(descriptor(&scope)?)?);
    let mut result = Scan {
        root: scope.parent.clone(),
        candidates: Vec::new(),
        skipped: 0,
        first_issue: None,
    };
    let mut budget = Budget::default();
    let mut stack = vec![(PathBuf::new(), id)];
    while let Some((relative, parent)) = stack.pop() {
        cancel.check()?;
        let here = folder.path().join(&relative);
        progress.item(&here);
        let entries = subfolder(&scope, &relative, parent, &cancel)
            .and_then(|fd| budget.entries(&scope, &relative, &fd, &cancel));
        let entries = match entries {
            Ok(items) => items,
            Err(error) if relative.as_os_str().is_empty() => return Err(error),
            Err(error) => {
                result.skip(error)?;
                continue;
            }
        };
        for (name, stat) in &entries {
            cancel.check()?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::Directory || protected(name) {
                continue;
            }
            let path = relative.join(name);
            if stat.st_dev != id.0 {
                result.skip(ScanError::OtherVolume(folder.join(&path)).into())?;
                continue;
            }
            if let Some((kind, marker)) = classify(&here, name, &entries, id.0) {
                match measure(&scope, &path, identity(stat), &mut budget, progress) {
                    Ok(tree) if tree.layout.confirms(kind, marker.is_some()) => {
                        result.candidates.push(Candidate {
                            path,
                            kind,
                            allocated: tree.allocated,
                            parent,
                            marker,
                            id: identity(stat),
                            version: version(stat, true),
                            tree: tree.digest,
                        });
                    }
                    Ok(_) if name.as_os_str() == OsStr::new("DerivedData") => {
                        stack.push((path, identity(stat)))
                    }
                    Ok(_) => {}
                    Err(error) => result.skip(error)?,
                }
            } else if !matches!(name.to_str(), Some("node_modules" | "target" | ".venv"))
                && !matches!(
                    Path::new(name).extension().and_then(OsStr::to_str),
                    Some("app" | "bundle" | "framework" | "photoslibrary")
                )
            {
                stack.push((path, identity(stat)));
            }
        }
    }
    cancel.check()?;
    scope.verify_selected_root(folder)?;
    result.candidates.sort_unstable_by(|a, b| {
        b.allocated
            .cmp(&a.allocated)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(result)
}

#[cfg(test)]
mod tests;
