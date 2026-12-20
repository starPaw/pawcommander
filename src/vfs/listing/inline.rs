use super::{read_sftp_directory, FileEntry, ListingError, ListingErrorKind, Location, ScanError};
use crate::file_error::{AccessAction, AccessError};
use crate::operations::TransferError;
use crate::vfs::sftp::cached;
use std::path::Component;

/// Read just the requested branch. A tab may have opened its root through a
/// link, but no link below that root can become an expandable directory.
pub(crate) fn read_inline_directory(
    root: &Location,
    location: &Location,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<FileEntry>, TransferError> {
    if cancelled() {
        return Err(TransferError::Cancelled);
    }
    let relative = location
        .path()
        .strip_prefix(root.path())
        .ok()
        .filter(|path| {
            !root.is_archive()
                && root.same_backend(location)
                && !path.as_os_str().is_empty()
                && path.components().all(|c| matches!(c, Component::Normal(_)))
        })
        .ok_or_else(|| ScanError::FolderUnavailable(location.clone()))?;

    // Keep all checks and the listing on one channel. Expanding or refreshing
    // a branch must never initiate authentication or try another SSH profile.
    let channel = match location.sftp_endpoint() {
        Some(endpoint) => Some(cached(endpoint)?.ready().ok_or_else(|| {
            ListingError::new(location.clone(), ListingErrorKind::RequiresSftpConnection)
        })?),
        None => {
            #[cfg(target_os = "macos")]
            crate::smb::check_location(location)?;
            None
        }
    };
    let check_branch = || -> Result<(), TransferError> {
        let mut path = root.clone();
        for name in relative {
            if cancelled() {
                return Err(TransferError::Cancelled);
            }
            path = path.join(name);
            let directory = match &channel {
                Some(sftp) => sftp
                    .lstat(path.path())
                    .map_err(|error| AccessError::new(&path, AccessAction::ReadMetadata, error))?
                    .is_dir(),
                None => local_directory(&path)?,
            };
            if !directory {
                return Err(ScanError::FolderUnavailable(path).into());
            }
        }
        if cancelled() {
            return Err(TransferError::Cancelled);
        }
        Ok(())
    };
    check_branch()?;
    let entries = if let Some(channel) = &channel {
        read_sftp_directory(location, channel, cancelled)?
    } else {
        let mut entries = Vec::new();
        super::visit_directory(location, cancelled, |entry| entries.push(entry))?;
        entries
    };
    // The path-based listing is not atomic. Discard its results if a branch
    // was replaced with a link while the request was in flight.
    check_branch()?;
    Ok(entries)
}

fn local_directory(path: &Location) -> Result<bool, TransferError> {
    let metadata = path
        .path()
        .symlink_metadata()
        .map_err(|error| ListingError::new(path.clone(), ListingErrorKind::LocalMetadata(error)))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(false);
        }
    }
    Ok(metadata.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn inline_listing_is_shallow_and_preserves_exact_source_paths() {
        let fixture = tempfile::tempdir().unwrap();
        let root = Location::Local(fixture.path().to_owned());
        for parent in ["source", "boards"] {
            let branch = root.join(parent);
            let child = branch.join("child");
            fs::create_dir_all(child.path()).unwrap();
            fs::write(branch.join("item").path(), parent).unwrap();
            fs::write(child.join("deeper").path(), parent).unwrap();
            let rows = read_inline_directory(&root, &branch, &|| false).unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().any(|e| e.path == child && e.is_dir));
            assert!(rows
                .iter()
                .any(|e| e.path == branch.join("item") && !e.is_dir));
        }
        let branch = root.join("source");
        assert!(matches!(
            read_inline_directory(&root, &branch, &|| true),
            Err(TransferError::Cancelled)
        ));
        assert!(read_inline_directory(&root, &root, &|| false).is_err());
        assert!(read_inline_directory(&root, &branch.join("../boards"), &|| false).is_err());
        assert!(read_inline_directory(&branch, &root.join("boards"), &|| false).is_err());
        let archive = root.join("test.zip").browse_archive().unwrap();
        assert!(read_inline_directory(&archive, &archive.join("child"), &|| false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn inline_listing_refuses_replaced_ancestors_and_cycles() {
        use std::os::unix::fs::symlink;

        let fixture = tempfile::tempdir().unwrap();
        let root = Location::Local(fixture.path().to_owned());
        let branch = root.join("source");
        let child = branch.join("child");
        fs::create_dir_all(child.path()).unwrap();
        symlink(root.path(), child.join("loop").path()).unwrap();
        let rows = read_inline_directory(&root, &child, &|| false).unwrap();
        assert!(rows[0].is_symlink);
        assert!(read_inline_directory(&root, &rows[0].path, &|| false).is_err());
        fs::rename(branch.path(), root.join("other").path()).unwrap();
        symlink("other", branch.path()).unwrap();
        assert!(read_inline_directory(&root, &child, &|| false).is_err());
    }
}
