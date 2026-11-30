//! Conditional GET and exclusive publication of one complete local file.
use super::{curl_command, read_bounded, request, Endpoint, Entry, WebDavError};
use crate::file_error::SmbTransferRole;
use crate::vfs::{with_open_file_staging, FILE_STAGING_PAYLOAD};
use rustix::fs::{
    fstat, open, openat, renameat_with, stat, statat, AtFlags, Mode, OFlags, RenameFlags,
};
use rustix::io::Errno;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

fn strong_etag(value: &str) -> bool {
    // One opaque, quoted entity tag. This excludes weak tags, wildcard and tag
    // lists, and prevents characters that could introduce another request header.
    let Some(tag) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    tag.bytes()
        .all(|b| b == b'!' || (b'#'..=b'~').contains(&b) || b >= 0x80)
}

pub(crate) fn download(
    endpoint: &Endpoint,
    password: &str,
    entry: &Entry,
    destination: &Path,
    cancelled: &impl Fn() -> bool,
) -> Result<(), WebDavError> {
    if cancelled() {
        return Err(WebDavError::Cancelled);
    }
    let (url, name) = endpoint.resolve_href(&entry.address)?;
    if name.as_deref() != Some(entry.name.as_str()) {
        return Err(WebDavError::UnsafeHref);
    }
    let etag = entry
        .etag
        .as_deref()
        .filter(|v| strong_etag(v))
        .ok_or(WebDavError::UnverifiedFile)?;
    let size = entry
        .size
        .filter(|_| !entry.is_dir)
        .ok_or(WebDavError::UnverifiedFile)?;
    let mut command = curl_command();
    command
        .args([
            "--dump-header",
            "/dev/stderr",
            "--suppress-connect-headers",
            "--speed-limit",
            "1",
            "--speed-time",
            "30",
            "--header",
            "Accept-Encoding: identity",
            "--header",
            &format!("If-Match: {etag}"),
            "--url",
            url.as_str(),
        ])
        .stderr(Stdio::piped());
    let tag = etag.to_owned();
    save_new(destination, size, cancelled, |mut file| {
        request(
            command,
            endpoint,
            password,
            cancelled,
            move |body, headers, rejected| {
                let mut headers = BufReader::new(headers.ok_or(WebDavError::Io)?);
                verify_headers(&mut headers, &tag, size)?;
                receive_body(BufReader::new(body), headers, size, &mut file, rejected)?;
                Ok(file)
            },
        )
    })
}

fn save_new(
    destination: &Path,
    size: u64,
    cancelled: &impl Fn() -> bool,
    receive: impl FnOnce(File) -> Result<File, WebDavError>,
) -> Result<(), WebDavError> {
    let parent_path = destination.parent().ok_or(WebDavError::LocalWrite)?;
    let target_name = destination.file_name().ok_or(WebDavError::LocalWrite)?;
    let local_only =
        |path: &Path| match crate::smb::check_transfer_mount(path, SmbTransferRole::Destination) {
            Ok(None) => Ok(()),
            _ => Err(WebDavError::LocalFolderRequired),
        };
    local_only(parent_path)?;
    let resolved = fs::canonicalize(parent_path).map_err(|_| WebDavError::LocalWrite)?;
    if resolved != parent_path {
        local_only(&resolved)?;
    }
    let directory = open(
        &resolved,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|_| WebDavError::LocalWrite)?;
    let volume = rustix::fs::fstatfs(&directory).map_err(|_| WebDavError::LocalWrite)?;
    if volume.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(WebDavError::LocalFolderRequired);
    }
    let held = fstat(&directory).map_err(|_| WebDavError::LocalWrite)?;
    let verify_parent = || {
        let current = stat(parent_path).map_err(|_| WebDavError::LocalWrite)?;
        if (current.st_dev, current.st_ino) != (held.st_dev, held.st_ino) {
            return Err(WebDavError::LocalWrite);
        }
        Ok(())
    };
    verify_parent()?;
    match statat(&directory, target_name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Err(WebDavError::DestinationExists),
        Err(Errno::NOENT) => (),
        Err(_) => return Err(WebDavError::LocalWrite),
    }

    let publish = |stage: &File| {
        let file = openat(
            stage,
            FILE_STAGING_PAYLOAD,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map(File::from)
        .map_err(|_| WebDavError::LocalWrite)?;
        let file = receive(file)?;
        file.sync_all().map_err(|_| WebDavError::LocalWrite)?;
        verify_parent()?;
        let written = fstat(&file).map_err(|_| WebDavError::LocalWrite)?;
        let named = statat(stage, FILE_STAGING_PAYLOAD, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| WebDavError::LocalWrite)?;
        if (written.st_dev, written.st_ino) != (named.st_dev, named.st_ino)
            || u64::try_from(written.st_size).ok() != Some(size)
        {
            return Err(WebDavError::LocalWrite);
        }
        if cancelled() {
            return Err(WebDavError::Cancelled);
        }
        renameat_with(
            stage,
            FILE_STAGING_PAYLOAD,
            &directory,
            target_name,
            RenameFlags::NOREPLACE,
        )
        .map_err(|errno| {
            if errno == Errno::EXIST {
                WebDavError::DestinationExists
            } else {
                WebDavError::LocalWrite
            }
        })
    };
    let mut result = None;
    let cleanup = with_open_file_staging(destination, None, &directory, |_, stage, _| {
        result = Some(publish(stage));
        Ok(())
    });
    match (result, cleanup) {
        (Some(result), Ok(())) => result,
        (Some(Ok(())), Err(_)) => Err(WebDavError::SavedWithCleanupWarning),
        _ => Err(WebDavError::LocalWrite),
    }
}

// --dump-header keeps metadata (including any trailers) out of the payload.
// Bound the complete sequence of interim and final response headers.
fn verify_headers(input: impl BufRead, etag: &str, size: u64) -> Result<(), WebDavError> {
    let mut headers = input.take(128 * 1024);
    let mut line = Vec::new();
    loop {
        header_line(&mut headers, &mut line)?;
        let mut fields = line.split(|b| *b == b' ');
        if !fields.next().is_some_and(|s| s.starts_with(b"HTTP/")) {
            return Err(WebDavError::UnverifiedFile);
        }
        let status = fields
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or(WebDavError::UnverifiedFile)?;
        if status == 412 {
            return Err(WebDavError::VersionChanged);
        }
        if status != 200 && !(100..200).contains(&status) {
            return Err(WebDavError::HttpStatus(status));
        }
        let mut matched = false;
        loop {
            header_line(&mut headers, &mut line)?;
            if line.is_empty() {
                break;
            }
            if status != 200 {
                continue;
            }
            let (name, value) = line.split_at(
                line.iter()
                    .position(|b| *b == b':')
                    .ok_or(WebDavError::UnverifiedFile)?,
            );
            if name.is_empty() || name.iter().any(|b| !b.is_ascii_graphic()) {
                return Err(WebDavError::UnverifiedFile);
            }
            let value = value[1..].trim_ascii();
            if name.eq_ignore_ascii_case(b"etag") {
                if matched || value != etag.as_bytes() {
                    return Err(WebDavError::VersionChanged);
                }
                matched = true;
            } else if name.eq_ignore_ascii_case(b"content-length") {
                if std::str::from_utf8(value)
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                    != Some(size)
                {
                    return Err(WebDavError::SizeMismatch);
                }
            } else if name.eq_ignore_ascii_case(b"content-range")
                || (name.eq_ignore_ascii_case(b"content-encoding")
                    && !value.eq_ignore_ascii_case(b"identity"))
            {
                return Err(WebDavError::UnverifiedFile);
            }
        }
        if status == 200 {
            if !matched {
                return Err(WebDavError::VersionChanged);
            }
            return Ok(());
        }
    }
}

// After a chunked body curl can still write HTTP trailers to its header pipe.
// Drain both pipes concurrently: either can fill before the other reaches EOF.
fn receive_body(
    body: impl BufRead,
    headers: impl BufRead + Send,
    size: u64,
    file: impl Write,
    rejected: &AtomicBool,
) -> Result<(), WebDavError> {
    thread::scope(|scope| {
        let trailers = thread::Builder::new()
            .name("webdav-trailers".into())
            .spawn_scoped(scope, move || {
                let result = read_bounded(headers, 128 * 1024)
                    .map_err(|error| match error {
                        WebDavError::ResponseTooLarge => WebDavError::UnverifiedFile,
                        other => other,
                    })
                    .and_then(|bytes| {
                        for line in bytes.split(|b| *b == b'\n') {
                            let name = line.split(|b| *b == b':').next().unwrap_or_default();
                            if name.eq_ignore_ascii_case(b"etag")
                                || name.eq_ignore_ascii_case(b"content-length")
                                || name.eq_ignore_ascii_case(b"content-range")
                                || name.eq_ignore_ascii_case(b"content-encoding")
                            {
                                return Err(WebDavError::UnverifiedFile);
                            }
                        }
                        Ok(())
                    });
                if result.is_err() {
                    rejected.store(true, Ordering::Release);
                }
                result
            })
            .map_err(|_| WebDavError::StartFailed)?;
        let copied = copy_body(body, size, file);
        if copied.is_err() {
            rejected.store(true, Ordering::Release);
        }
        trailers.join().map_err(|_| WebDavError::Io)??;
        copied
    })
}

fn copy_body(mut input: impl BufRead, size: u64, mut file: impl Write) -> Result<(), WebDavError> {
    let mut remaining = size;
    loop {
        let bytes = input.fill_buf().map_err(|_| WebDavError::Io)?;
        if bytes.is_empty() {
            return if remaining == 0 {
                Ok(())
            } else {
                Err(WebDavError::SizeMismatch)
            };
        }
        let count = bytes.len();
        remaining = remaining
            .checked_sub(count as u64)
            .ok_or(WebDavError::SizeMismatch)?;
        file.write_all(bytes).map_err(|_| WebDavError::LocalWrite)?;
        input.consume(count);
    }
}

fn header_line(
    headers: &mut std::io::Take<impl BufRead>,
    line: &mut Vec<u8>,
) -> Result<(), WebDavError> {
    line.clear();
    headers
        .read_until(b'\n', line)
        .map_err(|_| WebDavError::Io)?;
    if line.last() != Some(&b'\n') {
        // Without any response, let curl report a connection or TLS error.
        return Err(if headers.limit() == 0 {
            WebDavError::UnverifiedFile
        } else {
            WebDavError::Io
        });
    }
    line.pop();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn conditional_get_requires_one_strong_etag_and_a_scoped_file() {
        for tag in ["*", "W/\"v\"", "v", "\"a\", \"b\"", "\"a\r\nb\"", "\"a b\""] {
            assert!(!strong_etag(tag));
        }
        for tag in ["\"\"", "\"nextcloud-file-v1\"", "\"a,bc\\=42\""] {
            assert!(strong_etag(tag));
        }
        let endpoint = Endpoint::parse("https://example.test/dav/", "user").unwrap();
        let mut entry = Entry {
            name: "file".into(),
            address: "/dav/file".into(),
            is_dir: false,
            size: None,
            etag: Some("\"v\"".into()),
        };
        let path = Path::new("/unused/file");
        let check = |entry| download(&endpoint, "", entry, path, &|| false);
        assert_eq!(check(&entry), Err(WebDavError::UnverifiedFile));
        entry.size = Some(0);
        entry.address = "https://outside.test/file".into();
        assert_eq!(
            download(&endpoint, "", &entry, path, &|| false),
            Err(WebDavError::UnsafeHref)
        );
    }

    #[test]
    fn response_must_confirm_the_version_and_complete_representation() {
        let validate = |headers: &[u8]| verify_headers(headers, "\"v1\"", 3);
        validate(b"HTTP/1.1 103 Early Hints\r\nLink: ...\r\n\r\nHTTP/2 200\r\netag: \"v1\"\r\nContent-Length: 3\r\n\r\n").unwrap();
        for header in [
            "",
            "ETag: W/\"v1\"\r\n",
            "ETag: \"v2\"\r\n",
            "ETag: \"v1\"\r\nETag: \"v1\"\r\n",
        ] {
            assert_eq!(
                validate(format!("HTTP/1.1 200 OK\r\n{header}\r\n").as_bytes()),
                Err(WebDavError::VersionChanged)
            );
        }
        for (extra, error) in [
            ("Content-Length: 2", WebDavError::SizeMismatch),
            ("Content-Range: bytes 0-2/5", WebDavError::UnverifiedFile),
            ("Content-Encoding: gzip", WebDavError::UnverifiedFile),
            (" Tag: second", WebDavError::UnverifiedFile),
        ] {
            assert_eq!(
                validate(format!("HTTP/1.1 200 OK\r\nETag: \"v1\"\r\n{extra}\r\n\r\n").as_bytes()),
                Err(error)
            );
        }
        assert_eq!(
            validate(b"HTTP/1.1 206 Partial Content\r\n"),
            Err(WebDavError::HttpStatus(206))
        );
        let oversized = ["HTTP/1.1 200 OK\r\nX: ", &"a".repeat(129 * 1024)].concat();
        assert_eq!(
            validate(oversized.as_bytes()),
            Err(WebDavError::UnverifiedFile)
        );
    }

    #[test]
    fn body_length_is_checked_without_interpreting_binary_content() {
        let bytes = b"\x00\xff\r\nHTTP/1.1 404";
        let mut out = Vec::new();
        copy_body(&bytes[..], bytes.len() as u64, &mut out).unwrap();
        assert_eq!(out, bytes);
        for size in [1, 300] {
            let mut out = Vec::new();
            assert_eq!(
                copy_body(&bytes[..], size, &mut out),
                Err(WebDavError::SizeMismatch)
            );
            assert!(out.len() as u64 <= size);
        }
        copy_body(&b""[..], 0, Vec::new()).unwrap();
    }

    #[test]
    fn chunked_trailers_are_separate_from_the_saved_file() {
        let mut out = Vec::new();
        let rejected = AtomicBool::new(false);
        receive_body(
            &b"abc"[..],
            &b"Digest: crc=123\r\n"[..],
            3,
            &mut out,
            &rejected,
        )
        .unwrap();
        assert_eq!(out, b"abc");
        assert!(!rejected.load(Ordering::Relaxed));
        assert_eq!(
            receive_body(
                &b"abc"[..],
                &b"ETag: \"another\"\r\n"[..],
                3,
                Vec::new(),
                &rejected
            ),
            Err(WebDavError::UnverifiedFile)
        );
    }

    #[test]
    fn publication_preserves_a_late_conflict_and_cleans_cancelled_or_failed_downloads() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("file");
        let stopped = Cell::new(false);
        let received = |mut file: File| {
            file.write_all(b"new").unwrap();
            Ok(file)
        };
        let transfer = save_new(&target, 3, &|| false, |file| {
            fs::write(&target, b"existing").unwrap();
            received(file)
        });
        assert_eq!(transfer, Err(WebDavError::DestinationExists));
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);

        let second = root.path().join("second");
        let cancelled = save_new(&second, 3, &|| stopped.get(), |file| {
            stopped.set(true);
            received(file)
        });
        assert_eq!(cancelled, Err(WebDavError::Cancelled));
        let failed = save_new(&second, 3, &|| false, |mut file| {
            file.write_all(b"x").unwrap();
            Err(WebDavError::SizeMismatch)
        });
        assert_eq!(failed, Err(WebDavError::SizeMismatch));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn replaced_destination_folder_is_left_untouched_and_original_stage_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        let moved = root.path().join("moved");
        fs::create_dir(&folder).unwrap();
        let result = save_new(&folder.join("file"), 0, &|| false, |file| {
            fs::rename(&folder, &moved).unwrap();
            fs::create_dir(&folder).unwrap();
            Ok(file)
        });
        assert_eq!(result, Err(WebDavError::LocalWrite));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
    }
}
