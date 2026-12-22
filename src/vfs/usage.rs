//! Allocated blocks reported by macOS for entries under a local folder.
mod entries;
mod index;
mod volume;

pub(crate) use index::Node;

pub(crate) use volume::{analyze_volume, volume, Volume};

use super::{
    guarded_directory::Directory,
    read_scope::{local_subdirectory, ReadScope},
    smb_output, Location,
};
use crate::{
    file_error::{AccessAction, AccessError, Failure, MutationError, ScanError, SmbMutationAction},
    operations::{Cancellation, Progress, TransferError},
};
use rustix::fs::{fstat, fstatfs, openat, Mode, OFlags, Stat};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, OsStr},
    io,
    os::{fd::OwnedFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
};

pub(crate) type NodeId = usize;
type Identity = (i32, u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Folder,
    File,
    Symlink,
    Other,
}

pub(crate) enum Issue {
    Failure(Box<TransferError>),
    AlreadyCounted,
    Partial,
    Pending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coverage {
    Unavailable,
    Partial,
    Complete,
}

#[derive(Debug)]
pub(crate) enum Finish {
    Complete,
    Stopped,
    VolumeUnverified(TransferError),
}

pub(crate) struct Analysis {
    pub(crate) folder: Location,
    pub(crate) nodes: Vec<Node>,
    names: Vec<u8>,
    pub(crate) files: Vec<NodeId>,
    pub(crate) finish: Finish,
    pub(crate) issues: usize,
    pub(crate) issue_examples: Vec<NodeId>,
    pub(crate) root_verification: Option<TransferError>,
    pub(crate) symlinks: usize,
    pub(crate) hard_links: usize,
}

impl Analysis {
    fn new(folder: Location) -> Self {
        Self {
            folder,
            nodes: vec![Node::new(0..0, Kind::Folder, None)],
            names: Vec::new(),
            files: Vec::new(),
            finish: Finish::Complete,
            issues: 0,
            issue_examples: Vec::new(),
            root_verification: None,
            symlinks: 0,
            hard_links: 0,
        }
    }

    pub(crate) fn is_partial(&self) -> bool {
        self.nodes[0].coverage != Coverage::Complete
    }

    fn record_root_error(&mut self, error: TransferError) {
        if matches!(self.finish, Finish::Complete) && is_smb_mount_error(&error) {
            self.finish = Finish::VolumeUnverified(error);
        } else {
            self.root_verification = Some(error);
        }
        if self.nodes[0].coverage == Coverage::Complete {
            self.nodes[0].coverage = Coverage::Partial;
        }
    }
}

enum Work {
    Enter(NodeId, Identity),
    Leave(NodeId),
}

struct Scan<'a> {
    result: Analysis,
    scope: &'a ReadScope,
    volume: Option<&'a Volume>,
    root: &'a OwnedFd,
    work: Vec<Work>,
    visited_folders: HashSet<Identity>,
    links: HashMap<Identity, NodeId>,
    bulk: Option<Box<entries::Buffer>>,
    device: i32,
}

pub(crate) fn analyze(
    folder: &Location,
    progress: &mut Progress,
) -> Result<Analysis, TransferError> {
    analyze_scoped(folder, None, progress)
}

fn open_scope(folder: &Location) -> Result<ReadScope, TransferError> {
    if folder.local().is_none() {
        return Err(ScanError::DiskUsageRequiresLocalFolder(folder.clone()).into());
    }
    let mut mount = smb_output::guard(folder, SmbMutationAction::AnalyzeDiskUsage)?;
    ReadScope::open_with_smb(folder, &mut mount)
        .map_err(|error| folder_error(folder, mount.recheck().err().unwrap_or(error)))
}

fn analyze_scoped(
    folder: &Location,
    volume: Option<&Volume>,
    progress: &mut Progress,
) -> Result<Analysis, TransferError> {
    let cancel = progress.cancellation();
    cancel.check()?;
    let scope = open_scope(folder)?;
    let location = &scope.parent.location;
    let root = scope
        .descriptor
        .as_ref()
        .ok_or_else(|| ScanError::FolderUnavailable(location.clone()))?;
    let stat = (|| {
        Directory::from_scope(&scope)?;
        if let Some(volume) = volume {
            volume.verify_root(root, location)?;
        }
        fstat(root).map_err(|error| {
            AccessError::new(
                location,
                AccessAction::ReadOpenMetadata,
                io::Error::from(error),
            )
            .into()
        })
    })()
    .map_err(|error| folder_error(location, scope.verify_mount().err().unwrap_or(error)))?;
    let mut scan = Scan {
        result: Analysis::new(location.clone()),
        scope: &scope,
        volume,
        root,
        work: vec![Work::Enter(0, identity(&stat))],
        visited_folders: HashSet::new(),
        links: HashMap::new(),
        bulk: (scope.owned_smb_mount().is_none() && local_apfs(root)).then(entries::Buffer::new),
        device: stat.st_dev,
    };
    let mut path = PathBuf::new();
    while let Some(next) = scan.work.pop() {
        let (node, expected) = match next {
            Work::Enter(node, expected) => (node, expected),
            Work::Leave(node) => {
                let end = scan.result.nodes.len();
                scan.result.nodes[node].close_branch(end);
                path.pop();
                continue;
            }
        };
        if node != 0 {
            path.push(scan.result.name(&scan.result.nodes[node]));
        }
        scan.work.push(Work::Leave(node));
        match scan.visit_folder(node, expected, &path, &cancel, progress) {
            Ok(()) => {}
            Err(TransferError::Cancelled) => {
                scan.incomplete(node, Finish::Stopped);
                break;
            }
            Err(error) => {
                if cancel.is_requested() {
                    scan.incomplete(node, Finish::Stopped);
                    break;
                }
                // A listing error can be the first symptom of losing the mount.
                let error = scope.verify_mount().err().unwrap_or(error);
                if is_smb_mount_error(&error) {
                    scan.incomplete(node, Finish::VolumeUnverified(error));
                    break;
                }
                scan.result.nodes[node].issue = Some(Issue::Failure(Box::new(error)));
            }
        }
    }
    let mut result = scan.result;
    drop(scan.visited_folders);
    drop(scan.links);
    drop(scan.work);
    progress.scan_progress(location.path(), result.nodes.len() - 1, true);
    result.index();
    if !matches!(result.finish, Finish::VolumeUnverified(_)) {
        let verified = scope.verify_selected_root(folder);
        if let Err(error) = scope.verify_mount().and(verified) {
            result.record_root_error(folder_error(location, error));
        }
    }
    Ok(result)
}

fn local_apfs(fd: &OwnedFd) -> bool {
    fstatfs(fd).is_ok_and(|s| {
        s.f_flags & libc::MNT_LOCAL as u32 != 0
            && CStr::from_bytes_until_nul(&s.f_fstypename.map(|c| c as u8)) == Ok(c"apfs")
    })
}

// A single, root-relative lookup rejects symlinks in every component. Keep the
// descriptor walk for paths longer than the kernel's single-call buffer.
fn open_folder(root: &OwnedFd, path: &Path, cancel: &Cancellation) -> io::Result<Option<OwnedFd>> {
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    let flags = OFlags::RDONLY
        | OFlags::CLOEXEC
        | OFlags::DIRECTORY
        | OFlags::from_bits_retain(libc::O_NOFOLLOW_ANY as _);
    match openat(root, path, flags, Mode::empty()) {
        Ok(fd) => Ok(Some(fd)),
        Err(rustix::io::Errno::NAMETOOLONG | rustix::io::Errno::INVAL) => {
            local_subdirectory(root, path, cancel)
        }
        Err(error) => Err(error.into()),
    }
}

impl Scan<'_> {
    fn visit_folder(
        &mut self,
        node: NodeId,
        expected: Identity,
        path: &Path,
        cancel: &Cancellation,
        progress: &mut Progress,
    ) -> Result<(), TransferError> {
        cancel.check()?;
        self.scope.verify_mount()?;
        let location = self.result.folder.join(path);
        progress.scan_progress(location.path(), self.result.nodes.len() - 1, false);
        let nested = open_folder(self.root, path, cancel)
            .map_err(|error| AccessError::new(&location, AccessAction::ReadChildren, error))?;
        let descriptor = nested.as_ref().unwrap_or(self.root);
        let mount = self.scope.owned_smb_mount();
        if let Some(mount) = mount {
            mount.verify_directory(descriptor, location.path(), location.path())?;
        }
        if let Some(volume) = self.volume {
            volume.verify_directory(descriptor, &location)?;
        }
        let stat = fstat(descriptor).map_err(|error| {
            AccessError::new(
                &location,
                AccessAction::ReadOpenMetadata,
                io::Error::from(error),
            )
        })?;
        if identity(&stat) != expected {
            return Err(ScanError::FolderUnavailable(location).into());
        }
        if !self.visited_folders.insert(expected) {
            self.result.nodes[node].issue = Some(Issue::AlreadyCounted);
            self.result.nodes[node].coverage = Coverage::Complete;
            return Ok(());
        }
        let allocated = allocated_bytes(&stat);
        self.result.nodes[node].allocated = allocated;
        self.result.nodes[node].own_blocks = allocated;
        self.result.nodes[node].coverage = Coverage::Partial;
        let start = self.result.nodes.len();
        let same_volume = mount.is_some() || self.volume.is_some();
        let buffer = self
            .bulk
            .as_deref_mut()
            .filter(|_| stat.st_dev == self.device);
        let result = &mut self.result;
        let listing = entries::visit(&location, descriptor, cancel, buffer, |name, entry| {
            let id = result.nodes.len();
            if id.is_multiple_of(256) {
                progress.scan_progress(location.path(), id - 1, false);
            }
            let entry = match entry {
                Ok(value) if same_volume && value.identity.0 != stat.st_dev => {
                    Err(ScanError::OtherVolume(location.join(name)).into())
                }
                Ok(value) => Ok(value),
                Err(error) => {
                    self.scope.verify_mount()?;
                    Err(AccessError::new(
                        &location.join(name),
                        AccessAction::ReadMetadata,
                        io::Error::from(error),
                    )
                    .into())
                }
            };
            result.add_entry(node, name, entry, &mut self.work, &mut self.links);
            Ok(())
        });
        // Even a cancelled or failed listing owns the prefix already read.
        result.add_children(node, start);
        listing?;
        cancel.check()?;
        self.scope.verify_mount()?;
        self.result.nodes[node].coverage = Coverage::Complete;
        Ok(())
    }

    fn incomplete(&mut self, node: NodeId, finish: Finish) {
        self.result.finish = finish;
        let current = &mut self.result.nodes[node];
        current.issue = Some(if current.coverage == Coverage::Unavailable {
            Issue::Pending
        } else {
            Issue::Partial
        });
        let end = self.result.nodes.len();
        for work in self.work.drain(..) {
            match work {
                Work::Enter(pending, _) => self.result.nodes[pending].issue = Some(Issue::Pending),
                Work::Leave(folder) => self.result.nodes[folder].close_branch(end),
            }
        }
    }
}

impl Analysis {
    fn add_entry(
        &mut self,
        parent: NodeId,
        name: &OsStr,
        entry: Result<entries::Entry, TransferError>,
        work: &mut Vec<Work>,
        links: &mut HashMap<Identity, NodeId>,
    ) {
        let id = self.nodes.len();
        let start = self.names.len();
        self.names.extend_from_slice(name.as_bytes());
        let mut child = Node::new(start..self.names.len(), Kind::Other, Some(parent));
        let mut duplicate = None;
        match entry {
            Ok(entry) => {
                child.kind = entry.kind;
                child.coverage = Coverage::Complete;
                match entry.kind {
                    Kind::Folder => {
                        child.coverage = Coverage::Unavailable;
                        work.push(Work::Enter(id, entry.identity));
                    }
                    Kind::File => {
                        child.allocated = entry.allocated;
                        child.logical = entry.logical;
                        // Only store multiply linked identities. A known inode can
                        // lose a link while we are scanning another directory.
                        if entry.identity.1 != 0
                            && (entry.links > 1 || links.contains_key(&entry.identity))
                        {
                            duplicate = links
                                .insert(entry.identity, id)
                                .map(|previous| (entry.identity, previous));
                        }
                    }
                    Kind::Symlink => self.symlinks += 1,
                    Kind::Other => {}
                }
            }
            Err(error) => child.issue = Some(Issue::Failure(Box::new(error))),
        }
        self.nodes.push(child);
        if let Some((key, previous)) = duplicate {
            let alias = if self.path(previous) <= self.path(id) {
                links.insert(key, previous);
                id
            } else {
                previous
            };
            self.nodes[alias].allocated = 0;
            self.nodes[alias].hard_link = true;
            self.hard_links += 1;
        }
    }
}

fn is_smb_mount_error(error: &TransferError) -> bool {
    matches!(error, TransferError::Failed(Failure::Mutation(reason))
        if matches!(reason.as_ref(), MutationError::SmbMount { .. }))
}

fn folder_error(location: &Location, error: TransferError) -> TransferError {
    match error {
        TransferError::Failed(Failure::Io { source, .. }) => {
            AccessError::new(location, AccessAction::ReadChildren, source).into()
        }
        TransferError::Failed(Failure::Mutation(error))
            if matches!(*error, MutationError::UndoUnavailable(_)) =>
        {
            ScanError::FolderUnavailable(location.clone()).into()
        }
        error => error,
    }
}

fn identity(stat: &Stat) -> Identity {
    (stat.st_dev, stat.st_ino)
}

fn allocated_bytes(stat: &Stat) -> u64 {
    u64::try_from(stat.st_blocks)
        .unwrap_or_default()
        .saturating_mul(512)
}

#[cfg(test)]
mod tests;
