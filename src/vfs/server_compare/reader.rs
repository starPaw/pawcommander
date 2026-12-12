use super::{
    matrix::{Observation, Snapshot},
    Location, Problem, Server, Value,
};
use crate::{
    operations::Cancellation,
    vfs::{
        listing::{checked_sftp_child_name, next_sftp_entry},
        transfer::remote_source_matches,
    },
};
use libssh2_sys::{
    LIBSSH2_FX_CONNECTION_LOST, LIBSSH2_FX_NO_CONNECTION, LIBSSH2_FX_NO_SUCH_FILE,
    LIBSSH2_FX_NO_SUCH_PATH, LIBSSH2_FX_PERMISSION_DENIED,
};
use sha2::{Digest, Sha256};
use ssh2::{ErrorCode, FileStat, Sftp};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

const MAX_ENTRIES: usize = 10_000;
const MAX_PATH_BYTES: usize = 4 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DEPTH: usize = 48;

fn error(reason: ssh2::Error) -> Problem {
    match reason.code() {
        ErrorCode::Session(_)
        | ErrorCode::SFTP(LIBSSH2_FX_CONNECTION_LOST | LIBSSH2_FX_NO_CONNECTION) => {
            Problem::Offline
        }
        ErrorCode::SFTP(LIBSSH2_FX_PERMISSION_DENIED) => Problem::Denied,
        ErrorCode::SFTP(LIBSSH2_FX_NO_SUCH_FILE | LIBSSH2_FX_NO_SUCH_PATH) => Problem::Changed,
        _ => Problem::Unreadable,
    }
}

fn root_error(reason: ssh2::Error) -> Problem {
    match error(reason) {
        Problem::Changed => Problem::Missing,
        other => other,
    }
}

fn check(cancel: &Cancellation) -> Result<(), Problem> {
    if cancel.is_requested() {
        Err(Problem::Stopped)
    } else {
        Ok(())
    }
}

#[derive(Default)]
struct Budget {
    entries: usize,
    paths: usize,
    bytes: u64,
}

impl Budget {
    fn reserve(&mut self, bytes: usize) -> Result<(), Problem> {
        self.entries += 1;
        self.paths = self.paths.saturating_add(bytes);
        if self.entries > MAX_ENTRIES || self.paths > MAX_PATH_BYTES {
            return Err(Problem::Limit);
        }
        Ok(())
    }

    fn file(&mut self, size: u64) -> Result<(), Problem> {
        self.bytes = self.bytes.saturating_add(size);
        if self.bytes > MAX_FILE_BYTES {
            return Err(Problem::Limit);
        }
        Ok(())
    }
}

pub(super) fn observe(server: &Server, path: &Path, cancel: &Cancellation) -> Observation {
    check(cancel)?;
    let session = server.pinned()?;
    let channel = session.sftp().map_err(error)?;
    let observation = inspect(server, path, cancel, channel);
    check(cancel)?;
    server.pinned()?;
    observation
}

fn inspect(server: &Server, path: &Path, cancel: &Cancellation, channel: Sftp) -> Observation {
    let mut parents = Vec::new();
    for parent in path
        .ancestors()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        check(cancel)?;
        let metadata = channel.lstat(parent).map_err(root_error)?;
        if !metadata.is_dir() {
            return Err(Problem::UnsafeParent);
        }
        parents.push((parent, metadata));
    }
    let root = Location::Sftp {
        endpoint: server.endpoint.clone(),
        path: path.to_owned(),
    };
    let before = channel.lstat(path).map_err(root_error)?;
    let mut scan = Scan {
        root,
        channel,
        cancel,
        budget: Budget::default(),
        tree: Snapshot::new(),
        revisions: BTreeMap::new(),
    };
    scan.budget.reserve(0)?;
    scan.visit(Path::new(""), before, 0)?;
    for (parent, metadata) in parents {
        check(cancel)?;
        let current = scan.channel.lstat(parent).map_err(error)?;
        if !current.is_dir()
            || current.uid != metadata.uid
            || current.gid != metadata.gid
            || current.perm != metadata.perm
        {
            return Err(Problem::Changed);
        }
    }
    // A write to an earlier file does not normally touch its parent's
    // mtime. Recheck all children after hashing the remaining branches.
    verify_children(&scan.revisions, cancel, |relative| {
        scan.channel
            .lstat(scan.root.join(relative).path())
            .map_err(error)
    })?;
    Ok(scan.tree)
}

fn verify_children(
    revisions: &BTreeMap<PathBuf, FileStat>,
    cancel: &Cancellation,
    mut lstat: impl FnMut(&Path) -> Result<FileStat, Problem>,
) -> Result<(), Problem> {
    // Path ordering checks directories before their descendants. As with all
    // SFTP v3 metadata checks this detects changes, not an atomic snapshot.
    for (path, expected) in revisions {
        check(cancel)?;
        if !remote_source_matches(expected, &lstat(path)?) {
            return Err(Problem::Changed);
        }
    }
    check(cancel)
}

struct Scan<'a> {
    root: Location,
    channel: Sftp,
    cancel: &'a Cancellation,
    budget: Budget,
    tree: Snapshot,
    revisions: BTreeMap<PathBuf, FileStat>,
}

impl Scan<'_> {
    fn visit(&mut self, relative: &Path, before: FileStat, depth: usize) -> Result<(), Problem> {
        check(self.cancel)?;
        if depth > MAX_DEPTH {
            return Err(Problem::Limit);
        }
        let location = if relative.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(relative)
        };
        let path = location.path();
        let value = if before.is_dir() {
            let mut reader = self.channel.opendir(path).map_err(error)?;
            let mut children = BTreeSet::new();
            loop {
                check(self.cancel)?;
                let Some((raw, _)) = next_sftp_entry(&mut reader).map_err(error)? else {
                    break;
                };
                let Some(name) =
                    checked_sftp_child_name(&location, raw).map_err(|_| Problem::Unreadable)?
                else {
                    continue;
                };
                let child = relative.join(name);
                if child.as_os_str().len() + self.root.path().as_os_str().len() + 1 > 4096 {
                    return Err(Problem::Limit);
                }
                self.budget.reserve(child.as_os_str().len())?;
                if !children.insert(child) {
                    return Err(Problem::Changed);
                }
            }
            drop(reader);
            self.recheck(path, &before)?;
            for child in children {
                check(self.cancel)?;
                let metadata = self
                    .channel
                    .lstat(self.root.join(&child).path())
                    .map_err(error)?;
                self.visit(&child, metadata, depth + 1)?;
            }
            Value::Folder
        } else if before.is_file() {
            self.file(path, &before)?
        } else if before.file_type().is_symlink() {
            let target = self.channel.readlink(path).map_err(error)?;
            self.budget.paths = self.budget.paths.saturating_add(target.as_os_str().len());
            if self.budget.paths > MAX_PATH_BYTES {
                return Err(Problem::Limit);
            }
            if self.channel.readlink(path).map_err(error)?.as_os_str() != target.as_os_str() {
                return Err(Problem::Changed);
            }
            Value::Link(target.into_os_string())
        } else {
            return Err(Problem::Unsupported);
        };
        self.recheck(path, &before)?;
        if depth != 0 {
            self.revisions.insert(relative.to_owned(), before);
        }
        self.tree.insert(relative.to_owned(), value);
        Ok(())
    }

    fn recheck(&self, path: &Path, expected: &FileStat) -> Result<(), Problem> {
        check(self.cancel)?;
        let current = self.channel.lstat(path).map_err(error)?;
        if !remote_source_matches(expected, &current) {
            return Err(Problem::Changed);
        }
        Ok(())
    }

    fn file(&mut self, path: &Path, expected: &FileStat) -> Result<Value, Problem> {
        let bytes = expected.size.ok_or(Problem::Unreadable)?;
        self.budget.file(bytes)?;
        check(self.cancel)?;
        let mut input = self.channel.open(path).map_err(error)?;
        if !remote_source_matches(expected, &input.stat().map_err(error)?) {
            return Err(Problem::Changed);
        }
        let mut hash = Sha256::new();
        let mut read = 0u64;
        let mut chunk = [0; 32 * 1024];
        loop {
            check(self.cancel)?;
            let count = input.read(&mut chunk).map_err(|_| Problem::Unreadable)?;
            if count == 0 {
                break;
            }
            read += count as u64;
            if read > bytes {
                return Err(Problem::Changed);
            }
            hash.update(&chunk[..count]);
        }
        if read != bytes || !remote_source_matches(expected, &input.stat().map_err(error)?) {
            return Err(Problem::Changed);
        }
        Ok(Value::File {
            bytes,
            digest: hash.finalize().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn final_pass_detects_an_earlier_file_change_even_if_the_parent_is_unchanged() {
        let stat = |perm, size| FileStat {
            size: Some(size),
            perm: Some(perm),
            mtime: Some(10),
            uid: Some(1),
            gid: Some(1),
            atime: None,
        };
        let revisions = BTreeMap::from([
            (PathBuf::from("folder"), stat(0o040700, 0)),
            (PathBuf::from("folder/first"), stat(0o100600, 3)),
            (PathBuf::from("last"), stat(0o100600, 9)),
        ]);
        let stop = Cancellation::default();
        let mut visited = Vec::new();
        let result = verify_children(&revisions, &stop, |path| {
            visited.push(path.to_owned());
            if path == Path::new("folder/first") {
                Ok(stat(0o100600, 4))
            } else {
                Ok(revisions[path].clone())
            }
        });
        assert_eq!(result, Err(Problem::Changed));
        assert_eq!(
            visited,
            vec![PathBuf::from("folder"), PathBuf::from("folder/first")]
        );
        assert_eq!(
            verify_children(&revisions, &stop, |path| Ok(revisions[path].clone())),
            Ok(())
        );
        assert_eq!(
            verify_children(&revisions, &stop, |_| Err(Problem::Denied)),
            Err(Problem::Denied)
        );
        let mut calls = 0;
        let result = verify_children(&revisions, &stop, |path| {
            calls += 1;
            stop.request();
            Ok(revisions[path].clone())
        });
        assert_eq!(result, Err(Problem::Stopped));
        assert_eq!(calls, 1);
    }

    #[test]
    fn oversized_server_is_refused_without_allocating_or_wrapping() {
        let mut budget = Budget::default();
        budget.file(1).unwrap();
        assert_eq!(budget.file(u64::MAX), Err(Problem::Limit));
        budget.reserve(1).unwrap();
        assert_eq!(budget.reserve(usize::MAX), Err(Problem::Limit));
    }

    #[test]
    fn root_missing_is_distinct_from_a_partial_or_inaccessible_read() {
        let missing = || ssh2::Error::new(ErrorCode::SFTP(LIBSSH2_FX_NO_SUCH_FILE), "fixture");
        assert_eq!(error(missing()), Problem::Changed);
        assert_eq!(root_error(missing()), Problem::Missing);
        assert_eq!(
            root_error(ssh2::Error::new(
                ErrorCode::SFTP(LIBSSH2_FX_PERMISSION_DENIED),
                "fixture"
            )),
            Problem::Denied
        );
    }
}
