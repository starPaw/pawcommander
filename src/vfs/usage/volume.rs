//! Resolve a volume from the open directory. A path prefix is insufficient for
//! APFS firmlinks such as /Users, whose mount point is /System/Volumes/Data.
use super::{analyze_scoped, open_scope, Analysis, Location, Progress, ScanError, TransferError};
use crate::file_error::{AccessAction, AccessError};
use rustix::fs::fstatfs;
use std::{
    ffi::{CStr, OsStr},
    mem::{offset_of, size_of},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};

#[derive(Clone)]
pub(crate) struct Volume {
    pub(crate) root: Location,
    pub(crate) name: String,
    pub(crate) total: u64,
    pub(crate) available: u64,
    fsid: libc::fsid_t,
    uuid: Option<[u8; 16]>,
}

/// This probe may block on a mounted share. Only call it from a worker.
pub(crate) fn volume(folder: &Location) -> Option<Volume> {
    probe(folder).ok()
}

fn probe(folder: &Location) -> Result<Volume, TransferError> {
    let scope = open_scope(folder)?;
    let info = scope.descriptor.as_ref().and_then(Volume::read);
    scope.verify_selected_root(folder)?;
    info.ok_or_else(|| ScanError::FolderUnavailable(folder.clone()).into())
}

pub(crate) fn analyze_volume(
    folder: &Location,
    expected: &Volume,
    progress: &mut Progress,
) -> Result<Analysis, TransferError> {
    progress.cancellation().check()?;
    // Both the original selection and the root opened for the walk must still
    // refer to the displayed mount. Space may have changed since the probe.
    if !expected.same_mount(&probe(folder)?) {
        return Err(ScanError::OtherVolume(folder.clone()).into());
    }
    analyze_scoped(&expected.root, Some(expected), progress)
}

impl Volume {
    fn read(fd: &OwnedFd) -> Option<Self> {
        let stat = fstatfs(fd).ok()?;
        let name_bytes = stat.f_mntonname.map(|c| c as u8);
        let mount = CStr::from_bytes_until_nul(&name_bytes).ok()?;
        let path = Path::new(OsStr::from_bytes(mount.to_bytes()));
        if !path.is_absolute()
            || stat.f_bsize == 0
            || stat.f_blocks == 0
            || stat.f_bavail > stat.f_blocks
        {
            return None;
        }
        let block = u64::from(stat.f_bsize);
        let (label, uuid) = volume_attributes(fd).unzip();
        let name = label.filter(|s| !s.is_empty()).unwrap_or_else(|| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        });
        Some(Self {
            root: Location::Local(path.to_owned()),
            name,
            total: stat.f_blocks.checked_mul(block)?,
            available: stat.f_bavail.checked_mul(block)?,
            fsid: stat.f_fsid,
            uuid: uuid.filter(|id| *id != [0; 16]),
        })
    }

    fn same_mount(&self, other: &Self) -> bool {
        self.root == other.root && self.fsid == other.fsid && self.uuid == other.uuid
    }

    pub(super) fn verify_root(
        &self,
        fd: &OwnedFd,
        location: &Location,
    ) -> Result<(), TransferError> {
        if location != &self.root || !Self::read(fd).is_some_and(|v| self.same_mount(&v)) {
            return Err(ScanError::OtherVolume(location.clone()).into());
        }
        Ok(())
    }

    pub(super) fn verify_directory(
        &self,
        fd: &OwnedFd,
        location: &Location,
    ) -> Result<(), TransferError> {
        // APFS System and Data can have equal st_dev but different mount IDs.
        let current = fstatfs(fd).map_err(|error| {
            AccessError::new(
                location,
                AccessAction::ReadOpenMetadata,
                std::io::Error::from(error),
            )
        })?;
        if current.f_fsid != self.fsid {
            return Err(ScanError::OtherVolume(location.clone()).into());
        }
        Ok(())
    }
}

fn volume_attributes(fd: &OwnedFd) -> Option<(String, [u8; 16])> {
    // Darwin returns the fixed fields in attribute order followed by the name.
    #[repr(C)]
    struct Attributes {
        length: u32,
        name: libc::attrreference_t,
        uuid: [u8; 16],
        bytes: [u8; 1024],
    }
    let mut query = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_NAME | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    // SAFETY: Attributes consists solely of integers and byte arrays.
    let mut result: Attributes = unsafe { std::mem::zeroed() };
    // SAFETY: Both buffers are live and match the requested attributes. The
    // borrowed descriptor remains open through the call.
    if unsafe {
        libc::fgetattrlist(
            fd.as_raw_fd(),
            std::ptr::addr_of_mut!(query).cast(),
            std::ptr::addr_of_mut!(result).cast(),
            size_of::<Attributes>(),
            0,
        )
    } != 0
    {
        return None;
    }
    let offset = offset_of!(Attributes, bytes);
    let length = result.name.attr_length as usize;
    if result.name.attr_dataoffset as usize != offset - offset_of!(Attributes, name)
        || offset + length > result.length as usize
    {
        return None;
    }
    let name = CStr::from_bytes_with_nul(result.bytes.get(..length)?).ok()?;
    Some((name.to_string_lossy().into_owned(), result.uuid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{file_error::Failure, operations::Cancellation};

    #[test]
    fn probe_uses_the_mounted_volume_even_for_an_empty_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = Location::Local(tmp.path().to_owned());
        let actual = volume(&folder).unwrap();
        let stat = rustix::fs::statfs(tmp.path()).unwrap();
        assert_eq!(actual.total, stat.f_blocks * u64::from(stat.f_bsize));
        assert!(actual.available <= actual.total);
        assert!(!actual.name.is_empty());
        assert_ne!(actual.root, folder);
        let root = open_scope(&actual.root).unwrap();
        let fd = root.descriptor.as_ref().unwrap();
        actual.verify_root(fd, &root.parent.location).unwrap();
        let mut refreshed = actual.clone();
        refreshed.available = actual.available.wrapping_add(1);
        assert!(actual.same_mount(&refreshed));
        let missing = folder.join("missing");
        assert!(volume(&missing).is_none());
    }

    #[test]
    fn stale_selection_and_redirected_mount_root_fail_before_enumeration() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = Location::Local(tmp.path().to_owned());
        let mut expected = volume(&folder).unwrap();
        let scope = open_scope(&folder).unwrap();
        let fd = scope.descriptor.as_ref().unwrap();
        assert!(expected.verify_root(fd, &folder).is_err());
        expected.uuid = expected.uuid.is_none().then_some([1; 16]);
        let mut checks = 0;
        let cancel = Cancellation::at_checkpoint(move || {
            checks += 1;
            checks > 1
        });
        assert!(matches!(
            analyze_volume(&folder, &expected, &mut Progress::with_cancellation(cancel)),
            Err(TransferError::Failed(Failure::Scan(error)))
                if matches!(error.as_ref(), ScanError::OtherVolume(path) if path == &folder)
        ));
    }

    #[test]
    fn different_mount_ids_are_excluded_even_when_device_ids_match() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = Location::Local(tmp.path().to_owned());
        let mut expected = volume(&folder).unwrap();
        let scope = open_scope(&folder).unwrap();
        let fd = scope.descriptor.as_ref().unwrap();
        expected.verify_directory(fd, &folder).unwrap();
        // A sibling APFS volume can report the same st_dev. Change only the
        // mount ID to simulate that boundary without mounting a test disk.
        expected.fsid = rustix::fs::statfs("/dev").unwrap().f_fsid;
        assert!(matches!(
            expected.verify_directory(fd, &folder),
            Err(TransferError::Failed(Failure::Scan(error)))
                if matches!(error.as_ref(), ScanError::OtherVolume(path) if path == &folder)
        ));
    }
}
