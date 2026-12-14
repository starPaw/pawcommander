//! Resolve only the mounted volume that actually contains a profile folder.
//! A matching path, display name or old mount point alone is insufficient.
use super::{catalog::Target, mount_id, mount_path};
use crate::{i18n::text, operations::TransferError};
use std::{
    fs::OpenOptions,
    mem::MaybeUninit,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Disk {
    pub(crate) uuid: [u8; 16],
    mount: [i32; 2],
    media: u64,
}

fn select<'a>(
    all: &'a [Target],
    path: &Path,
    expected: Option<[u8; 16]>,
) -> Result<Option<&'a Target>, TransferError> {
    let Some(target) = all
        .iter()
        .filter(|row| path.starts_with(&row.path))
        .max_by_key(|row| row.path.components().count())
    else {
        return Ok(None);
    };
    if target.path.parent().is_none()
        || target.uuid == [0; 16]
        || expected.is_some_and(|id| id != target.uuid)
    {
        return Ok(None);
    }
    if all.iter().filter(|item| item.uuid == target.uuid).count() != 1 {
        return Err(
            text!("Одинаковый идентификатор у нескольких томов. Проверьте подключения.").into(),
        );
    }
    Ok(Some(target))
}

pub(crate) fn probe(
    path: &Path,
    expected: Option<[u8; 16]>,
) -> Result<Option<Disk>, TransferError> {
    let rows: Vec<_> = super::scan()?
        .into_iter()
        .filter_map(|row| row.catalog)
        .collect();
    let Some(target) = select(&rows, path, expected)? else {
        return Ok(None);
    };
    let dir = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_DIRECTORY)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: dir is held open and stat reserves room for one Darwin filesystem record.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: fstatfs initialized stat on successful return.
    let stat = unsafe { stat.assume_init() };
    if stat.f_flags & libc::MNT_LOCAL as u32 == 0
        || mount_path(&stat) != target.path
        || mount_id(&stat) != target.fsid
        || super::field(&stat.f_mntfromname) != target.device.as_c_str()
        || path.canonicalize()? != path
    {
        return Ok(None);
    }
    Ok(Some(Disk {
        uuid: target.uuid,
        mount: target.fsid,
        media: target.media_id,
    }))
}

#[cfg(test)]
impl Disk {
    pub(crate) fn fixture(media: u64) -> Self {
        Self {
            uuid: [42; 16],
            mount: [1, 1],
            media,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn disk(path: &str, id: u8) -> Target {
        Target {
            path: path.into(),
            uuid: [id; 16],
            name: "Backup".into(),
            fsid: [4, 7],
            device: c"test".into(),
            media_id: 11,
        }
    }

    #[test]
    fn sync_events_require_unambiguous_uuid_and_bound_path() {
        let path = Path::new("/Volumes/Backup/Documents");
        let volumes = vec![
            disk("/", 1),
            disk("/Volumes/Backup", 2),
            disk("/Volumes/Other", 3),
        ];
        assert_eq!(select(&volumes, path, None).unwrap().unwrap().uuid, [2; 16]);
        assert!(select(&volumes, path, Some([3; 16])).unwrap().is_none());
        assert!(select(&volumes, Path::new("/Volumes/Backup Other"), None)
            .unwrap()
            .is_none());
        assert!(select(&volumes, Path::new("/home/test"), None)
            .unwrap()
            .is_none());
        let mut duplicate = volumes.clone();
        duplicate.push(disk("/Volumes/Clone", 2));
        assert!(select(&duplicate, path, Some([2; 16])).is_err());
        let mut nested = volumes;
        nested.push(disk("/Volumes/Backup/Documents", 4));
        assert!(select(&nested, path, Some([2; 16])).unwrap().is_none());
    }
}
