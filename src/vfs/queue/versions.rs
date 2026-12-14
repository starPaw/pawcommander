//! Capture the effective source, the intended target and their parent locations.
//! Directory stamps for the destination deliberately exclude child-list times:
//! a successful sibling in the same transfer may have changed them.
use super::{stale, unsupported, Location, Progress, TransferError, TransferItem};
use crate::vfs::transfer::{canonical, entry_metadata, source_children, EntryMetadata};
use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Default)]
pub(super) struct Budget {
    count: usize,
}
const MAX_ENTRIES: usize = 100_000;

pub(in crate::vfs) fn name(hash: &mut Sha256, path: &Path) {
    let bytes = path.as_os_str().as_bytes();
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

pub(in crate::vfs) fn stamp(
    hash: &mut Sha256,
    meta: &EntryMetadata,
    parent: bool,
) -> Result<(), TransferError> {
    match meta {
        EntryMetadata::Local(m) => {
            hash.update([0]);
            hash.update(m.dev().to_le_bytes());
            hash.update(m.ino().to_le_bytes());
            hash.update(m.mode().to_le_bytes());
            hash.update(m.uid().to_le_bytes());
            hash.update(m.gid().to_le_bytes());
            if !parent {
                hash.update(m.len().to_le_bytes());
                hash.update(m.ctime().to_le_bytes());
                hash.update(m.ctime_nsec().to_le_bytes());
                hash.update(m.mtime().to_le_bytes());
                hash.update(m.mtime_nsec().to_le_bytes());
            }
        }
        EntryMetadata::Remote(m) => {
            hash.update([1]);
            hash.update(m.perm.ok_or_else(unsupported)?.to_le_bytes());
            hash.update(m.uid.unwrap_or(u32::MAX).to_le_bytes());
            hash.update(m.gid.unwrap_or(u32::MAX).to_le_bytes());
            if !parent {
                hash.update(m.size.unwrap_or_default().to_le_bytes());
                hash.update(m.mtime.ok_or_else(unsupported)?.to_le_bytes());
            }
        }
    }
    Ok(())
}

pub(super) fn directory(path: &Location) -> Result<[u8; 32], TransferError> {
    let metadata = entry_metadata(path)?.ok_or_else(stale)?;
    if !metadata.is_directory() {
        return Err(stale());
    }
    let mut hash = Sha256::new();
    name(&mut hash, &canonical(path)?);
    stamp(&mut hash, &metadata, true)?;
    Ok(hash.finalize().into())
}

pub(super) fn item(
    item: &TransferItem,
    destination: &Location,
    progress: &mut Progress,
    budget: &mut Budget,
) -> Result<[u8; 32], TransferError> {
    let mut hash = Sha256::new();
    name(&mut hash, &canonical(&item.source)?);
    let source_parent = item.original.parent().ok_or_else(unsupported)?;
    hash.update(directory(&source_parent)?);
    let filename = item.original.path().file_name().ok_or_else(unsupported)?;
    let target = destination.join(filename);
    for (root, required) in [(&item.source, true), (&target, false)] {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((entry, depth)) = stack.pop() {
            progress.checkpoint()?;
            budget.count += 1;
            if budget.count > MAX_ENTRIES || depth > 256 {
                return Err(unsupported());
            }
            name(&mut hash, entry.path());
            let Some(meta) = entry_metadata(&entry)? else {
                if required || depth != 0 {
                    return Err(stale());
                }
                hash.update([0]);
                continue;
            };
            if meta.is_file() {
                hash.update([1]);
                stamp(&mut hash, &meta, false)?;
                if entry.remote() {
                    // SFTP modification times can have one-second resolution.
                    hash.update(crate::vfs::resume_copy::queue_digest(&entry, progress)?);
                }
            } else if meta.is_directory() {
                hash.update([2]);
                stamp(&mut hash, &meta, false)?;
                let children =
                    source_children(&entry, &progress.cancellation().pausable_scan(), true)?;
                if budget.count + stack.len() + children.len() > MAX_ENTRIES {
                    return Err(unsupported());
                }
                hash.update((children.len() as u64).to_le_bytes());
                for child in children.into_iter().rev() {
                    stack.push((entry.join(child), depth + 1));
                }
            } else {
                return Err(unsupported());
            }
        }
    }
    Ok(hash.finalize().into())
}
