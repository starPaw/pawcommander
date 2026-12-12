use super::super::{open_index, owner_only, private_file, Revision};
use super::{
    relative, scan, Error, Item, Measurement, Progress, Result, Row, Store, Summary, Tree,
    MAX_BYTES, MAX_ENTRIES, MAX_PATH_BYTES, MAX_SNAPSHOTS,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::PathBuf,
};

const HEADER: usize = 8192;
const DIGEST: usize = 32;
const MAX_LINE: u64 = 18 * 1024;
const SUFFIX: &str = ".pcsnap";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    raw: Vec<u8>,
    item: Option<Item>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

// Darwin can grant extra access via inherited ACLs despite mode 0700 or
// 0600. Refuse an extended ACL rather than changing the user's permissions.
fn no_acl(file: &File) -> Result<()> {
    use std::ffi::{c_int, c_void};
    const ACL_TYPE_EXTENDED: c_int = 0x100;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
        fn acl_free(value: *mut c_void) -> c_int;
    }
    // SAFETY: file is live, and this requests the Darwin extended ACL.
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if !acl.is_null() {
        // SAFETY: this allocation came from acl_get_fd_np and is freed once.
        unsafe { acl_free(acl) };
        return Err(Error::Unsafe);
    }
    // Darwin reports ENOENT when a live descriptor has no extended ACL.
    if io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
        return Err(Error::Unsafe);
    }
    Ok(())
}

fn guard(store: &Store) -> Result<()> {
    use rustix::fs::{open, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let directory = File::from(open(&store.directory, flags, Mode::empty())?);
    if !owner_only(&directory.metadata()?) {
        return Err(Error::Unsafe);
    }
    no_acl(&directory)?;
    let (_, lock) = open_index(&store.directory.join("catalog.lock"))?;
    if private_file(&store._lock)? != lock {
        return Err(Error::Changed);
    }
    Ok(())
}

fn open_snapshot(path: &std::path::Path) -> Result<(File, Revision)> {
    let (file, revision) = open_index(path)?;
    no_acl(&file)?;
    Ok((file, revision))
}

fn checked_path(store: &Store, id: &str) -> Result<PathBuf> {
    if !valid_id(id) {
        return Err(Error::Invalid);
    }
    guard(store)?;
    Ok(store.directory.join(format!("{id}{SUFFIX}")))
}

fn header(file: &mut File, size: u64) -> Result<Summary> {
    if !(HEADER as u64 + DIGEST as u64..=MAX_BYTES).contains(&size) {
        return Err(Error::Invalid);
    }
    let mut buffer = [0; HEADER];
    file.read_exact(&mut buffer).map_err(|_| Error::Invalid)?;
    let (body, hash) = buffer.split_at(HEADER - DIGEST);
    if Sha256::digest(body)[..] != hash[..] {
        return Err(Error::Invalid);
    }
    let data: Summary = serde_json::from_slice(body).map_err(|_| Error::Invalid)?;
    if data.version != 1
        || !data.folder.path.is_absolute()
        || data.entries > MAX_ENTRIES
        || data.unreadable > data.entries
        || data.millis < 0
        || chrono::DateTime::from_timestamp_millis(data.millis).is_none()
    {
        return Err(Error::Invalid);
    }
    Ok(data)
}

pub(super) fn inventory(store: &Store, progress: &Progress) -> Result<Vec<Row>> {
    guard(store)?;
    let mut rows = Vec::new();
    for entry in fs::read_dir(&store.directory)? {
        progress.check()?;
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(id) = name.strip_suffix(SUFFIX).filter(|id| valid_id(id)) else {
            continue;
        };
        if rows.len() >= MAX_SNAPSHOTS {
            return Err(Error::Full);
        }
        let (mut file, revision) = open_snapshot(&checked_path(store, id)?)?;
        let summary = header(&mut file, revision.size).ok();
        rows.push(Row {
            id: id.to_owned(),
            revision,
            summary,
        });
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.summary.as_ref().map(|s| s.millis)));
    Ok(rows)
}

pub(super) fn publish(store: &Store, measurement: Measurement, progress: &Progress) -> Result<Row> {
    guard(store)?;
    let mut pending = tempfile::Builder::new()
        .prefix("writing-")
        .rand_bytes(24)
        .tempfile_in(&store.directory)?;
    private_file(pending.as_file())?;
    no_acl(pending.as_file())?;
    let id = pending
        .path()
        .file_name()
        .and_then(|v| v.to_str())
        .and_then(|v| v.strip_prefix("writing-"))
        .ok_or(Error::Unsafe)?
        .to_owned();
    let mut writer = BufWriter::new(pending.as_file_mut());
    let mut buffer = [b' '; HEADER];
    let (body, hash) = buffer.split_at_mut(HEADER - DIGEST);
    serde_json::to_writer(&mut &mut body[..], &measurement.summary).map_err(|_| Error::Limit)?;
    hash.copy_from_slice(&Sha256::digest(body));
    writer.write_all(&buffer)?;
    let mut digest = Sha256::new();
    digest.update(&buffer[..]);
    let mut total = (HEADER + DIGEST) as u64;
    let mut line = Vec::new();
    for (path, item) in measurement.tree {
        progress.check()?;
        line.clear();
        serde_json::to_writer(
            &mut line,
            &Record {
                raw: path.as_os_str().as_bytes().to_vec(),
                item,
            },
        )
        .map_err(|_| Error::Invalid)?;
        line.push(b'\n');
        total += line.len() as u64;
        if total > MAX_BYTES || line.len() as u64 > MAX_LINE {
            return Err(Error::Limit);
        }
        digest.update(&line);
        writer.write_all(&line)?;
    }
    writer.write_all(&digest.finalize())?;
    writer.flush()?;
    drop(writer);
    pending.as_file().sync_all()?;
    progress.check()?;
    scan::verify(&measurement.summary.folder, store)?;
    let destination = checked_path(store, &id)?;
    if private_file(pending.as_file())? != open_snapshot(pending.path())?.1 {
        return Err(Error::Changed);
    }
    progress.check()?;
    let file = pending
        .persist_noclobber(destination)
        .map_err(|e| Error::Io(e.error))?;
    Ok(Row {
        id,
        revision: private_file(&file)?,
        summary: Some(measurement.summary),
    })
}

pub(super) fn load(store: &Store, row: &Row, progress: &Progress) -> Result<Measurement> {
    let path = checked_path(store, &row.id)?;
    let (mut file, revision) = open_snapshot(&path)?;
    if revision != row.revision {
        return Err(Error::Changed);
    }
    let summary = header(&mut file, revision.size)?;
    if Some(&summary) != row.summary.as_ref() {
        return Err(Error::Changed);
    }
    use std::io::Seek;
    file.rewind()?;
    let mut reader = BufReader::new(file);
    let mut buffer = [0; HEADER];
    reader.read_exact(&mut buffer)?;
    let mut digest = Sha256::new();
    digest.update(&buffer[..]);
    let mut tree = Tree::new();
    let mut paths = 0;
    let mut unreadable = 0;
    let mut line = Vec::new();
    for _ in 0..summary.entries {
        progress.check()?;
        line.clear();
        reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)?;
        if line.len() as u64 > MAX_LINE || !line.ends_with(b"\n") {
            return Err(Error::Invalid);
        }
        digest.update(&line);
        let record: Record = serde_json::from_slice(&line).map_err(|_| Error::Invalid)?;
        let path = relative(&record.raw)?;
        paths += record.raw.len();
        if paths > MAX_PATH_BYTES {
            return Err(Error::Invalid);
        }
        unreadable += usize::from(record.item.is_none());
        if tree.insert(path.to_owned(), record.item).is_some() {
            return Err(Error::Invalid);
        }
    }
    let mut expected = [0; DIGEST];
    reader
        .read_exact(&mut expected)
        .map_err(|_| Error::Invalid)?;
    if digest.finalize()[..] != expected
        || reader.read(&mut [0])? != 0
        || summary.unreadable != unreadable
    {
        return Err(Error::Invalid);
    }
    if private_file(reader.get_ref())? != revision || open_snapshot(&path)?.1 != revision {
        return Err(Error::Changed);
    }
    Ok(Measurement { summary, tree })
}

pub(super) fn remove(store: &Store, row: &Row, progress: &Progress) -> Result<()> {
    let path = checked_path(store, &row.id)?;
    if open_snapshot(&path)?.1 != row.revision {
        return Err(Error::Changed);
    }
    progress.check()?;
    fs::remove_file(path)?;
    Ok(())
}
