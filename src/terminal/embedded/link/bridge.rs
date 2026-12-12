use super::{Shared, Status};
use eframe::egui;
use std::ffi::{CString, OsString};
use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const MAX_FRAME: usize = 8192;

// PTY worker only. Both ends are nonblocking and close-on-exec. Once zsh
// acknowledges the connection, remove the directory and all channel names.
pub(in crate::terminal::embedded) struct Bridge {
    shared: Shared,
    setup: Option<tempfile::TempDir>,
    setup_deadline: Instant,
    requests: File,
    replies: File,
    generation: u64,
    outgoing: Vec<u8>,
    incoming: Vec<u8>,
    disconnected: bool,
}

fn channel(path: &Path) -> io::Result<File> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: name is a live NUL-terminated path in our private directory.
    if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
}

impl Bridge {
    pub(in crate::terminal::embedded) fn install(
        command: &mut Command,
        shared: Shared,
    ) -> io::Result<Self> {
        let setup = tempfile::Builder::new()
            .prefix("paw-zsh-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let root = setup.path();
        if !root.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let requests = channel(&root.join("in"))?;
        let replies = channel(&root.join("out"))?;
        std::fs::write(root.join(".zshrc"), include_bytes!("linked.zsh"))?;
        command
            .env("ZDOTDIR", root)
            .env_remove("HISTFILE")
            .env_remove("FPATH")
            .env_remove("CDPATH");
        Ok(Self {
            shared,
            setup: Some(setup),
            setup_deadline: Instant::now() + Duration::from_secs(8),
            requests,
            replies,
            generation: 0,
            outgoing: Vec::new(),
            incoming: Vec::new(),
            disconnected: false,
        })
    }

    pub(in crate::terminal::embedded) fn poll(&mut self, ctx: &egui::Context) {
        if self.disconnected {
            return;
        }
        if self.exchange(ctx).is_err()
            || (self.setup.is_some() && Instant::now() > self.setup_deadline)
        {
            // A bad side channel must never tear down a working shell.
            self.disconnected = true;
            self.shared.lock().unwrap().disconnected = true;
            ctx.request_repaint();
        }
    }

    fn exchange(&mut self, ctx: &egui::Context) -> io::Result<()> {
        if self.outgoing.is_empty() {
            let wire = self.shared.lock().unwrap();
            if wire.generation != self.generation {
                self.generation = wire.generation;
                self.outgoing = format!("{}:", self.generation).into_bytes();
                if let Some(path) = &wire.request {
                    let bytes = path.as_os_str().as_bytes();
                    if !path.is_absolute() || bytes.contains(&0) || bytes.len() + 32 > MAX_FRAME {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                    self.outgoing.extend_from_slice(bytes);
                }
                self.outgoing.push(0);
            }
        }
        if !self.outgoing.is_empty() {
            match self.requests.write(&self.outgoing) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(sent) => {
                    self.outgoing.drain(..sent);
                }
                Err(error) if transient(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let mut bytes = [0; MAX_FRAME];
        let count = match self.replies.read(&mut bytes) {
            Ok(count) => count,
            Err(error) if transient(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        for byte in &bytes[..count] {
            if *byte != 0 {
                if self.incoming.len() >= MAX_FRAME {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.incoming.push(*byte);
                continue;
            }
            let (generation, status, path) =
                decode(&self.incoming).ok_or(io::ErrorKind::InvalidData)?;
            self.incoming.clear();
            self.setup.take();
            let mut wire = self.shared.lock().unwrap();
            if wire.generation == generation {
                wire.reply = Some((status, path));
                drop(wire);
                ctx.request_repaint();
            }
        }
        Ok(())
    }
}

fn transient(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn decode(frame: &[u8]) -> Option<(u64, Status, PathBuf)> {
    let mut parts = frame.splitn(3, |byte| *byte == b':');
    let status = match parts.next()? {
        b"ok" => Status::Ready,
        b"wait" => Status::Waiting,
        b"fail" => Status::Failed,
        _ => return None,
    };
    let generation = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    let path = PathBuf::from(OsString::from_vec(parts.next()?.to_vec()));
    path.is_absolute().then_some((generation, status, path))
}

#[cfg(test)]
#[test]
fn accepts_only_local_absolute_status_records_and_keeps_native_names() {
    assert_eq!(
        decode(b"ok:42:/a:\n\xff").unwrap().2.as_os_str().as_bytes(),
        b"/a:\n\xff"
    );
    assert!(decode(b"ok:8:relative").is_none());
    assert!(decode(b"ok:8:ssh://host").is_none());
    assert!(decode(b"ok:x:/tmp").is_none());
    assert!(decode(b"cmd:8:/tmp").is_none());
}
