//! Batch regular-file metadata on local APFS. Keep the existing no-follow
//! lookup for directories (including mount points and firmlinks) and links.
use super::{allocated_bytes, identity, Identity, Kind};
use crate::{
    file_error::{AccessAction, AccessError, ListingError, ListingErrorKind, ScanError},
    operations::{Cancellation, TransferError},
    vfs::{read_scope::visit_local_entries, Location},
};
use rustix::fs::{fstat, openat, statat, AtFlags, FileType, Mode, OFlags, Stat};
use std::{
    ffi::{CStr, OsStr},
    io,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) kind: Kind,
    pub(super) identity: Identity,
    pub(super) allocated: u64,
    pub(super) logical: u64,
    pub(super) links: u64,
}

impl From<Stat> for Entry {
    fn from(stat: Stat) -> Self {
        Self {
            kind: match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => Kind::Folder,
                FileType::RegularFile => Kind::File,
                FileType::Symlink => Kind::Symlink,
                _ => Kind::Other,
            },
            identity: identity(&stat),
            allocated: allocated_bytes(&stat),
            logical: u64::try_from(stat.st_size).unwrap_or_default(),
            links: u64::from(stat.st_nlink),
        }
    }
}

// Darwin's <sys/attr.h> and <sys/vnode.h>. These two constants are absent in libc.
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
const VREG: u32 = 1;
const COMMON: u32 = libc::ATTR_CMN_RETURNED_ATTRS
    | libc::ATTR_CMN_NAME
    | libc::ATTR_CMN_DEVID
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_FILEID;
// st_blocks includes the resource fork. st_size is the data fork alone.
const FILE: u32 =
    libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE | libc::ATTR_FILE_DATALENGTH;
const BUFFER_SIZE: usize = 64 * 1024;

#[repr(align(8))]
pub(super) struct Buffer([u8; BUFFER_SIZE]);

impl Buffer {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self([0; BUFFER_SIZE]))
    }

    fn read(&mut self, stream: &OwnedFd) -> io::Result<usize> {
        let mut query = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: COMMON | ATTR_CMN_ERROR,
            volattr: 0,
            dirattr: 0,
            fileattr: FILE,
            forkattr: 0,
        };
        // SAFETY: stream stays open. query and the aligned byte buffer are
        // writable through the call. No references into earlier batches live.
        let count = unsafe {
            libc::getattrlistbulk(
                stream.as_raw_fd(),
                std::ptr::addr_of_mut!(query).cast(),
                self.0.as_mut_ptr().cast(),
                self.0.len(),
                0,
            )
        };
        usize::try_from(count).map_err(|_| io::Error::last_os_error())
    }
}

// Darwin packs fields at four-byte boundaries, including 64-bit quantities.
fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (value, rest) = bytes.split_first_chunk::<N>()?;
    *bytes = rest;
    Some(*value)
}

fn file_entry(mut fields: &[u8]) -> Option<Entry> {
    let device = i32::from_ne_bytes(take(&mut fields)?);
    if u32::from_ne_bytes(take(&mut fields)?) != VREG {
        return None;
    }
    let ino = u64::from_ne_bytes(take(&mut fields)?);
    let links = u32::from_ne_bytes(take(&mut fields)?);
    let allocated = u64::try_from(i64::from_ne_bytes(take(&mut fields)?)).ok()?;
    let logical = u64::try_from(i64::from_ne_bytes(take(&mut fields)?)).ok()?;
    if ino == 0 || links == 0 || links > u32::from(u16::MAX) || !allocated.is_multiple_of(512) {
        return None;
    }
    Some(Entry {
        kind: Kind::File,
        identity: (device, ino),
        allocated,
        logical,
        links: u64::from(links),
    })
}

/// A valid name is enough to retry incomplete or failed metadata with statat.
/// A malformed record without a trustworthy name invalidates the enumeration.
fn next_entry<'a>(batch: &mut &'a [u8]) -> Option<(&'a OsStr, Option<Entry>)> {
    let len = u32::from_ne_bytes(*batch.first_chunk()?) as usize;
    if !len.is_multiple_of(8) {
        return None;
    }
    let (record, rest) = batch.split_at_checked(len)?;
    let mut fields = record.get(4..)?;
    let common = u32::from_ne_bytes(take(&mut fields)?);
    let volume = u32::from_ne_bytes(take(&mut fields)?);
    let directory = u32::from_ne_bytes(take(&mut fields)?);
    let file = u32::from_ne_bytes(take(&mut fields)?);
    let fork = u32::from_ne_bytes(take(&mut fields)?);
    if common & libc::ATTR_CMN_NAME == 0 {
        return None;
    }
    let failed = common & ATTR_CMN_ERROR != 0 && u32::from_ne_bytes(take(&mut fields)?) != 0;
    // attrreference_t offsets are relative to the reference, not the record.
    let reference = fields;
    let offset = usize::try_from(i32::from_ne_bytes(take(&mut fields)?)).ok()?;
    let size = u32::from_ne_bytes(take(&mut fields)?) as usize;
    let data = reference.get(8..offset)?;
    let name = CStr::from_bytes_with_nul(reference.get(offset..)?.get(..size)?).ok()?;
    let bytes = name.to_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return None;
    }
    let complete = !failed
        && common & !ATTR_CMN_ERROR == COMMON
        && volume == 0
        && directory == 0
        && file == FILE
        && fork == 0;
    let entry = if complete { file_entry(data) } else { None };
    *batch = rest;
    Some((OsStr::from_bytes(bytes), entry))
}

pub(super) fn visit(
    folder: &Location,
    descriptor: &OwnedFd,
    cancel: &Cancellation,
    bulk: Option<&mut Buffer>,
    mut visit: impl FnMut(&OsStr, rustix::io::Result<Entry>) -> Result<(), TransferError>,
) -> Result<(), TransferError> {
    // Never mix readdir and getattrlistbulk on one open file description.
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if let Some(buffer) = bulk
        && let Ok(stream) = openat(descriptor, c".", flags, Mode::empty())
        && visit_bulk(folder, &stream, cancel, buffer, &mut visit)?
    {
        return Ok(());
    }
    visit_local_entries(folder, descriptor, cancel, |name, stat| {
        visit(name, stat.map(Entry::from))
    })
}

/// Only retry a directory if no row has reached the caller. After that, report
/// a partial result instead of replaying the rows and charging their bytes twice.
fn visit_bulk(
    folder: &Location,
    stream: &OwnedFd,
    cancel: &Cancellation,
    buffer: &mut Buffer,
    visit: &mut impl FnMut(&OsStr, rustix::io::Result<Entry>) -> Result<(), TransferError>,
) -> Result<bool, TransferError> {
    let metadata = || -> Result<Stat, TransferError> {
        fstat(stream).map_err(|error| {
            AccessError::new(
                folder,
                AccessAction::ReadOpenMetadata,
                io::Error::from(error),
            )
            .into()
        })
    };
    let listing =
        |error| ListingError::new(folder.clone(), ListingErrorKind::ReadLocalEntry(error));
    let before = metadata()?;
    let mut delivered = false;
    loop {
        cancel.check()?;
        let count = match buffer.read(stream) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) if !delivered => return Ok(false),
            Err(error) => return Err(listing(error).into()),
        };
        let mut batch = buffer.0.as_slice();
        for _ in 0..count {
            cancel.check()?;
            let Some((name, entry)) = next_entry(&mut batch) else {
                if !delivered {
                    return Ok(false);
                }
                return Err(listing(io::ErrorKind::InvalidData.into()).into());
            };
            let stat = match entry {
                Some(file) if file.identity.0 == before.st_dev => Ok(file),
                _ => statat(stream, name, AtFlags::SYMLINK_NOFOLLOW).map(Entry::from),
            };
            visit(name, stat)?;
            delivered = true;
        }
    }
    cancel.check()?;
    let after = metadata()?;
    if before.st_mtime != after.st_mtime
        || before.st_mtime_nsec != after.st_mtime_nsec
        || before.st_ctime != after.st_ctime
        || before.st_ctime_nsec != after.st_ctime_nsec
    {
        return Err(ScanError::FolderUnavailable(folder.clone()).into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, fs, os::unix::fs::symlink};

    fn regular() -> [u8; 80] {
        let mut bytes = [0; 80];
        for (index, word) in [
            (0, 80),
            (4, COMMON),
            (16, FILE),
            (24, 48),
            (28, 5),
            (32, 7),
            (36, VREG),
            (48, 2),
        ] {
            bytes[index..index + 4].copy_from_slice(&word.to_ne_bytes());
        }
        bytes[40..48].copy_from_slice(&u64::MAX.to_ne_bytes());
        bytes[52..60].copy_from_slice(&4096_i64.to_ne_bytes());
        bytes[60..68].copy_from_slice(&64_i64.to_ne_bytes());
        bytes[72..76].copy_from_slice(b"data");
        bytes
    }

    #[test]
    fn packed_fields_are_bounded_and_incomplete_metadata_requires_stat() {
        let bytes = regular();
        let mut batch = bytes.as_slice();
        let (name, entry) = next_entry(&mut batch).unwrap();
        assert!(batch.is_empty());
        assert_eq!(name, "data");
        assert_eq!(
            entry.unwrap(),
            Entry {
                kind: Kind::File,
                identity: (7, u64::MAX),
                allocated: 4096,
                logical: 64,
                links: 2,
            }
        );
        for end in 0..bytes.len() {
            assert!(next_entry(&mut &bytes[..end]).is_none());
        }
        for (start, value) in [
            (16, FILE & !libc::ATTR_FILE_DATALENGTH),
            (36, 2),
            (48, 0),
            (48, u32::MAX),
            (56, u32::MAX),
            (64, u32::MAX),
        ] {
            let mut damaged = bytes;
            damaged[start..start + 4].copy_from_slice(&value.to_ne_bytes());
            assert_eq!(next_entry(&mut damaged.as_slice()), Some((name, None)));
        }
        for start in [0, 24, 28, 72] {
            let mut damaged = bytes;
            damaged[start..start + 4].copy_from_slice(b"../x");
            assert!(next_entry(&mut damaged.as_slice()).is_none());
        }
        let mut failed = bytes;
        failed.copy_within(24..68, 28);
        failed[4..8].copy_from_slice(&(COMMON | ATTR_CMN_ERROR).to_ne_bytes());
        failed[24..28].copy_from_slice(&libc::EACCES.to_ne_bytes());
        failed[28..32].copy_from_slice(&44_u32.to_ne_bytes());
        assert_eq!(next_entry(&mut failed.as_slice()), Some((name, None)));
    }

    #[test]
    fn hybrid_matches_no_follow_metadata_across_batches_and_keeps_cancelled_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let folder = Location::Local(root.to_owned());
        let fd: OwnedFd = fs::File::open(root).unwrap().into();
        let sparse = root.join("sparse");
        fs::write(&sparse, [1; 4096]).unwrap();
        fs::File::options()
            .write(true)
            .open(&sparse)
            .unwrap()
            .set_len(64 << 20)
            .unwrap();
        fs::hard_link(&sparse, root.join("alias")).unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        symlink("sparse", root.join("link")).unwrap();
        symlink("missing", root.join("dangling")).unwrap();
        // Long file names ensure that even this small fixture spans batches.
        let prefix = "x".repeat(200);
        for i in 0..280 {
            fs::write(root.join(format!("{prefix}-{i}")), []).unwrap();
        }
        let collect = |buffer: Option<&mut Buffer>| {
            let mut rows = BTreeMap::new();
            visit(
                &folder,
                &fd,
                &Cancellation::default(),
                buffer,
                |name, row| {
                    assert!(rows.insert(name.to_owned(), row.unwrap()).is_none());
                    Ok(())
                },
            )
            .unwrap();
            rows
        };
        let mut buffer = Buffer::new();
        let expected = collect(None);
        assert_eq!(expected.len(), 285);
        assert_eq!(collect(Some(&mut buffer)), expected);
        if super::super::local_apfs(&fd) {
            let stream: OwnedFd = fs::File::open(root).unwrap().into();
            let count = buffer.read(&stream).unwrap();
            let mut batch = buffer.0.as_slice();
            assert!((0..count).any(|_| {
                let (name, entry) = next_entry(&mut batch).unwrap();
                entry.is_some_and(|entry| entry == expected[name])
            }));
        }
        let cancel = Cancellation::default();
        let mut seen = 0;
        let result = visit(&folder, &fd, &cancel, Some(&mut buffer), |name, row| {
            assert_eq!(row.unwrap(), expected[name]);
            seen += 1;
            if seen == 3 {
                cancel.request();
            }
            Ok(())
        });
        assert!(matches!(result, Err(TransferError::Cancelled)));
        assert_eq!(seen, 3);
    }

    #[test]
    fn directory_changes_during_bulk_enumeration_are_reported() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("one"), [1]).unwrap();
        let directory = fs::File::open(tmp.path()).unwrap();
        let fd: OwnedFd = directory.try_clone().unwrap().into();
        let folder = Location::Local(tmp.path().to_owned());
        let result = visit(
            &folder,
            &fd,
            &Cancellation::default(),
            Some(&mut Buffer::new()),
            |_, _| {
                directory.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
                Ok(())
            },
        );
        assert!(matches!(
            result, Err(TransferError::Failed(crate::file_error::Failure::Scan(error)))
                if matches!(error.as_ref(), ScanError::FolderUnavailable(path) if path == &folder)
        ));
    }
}
