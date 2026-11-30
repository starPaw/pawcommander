//! WebDAV browsing and verified downloads over HTTPS. Secrets remain in memory and
//! are passed to curl through stdin, never through process arguments.
mod download;
#[cfg(test)]
mod download_integration;
mod endpoint;
mod listing;
pub(crate) use download::download;
pub(crate) use endpoint::Endpoint;
use listing::parse_listing;
use std::{
    fmt,
    io::{Read, Write},
    process::{ChildStderr, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
const STATUS_MARKER: &[u8] = b"\nPAWCOMMANDER_WEBDAV_STATUS:";
const PROPFIND: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><d:propfind xmlns:d=\"DAV:\"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/></d:prop></d:propfind>";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) address: String,
    pub(crate) is_dir: bool,
    pub(crate) size: Option<u64>,
    pub(crate) etag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WebDavError {
    InvalidAddress,
    InvalidUser,
    InvalidPassword,
    Cancelled,
    StartFailed,
    Io,
    RequestFailed(Option<i32>),
    HttpStatus(u16),
    ResponseTooLarge,
    InvalidResponse,
    UnsafeHref,
    TooManyEntries,
    NotCollection,
    UnverifiedFile,
    VersionChanged,
    SizeMismatch,
    DestinationExists,
    LocalWrite,
    LocalFolderRequired,
    SavedWithCleanupWarning,
}

impl fmt::Display for WebDavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress => f.write_str(
                "Enter an HTTPS WebDAV collection address without credentials, query or fragment.",
            ),
            Self::InvalidUser => {
                f.write_str("Enter a username without a colon or control characters.")
            }
            Self::InvalidPassword => {
                f.write_str("The password contains unsupported control characters.")
            }
            Self::Cancelled => f.write_str("The WebDAV request was cancelled."),
            Self::StartFailed => f.write_str("Could not start the WebDAV connection worker."),
            Self::Io => f.write_str("Could not communicate with the WebDAV connection worker."),
            Self::RequestFailed(Some(60)) => {
                f.write_str("The WebDAV server certificate could not be verified.")
            }
            Self::RequestFailed(Some(28)) => f.write_str("The WebDAV request timed out."),
            Self::RequestFailed(_) => f.write_str("The WebDAV request failed."),
            Self::HttpStatus(status) => write!(f, "The WebDAV server returned HTTP {status}."),
            Self::ResponseTooLarge => {
                f.write_str("The WebDAV listing exceeds the supported response size.")
            }
            Self::InvalidResponse => f.write_str("The server returned an invalid WebDAV listing."),
            Self::UnsafeHref => {
                f.write_str("The listing contains an address outside the requested collection.")
            }
            Self::TooManyEntries => f.write_str("The WebDAV listing contains too many entries."),
            Self::UnverifiedFile => {
                f.write_str("The file needs a known size and a strong WebDAV version tag.")
            }
            Self::VersionChanged => f.write_str(
                "The server did not confirm the selected file version. Refresh the folder.",
            ),
            Self::SizeMismatch => f.write_str("The download size differs from the WebDAV listing."),
            Self::DestinationExists => f.write_str("A local item with this name already exists."),
            Self::LocalFolderRequired => {
                f.write_str("Select a local folder for the WebDAV download.")
            }
            Self::SavedWithCleanupWarning => {
                f.write_str("File saved. Could not remove the temporary download folder.")
            }
            Self::LocalWrite => f.write_str("Could not save the file in the local folder."),
            Self::NotCollection => {
                f.write_str("The WebDAV address does not identify a collection.")
            }
        }
    }
}
impl std::error::Error for WebDavError {}

/// Called on a worker. Closing the browser cancels and reaps the request process.
pub(crate) fn browse(
    endpoint: &Endpoint,
    password: &str,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<Entry>, WebDavError> {
    let mut command = curl_command();
    command.args([
        "--max-time",
        "30",
        "--max-filesize",
        "4194304",
        "--request",
        "PROPFIND",
        "--header",
        "Depth: 1",
        "--header",
        "Content-Type: application/xml; charset=utf-8",
        "--data-binary",
        PROPFIND,
        "--write-out",
        "\nPAWCOMMANDER_WEBDAV_STATUS:%{http_code}",
        "--url",
        endpoint.address(),
    ]);
    let mut body = request(command, endpoint, password, cancelled, |output, _, _| {
        read_bounded(output, MAX_BODY + STATUS_MARKER.len() + 3)
    })
    .map_err(|error| match error {
        WebDavError::RequestFailed(Some(63)) => WebDavError::ResponseTooLarge,
        other => other,
    })?;
    let suffix = STATUS_MARKER.len() + 3;
    if body.len() < suffix {
        return Err(WebDavError::InvalidResponse);
    }
    let start = body.len() - suffix;
    if &body[start..start + STATUS_MARKER.len()] != STATUS_MARKER {
        return Err(WebDavError::InvalidResponse);
    }
    let status = std::str::from_utf8(&body[start + STATUS_MARKER.len()..])
        .ok()
        .and_then(|code| code.parse().ok())
        .ok_or(WebDavError::InvalidResponse)?;
    body.truncate(start);
    if status != 207 {
        return Err(WebDavError::HttpStatus(status));
    }
    if cancelled() {
        return Err(WebDavError::Cancelled);
    }
    parse_listing(endpoint, &body, cancelled)
}

fn curl_command() -> Command {
    let mut command = Command::new("/usr/bin/curl");
    command
        .args([
            "--disable",
            "--globoff",
            "--config",
            "-",
            "--silent",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "10",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// The reader must drain stdout or return an error. A rejected response stops curl
/// immediately, even if the server is still sending or has stalled.
fn request<T: Send + 'static>(
    mut command: Command,
    endpoint: &Endpoint,
    password: &str,
    cancelled: &impl Fn() -> bool,
    read: impl FnOnce(ChildStdout, Option<ChildStderr>, &AtomicBool) -> Result<T, WebDavError>
        + Send
        + 'static,
) -> Result<T, WebDavError> {
    if cancelled() {
        return Err(WebDavError::Cancelled);
    }
    if password.chars().any(char::is_control) {
        return Err(WebDavError::InvalidPassword);
    }
    let mut config = Zeroizing::new(String::from("user = \""));
    for ch in endpoint
        .user
        .chars()
        .chain(std::iter::once(':'))
        .chain(password.chars())
    {
        if matches!(ch, '\\' | '"') {
            config.push('\\');
        }
        config.push(ch);
    }
    config.push_str("\"\n");
    let mut child = command.spawn().map_err(|_| WebDavError::StartFailed)?;
    let result = (|| {
        child
            .stdin
            .take()
            .ok_or(WebDavError::Io)?
            .write_all(config.as_bytes())
            .map_err(|_| WebDavError::Io)?;
        drop(config);
        let stdout = child.stdout.take().ok_or(WebDavError::Io)?;
        let headers = child.stderr.take();
        let rejected = Arc::new(AtomicBool::new(false));
        let flag = rejected.clone();
        let reader = thread::Builder::new()
            .name("webdav-response".into())
            .spawn(move || {
                let result = read(stdout, headers, &flag);
                // A TLS or connection failure also produces EOF with no response.
                // Let curl report its precise exit code in that case.
                if matches!(&result, Err(error) if *error != WebDavError::Io) {
                    flag.store(true, Ordering::Release);
                }
                result
            })
            .map_err(|_| WebDavError::StartFailed)?;
        let outcome = loop {
            if cancelled() {
                break Err(WebDavError::Cancelled);
            }
            if rejected.load(Ordering::Acquire) {
                break Ok(None);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(Some(status)),
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break Err(WebDavError::Io),
            }
        };
        if !matches!(&outcome, Ok(Some(_))) {
            let _ = child.kill();
        }
        let result = reader.join().map_err(|_| WebDavError::Io)?;
        let status = outcome?;
        if let Some(status) = status
            && !status.success()
            && !rejected.load(Ordering::Acquire)
        {
            return Err(WebDavError::RequestFailed(status.code()));
        }
        result
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
}

fn read_bounded(mut input: impl Read, limit: usize) -> Result<Vec<u8>, WebDavError> {
    let mut body = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let count = input.read(&mut chunk).map_err(|_| WebDavError::Io)?;
        if count == 0 {
            return Ok(body);
        }
        if count > limit.saturating_sub(body.len()) {
            return Err(WebDavError::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk[..count]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> Endpoint {
        Endpoint::parse("https://example.test/dav/user/", "test").unwrap()
    }

    #[test]
    fn bounded_response_refuses_extra_bytes() {
        assert_eq!(
            read_bounded(&b"12345"[..], 4),
            Err(WebDavError::ResponseTooLarge)
        );
        assert_eq!(read_bounded(&b"1234"[..], 4).unwrap(), b"1234");
    }

    #[test]
    fn cancellation_and_invalid_secret_do_not_start_network() {
        assert_eq!(
            browse(&endpoint(), "pw", &|| true),
            Err(WebDavError::Cancelled)
        );
        assert_eq!(
            browse(&endpoint(), "pw\n", &|| false),
            Err(WebDavError::InvalidPassword)
        );
    }

    /// Disposable HTTPS fixture only. Credentials are never written to test output.
    #[test]
    #[ignore = "requires disposable HTTPS WebDAV fixture"]
    fn disposable_https_browse() {
        let url = std::env::var("PAWCOMMANDER_TEST_WEBDAV_URL").expect("fixture URL");
        let user = std::env::var("PAWCOMMANDER_TEST_WEBDAV_USER").expect("fixture user");
        let password = Zeroizing::new(
            std::env::var("PAWCOMMANDER_TEST_WEBDAV_PASSWORD").expect("fixture password"),
        );
        let endpoint = Endpoint::parse(&url, &user).unwrap();
        let entries = browse(&endpoint, &password, &|| false).unwrap();
        assert!(entries
            .iter()
            .any(|entry| entry.name == "hello.txt" && !entry.is_dir));
        assert!(entries.iter().any(|entry| entry.name == "space name.txt"));
        let sub = entries
            .iter()
            .find(|entry| entry.name == "subfolder" && entry.is_dir)
            .unwrap();
        let children = browse(&endpoint.child(sub).unwrap(), &password, &|| false).unwrap();
        assert!(children.iter().any(|entry| entry.name == "nested.txt"));
        assert_eq!(
            browse(&endpoint, "incorrect-disposable-password", &|| false),
            Err(WebDavError::HttpStatus(401))
        );
    }
}
