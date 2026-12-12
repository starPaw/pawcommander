//! Dedicated macOS helper. Read a bounded buffer through system libarchive.
//! Only the requested format and in-process filters are registered. No extract,
//! disk, password, command, secondary volume or external filter callbacks.
use super::{
    Format, Match, Reply, Request, Stop, Target, MAX_ARCHIVE_BYTES, MAX_ENTRIES, MAX_OUTPUT,
    MAX_RESULTS,
};
use crate::{
    name_match::{normalize, Mask},
    preview::helper::{read_message, read_size, write_message},
    search::{
        content::{Scan, Scanner, MAX_FILE_BYTES},
        MAX_PATTERN_BYTES,
    },
};
use std::{
    collections::HashSet,
    ffi::{c_char, c_int, c_void, CStr},
    io::{self, Read},
    marker::PhantomData,
    mem::MaybeUninit,
    path::PathBuf,
    ptr::NonNull,
    time::Duration,
};

const MAX_PATH_METADATA: usize = 4 * 1024 * 1024;
const MAX_MATCH_METADATA: usize = 96 * 1024;
const MAX_RESIDENT: u64 = 224 * 1024 * 1024;
const EOF: c_int = 1;

#[link(name = "archive")]
unsafe extern "C" {
    fn archive_read_new() -> *mut c_void;
    fn archive_read_free(reader: *mut c_void) -> c_int;
    fn archive_read_support_format_zip_seekable(reader: *mut c_void) -> c_int;
    fn archive_read_support_format_7zip(reader: *mut c_void) -> c_int;
    fn archive_read_support_format_rar(reader: *mut c_void) -> c_int;
    fn archive_read_support_format_rar5(reader: *mut c_void) -> c_int;
    fn archive_read_support_format_tar(reader: *mut c_void) -> c_int;
    fn archive_read_support_filter_gzip(reader: *mut c_void) -> c_int;
    fn archive_read_support_filter_xz(reader: *mut c_void) -> c_int;
    fn archive_read_support_filter_bzip2(reader: *mut c_void) -> c_int;
    fn archive_read_open_memory(reader: *mut c_void, bytes: *const c_void, len: usize) -> c_int;
    fn archive_read_next_header(reader: *mut c_void, entry: *mut *mut c_void) -> c_int;
    fn archive_read_data_skip(reader: *mut c_void) -> c_int;
    fn archive_read_data(reader: *mut c_void, buffer: *mut c_void, count: usize) -> isize;
    fn archive_filter_count(reader: *mut c_void) -> c_int;
    fn archive_filter_bytes(reader: *mut c_void, index: c_int) -> i64;
    fn archive_entry_filetype(entry: *mut c_void) -> libc::mode_t;
    fn archive_entry_size_is_set(entry: *mut c_void) -> c_int;
    fn archive_entry_size(entry: *mut c_void) -> i64;
    fn archive_entry_is_encrypted(entry: *mut c_void) -> c_int;
    fn archive_entry_pathname_utf8(entry: *mut c_void) -> *const c_char;
    fn archive_entry_hardlink(entry: *mut c_void) -> *const c_char;
    fn archive_entry_symlink(entry: *mut c_void) -> *const c_char;
}

struct Reader<'a> {
    raw: NonNull<c_void>,
    _bytes: PhantomData<&'a [u8]>,
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        // SAFETY: Reader owns this unique allocation returned by archive_read_new.
        unsafe {
            archive_read_free(self.raw.as_ptr());
        }
    }
}

struct Header {
    path: Option<PathBuf>,
    size: u64,
    directory: bool,
    special: bool,
    encrypted: bool,
}

fn success(code: c_int) -> Result<(), Stop> {
    if code == 0 {
        Ok(())
    } else {
        Err(Stop::Corrupt)
    }
}

impl<'a> Reader<'a> {
    fn open(kind: Format, bytes: &'a [u8]) -> Result<Self, Stop> {
        if bytes.is_empty() || bytes.len() > MAX_ARCHIVE_BYTES {
            return Err(Stop::Corrupt);
        }
        // SAFETY: The returned handle is immediately placed under RAII ownership.
        let raw = NonNull::new(unsafe { archive_read_new() }).ok_or(Stop::Corrupt)?;
        let reader = Self {
            raw,
            _bytes: PhantomData,
        };
        let raw = raw.as_ptr();
        // SAFETY: The handle is live and initialized. The memory view stays valid
        // until Reader is dropped. A WARN for a fallback filter is not accepted.
        unsafe {
            match kind {
                Format::Zip => success(archive_read_support_format_zip_seekable(raw))?,
                Format::Seven => success(archive_read_support_format_7zip(raw))?,
                Format::Rar => {
                    success(archive_read_support_format_rar(raw))?;
                    success(archive_read_support_format_rar5(raw))?;
                }
                Format::Tar | Format::Gzip | Format::Bzip2 | Format::Xz => {
                    success(archive_read_support_format_tar(raw))?;
                    match kind {
                        Format::Gzip => success(archive_read_support_filter_gzip(raw))?,
                        Format::Bzip2 => success(archive_read_support_filter_bzip2(raw))?,
                        Format::Xz => success(archive_read_support_filter_xz(raw))?,
                        _ => (),
                    }
                }
            }
            success(archive_read_open_memory(
                raw,
                bytes.as_ptr().cast(),
                bytes.len(),
            ))?;
            if archive_filter_count(raw) > 2 {
                return Err(Stop::Corrupt);
            }
        }
        Ok(reader)
    }

    fn bounded(&self, limit: u64) -> Result<(), Stop> {
        // SAFETY: The registered filter chain is owned by this open reader.
        let bytes = unsafe { archive_filter_bytes(self.raw.as_ptr(), 0) };
        if bytes < 0 || bytes as u64 > limit + MAX_PATH_METADATA as u64 {
            return Err(Stop::ContentLimit);
        }
        Ok(())
    }

    fn next(&mut self) -> Result<Option<Header>, Stop> {
        let mut entry = std::ptr::null_mut();
        // SAFETY: entry is a valid out parameter. No returned pointer escapes
        // the interval between this header read and the next archive operation.
        unsafe {
            let code = archive_read_next_header(self.raw.as_ptr(), &mut entry);
            if code == EOF {
                return Ok(None);
            }
            success(code)?;
            if entry.is_null() {
                return Err(Stop::Corrupt);
            }
            let kind = archive_entry_filetype(entry);
            let directory = kind == libc::S_IFDIR;
            let special = !(directory || kind == libc::S_IFREG)
                || !archive_entry_hardlink(entry).is_null()
                || !archive_entry_symlink(entry).is_null();
            if !directory && !special && archive_entry_size_is_set(entry) == 0 {
                return Err(Stop::Corrupt);
            }
            let size = u64::try_from(archive_entry_size(entry)).map_err(|_| Stop::Corrupt)?;
            let name = archive_entry_pathname_utf8(entry);
            let path = if name.is_null() {
                None
            } else {
                crate::archive::member_path(CStr::from_ptr(name).to_bytes())
                    .ok()
                    .filter(|p| p.to_str().is_some())
            };
            let encrypted = archive_entry_is_encrypted(entry) != 0;
            Ok(Some(Header {
                path,
                size,
                directory,
                special,
                encrypted,
            }))
        }
    }

    fn skip(&mut self) -> Result<(), Stop> {
        // SAFETY: A successful header is current and the reader is exclusively held.
        success(unsafe { archive_read_data_skip(self.raw.as_ptr()) })
    }

    fn contents(&mut self, size: u64) -> Result<Vec<u8>, Stop> {
        if size > MAX_FILE_BYTES {
            return Err(Stop::ContentLimit);
        }
        let mut data = vec![0u8; size as usize + 1];
        let mut position = 0;
        loop {
            let chunk = &mut data[position..];
            // SAFETY: The live buffer slice size is passed verbatim. Check the
            // complete payload and its end before exposing even one text match.
            let n = unsafe {
                archive_read_data(self.raw.as_ptr(), chunk.as_mut_ptr().cast(), chunk.len())
            };
            let n = usize::try_from(n).map_err(|_| Stop::Corrupt)?;
            if n == 0 {
                break;
            }
            if n >= chunk.len() {
                return Err(Stop::Corrupt);
            }
            position += n;
        }
        if position != size as usize {
            return Err(Stop::Corrupt);
        }
        data.truncate(position);
        Ok(data)
    }
}

fn search(request: &Request, bytes: &[u8], report: &mut Reply) -> Result<(), Stop> {
    if request.query.is_empty()
        || request.query.len() > MAX_PATTERN_BYTES
        || !super::valid_prefix(&request.prefix)
        || request.entries > MAX_ENTRIES
        || request.expanded > MAX_OUTPUT
        || request.hits == 0
        || request.hits > MAX_RESULTS
    {
        return Err(Stop::Corrupt);
    }
    let mut reader = Reader::open(request.format, bytes)?;
    let needle = normalize(&request.query);
    let mask = needle.contains(['*', '?']).then(|| Mask::new(&needle));
    let mut scanner =
        Scanner::new(&request.query, request.target == Target::Regex).map_err(|_| Stop::Corrupt)?;
    let mut seen = HashSet::new();
    let mut paths = 0;
    let mut used = 0;
    let mut record = |results: &mut Vec<Match>, row: Match| -> Result<(), Stop> {
        used += serde_json::to_vec(&row).map_err(|_| Stop::Corrupt)?.len() + 1;
        if used > MAX_MATCH_METADATA {
            return Err(Stop::MatchLimit);
        }
        results.push(row);
        if results.len() == request.hits {
            return Err(Stop::MatchLimit);
        }
        Ok(())
    };
    loop {
        reader.bounded(request.expanded)?;
        if report.scanned >= request.entries {
            return Err(Stop::EntryLimit);
        }
        let Some(header) = reader.next()? else {
            break;
        };
        report.scanned += 1;
        if header.size > request.expanded - report.expanded {
            return Err(Stop::ContentLimit);
        }
        report.expanded += header.size;
        let Some(path) = header.path else {
            report.unsafe_paths += 1;
            reader.skip()?;
            continue;
        };
        paths += path.as_os_str().len();
        if paths > MAX_PATH_METADATA {
            return Err(Stop::MetadataLimit);
        }
        if path.as_os_str().is_empty() && header.directory {
            reader.skip()?;
            continue;
        }
        if path.as_os_str().is_empty() || !seen.insert(path.clone()) {
            report.unsafe_paths += 1;
            reader.skip()?;
            continue;
        }
        if !path.starts_with(&request.prefix) || path == request.prefix {
            reader.skip()?;
            continue;
        }
        let path = path
            .into_os_string()
            .into_string()
            .map_err(|_| Stop::Corrupt)?;
        if header.special {
            report.links += 1;
            reader.skip()?;
            continue;
        }
        if header.encrypted {
            report.encrypted += 1;
        }
        if request.target == Target::Name {
            let leaf = if needle.contains('/') {
                path.as_str()
            } else {
                path.rsplit('/').next().unwrap_or(&path)
            };
            let name = normalize(leaf);
            if mask.as_ref().map_or_else(
                || name.contains(needle.as_ref()),
                |pattern| pattern.matches(&name),
            ) {
                record(
                    &mut report.results,
                    Match {
                        path,
                        line: None,
                        excerpt: String::new(),
                    },
                )?;
            }
            reader.skip()?;
            continue;
        }
        if header.directory || header.encrypted {
            reader.skip()?;
            continue;
        }
        if header.size > MAX_FILE_BYTES {
            report.large += 1;
            reader.skip()?;
            continue;
        }
        let data = reader.contents(header.size)?;
        reader.bounded(request.expanded)?;
        let limit = request.hits - report.results.len();
        match scanner
            .scan_reader(data.as_slice(), limit, &|| false)
            .map_err(|_| Stop::Corrupt)?
        {
            Scan::Text {
                matches,
                long_lines,
            } => {
                report.long_lines += long_lines;
                for hit in matches {
                    record(
                        &mut report.results,
                        Match {
                            path: path.clone(),
                            line: Some(hit.line),
                            excerpt: hit.excerpt,
                        },
                    )?;
                }
            }
            Scan::Binary => report.binary += 1,
            Scan::TooLarge => report.large += 1,
            Scan::Unreadable => return Err(Stop::Corrupt),
        }
    }
    Ok(())
}

pub(super) fn scan(request: &Request, bytes: &[u8]) -> Reply {
    let mut report = Reply::default();
    report.stop = search(request, bytes, &mut report).err();
    report
}

fn within_budget() -> bool {
    let mut info = MaybeUninit::<libc::rusage_info_v0>::uninit();
    // SAFETY: This queries the current helper only. The flavor selects the
    // exact buffer layout passed to Darwin's proc_pid_rusage.
    let status = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V0,
            info.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return false;
    }
    // SAFETY: A successful call initialized all fields in the v0 layout.
    let info = unsafe { info.assume_init() };
    info.ri_phys_footprint <= MAX_RESIDENT && info.ri_resident_size <= MAX_RESIDENT
}

fn guard_process() -> io::Result<()> {
    // SAFETY: The helper is single-threaded here. Set UTF-8 conversion for
    // archive names before starting the process-local resource monitor.
    if unsafe { libc::setlocale(libc::LC_CTYPE, c"UTF-8".as_ptr()) }.is_null() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for (resource, limit) in [
        (libc::RLIMIT_CPU, 6),
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_FSIZE, 0),
    ] {
        let limits = libc::rlimit {
            rlim_cur: limit,
            rlim_max: limit,
        };
        // SAFETY: These limits affect the disposable child process only.
        if unsafe { libc::setrlimit(resource, &limits) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    if !within_budget() {
        return Err(io::ErrorKind::OutOfMemory.into());
    }
    std::thread::Builder::new()
        .name("archive-memory".into())
        .spawn(|| loop {
            std::thread::sleep(Duration::from_millis(25));
            if !within_budget() {
                std::process::exit(2);
            }
        })?;
    Ok(())
}

fn serve() -> io::Result<()> {
    guard_process()?;
    let mut input = io::stdin().lock();
    let request: Request = read_message(&mut input)?;
    let length = read_size(&mut input)?;
    if length > MAX_ARCHIVE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes)?;
    let result = scan(&request, &bytes);
    write_message(&mut io::stdout().lock(), &result)
}

pub(crate) fn run() -> i32 {
    if serve().is_ok() {
        0
    } else {
        1
    }
}
