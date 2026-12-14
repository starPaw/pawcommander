//! A bounded, read-only view of the tail of a local or SFTP file.
//! Only the worker touches the filesystem. An unchanged file costs one
//! metadata lookup and at most one short overlap read per poll.
use crate::{
    operations::{Cancellation, TransferError},
    vfs::{self, Location},
};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

pub(crate) const MAX_BYTES: usize = 256 * 1024;
const MAX_ROWS: usize = 3000;
const OVERLAP: usize = 128;

#[derive(Clone, Default)]
pub(crate) struct Cursor {
    identity: Option<(u64, u64)>,
    offset: u64,
    overlap: Vec<u8>,
}
pub(crate) struct Update {
    next: Cursor,
    reset: bool,
    skipped: bool,
    bytes: Vec<u8>,
}

pub(crate) fn read(
    path: &Location,
    previous: &Cursor,
    cancel: &Cancellation,
) -> Result<Update, TransferError> {
    cancel.check()?;
    match path {
        Location::Local(file) => {
            let mut reader = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(file)?;
            let info = reader.metadata()?;
            if !info.is_file() {
                return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput).into());
            }
            portion(
                &mut reader,
                info.len(),
                Some((info.dev(), info.ino())),
                previous,
                cancel,
            )
        }
        Location::Sftp { .. } => {
            let (mut reader, size) = vfs::open_log_stream(path, cancel)?;
            portion(&mut reader, size, None, previous, cancel)
        }
        Location::Archive { .. } => {
            Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
        }
    }
}

fn read_at(
    reader: &mut (impl Read + Seek),
    offset: u64,
    count: usize,
    cancel: &Cancellation,
) -> Result<Vec<u8>, TransferError> {
    cancel.check()?;
    if count == 0 {
        return Ok(Vec::new());
    }
    reader.seek(SeekFrom::Start(offset))?;
    let bytes = cancel.read_up_to(reader, count)?;
    if bytes.len() != count {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
    }
    Ok(bytes)
}

fn portion(
    reader: &mut (impl Read + Seek),
    length: u64,
    identity: Option<(u64, u64)>,
    old: &Cursor,
    cancel: &Cancellation,
) -> Result<Update, TransferError> {
    let mut reset = old.offset > length || (old.identity.is_some() && old.identity != identity);
    let from = if reset { 0 } else { old.offset };
    let floor = length.saturating_sub(MAX_BYTES as u64);
    let start = from.max(floor);
    let mut skipped = from < start;
    let mut bytes = read_at(reader, start, (length - start) as usize, cancel)?;
    // Read the boundary last. If copytruncate ran while we were reading the
    // append, the new bytes must not be joined to the previous log.
    if !reset && !skipped && !old.overlap.is_empty() {
        let offset = old.offset - old.overlap.len() as u64;
        if read_at(reader, offset, old.overlap.len(), cancel)? != old.overlap {
            reset = true;
            skipped = floor > 0;
            bytes = read_at(reader, floor, (length - floor) as usize, cancel)?;
        }
    }
    let mut overlap = Vec::with_capacity(OVERLAP * 2);
    if !reset && !skipped && bytes.len() < OVERLAP {
        overlap.extend_from_slice(&old.overlap);
    }
    overlap.extend_from_slice(&bytes[bytes.len().saturating_sub(OVERLAP)..]);
    overlap.drain(..overlap.len().saturating_sub(OVERLAP));
    Ok(Update {
        next: Cursor {
            identity,
            offset: length,
            overlap,
        },
        reset,
        skipped,
        bytes,
    })
}

#[derive(Default)]
pub(crate) struct Tail {
    pub(crate) cursor: Cursor,
    bytes: Vec<u8>,
    pub(crate) rotations: usize,
    pub(crate) limited: bool,
}
impl Tail {
    pub(crate) fn add(&mut self, update: Update) -> bool {
        self.cursor = update.next;
        if update.reset || update.skipped {
            self.bytes.clear();
            self.limited = update.skipped;
            self.rotations += usize::from(update.reset);
        } else if update.bytes.is_empty() {
            return false;
        }
        self.bytes.extend_from_slice(&update.bytes);
        let floor = self.bytes.len().saturating_sub(MAX_BYTES);
        let mut count = usize::from(!self.bytes.ends_with(b"\n"));
        let mut first = floor;
        for i in (floor..self.bytes.len()).rev() {
            if self.bytes[i] == b'\n' {
                count += 1;
                if count > MAX_ROWS {
                    first = i + 1;
                    break;
                }
            }
        }
        if first > 0 {
            self.limited = true;
            self.bytes.drain(..first);
        }
        true
    }
    pub(crate) fn lines(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.bytes)
            .lines()
            .map(|line| {
                line.chars()
                    .map(|c| {
                        if c.is_control() && c != '\t' {
                            '�'
                        } else {
                            c
                        }
                    })
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor as Bytes;
    fn feed(tail: &mut Tail, raw: &[u8], inode: Option<u64>) -> bool {
        tail.add(
            portion(
                &mut Bytes::new(raw),
                raw.len() as u64,
                inode.map(|id| (1, id)),
                &tail.cursor,
                &Cancellation::default(),
            )
            .unwrap(),
        )
    }
    #[test]
    fn split_utf8_and_unterminated_lines_are_rejoined_after_append() {
        let mut tail = Tail::default();
        let complete = "A\r\nя".as_bytes();
        assert!(feed(&mut tail, &complete[..complete.len() - 1], None));
        assert!(feed(&mut tail, complete, None));
        assert_eq!(tail.lines(), ["A", "я"]);
        assert!(feed(&mut tail, "A\r\nя!\n".as_bytes(), None));
        assert!(!feed(&mut tail, "A\r\nя!\n".as_bytes(), None));
        assert_eq!(tail.lines(), ["A", "я!"]);
        assert_eq!(tail.rotations, 0);
    }
    #[test]
    fn truncation_inode_replacement_and_remote_overlap_reset_the_cursor() {
        let mut tail = Tail::default();
        feed(&mut tail, b"original\n", Some(1));
        feed(&mut tail, b"original\nnext\n", Some(2));
        assert_eq!(tail.rotations, 1);
        feed(&mut tail, b"X", Some(2));
        assert_eq!(tail.lines(), ["X"]);
        assert_eq!(tail.rotations, 2);
        let mut remote = Tail::default();
        feed(&mut remote, b"one\n", None);
        feed(&mut remote, b"two\nthree", None);
        assert_eq!(remote.lines(), ["two", "three"]);
        assert_eq!(remote.rotations, 1);
    }
    #[test]
    fn copytruncate_while_reading_an_append_does_not_splice_two_logs() {
        struct ReplaceOnAppend(Bytes<Vec<u8>>);
        impl Seek for ReplaceOnAppend {
            fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
                self.0.seek(pos)
            }
        }
        impl Read for ReplaceOnAppend {
            fn read(&mut self, target: &mut [u8]) -> std::io::Result<usize> {
                if self.0.position() == 4 {
                    self.0.get_mut()[..4].copy_from_slice(b"new\n");
                }
                self.0.read(target)
            }
        }
        let mut tail = Tail::default();
        feed(&mut tail, b"old\n", Some(11));
        let input = [b"old\n".to_vec(), vec![b'x'; OVERLAP + 1]].concat();
        let size = input.len() as u64;
        let mut reader = ReplaceOnAppend(Bytes::new(input));
        let update = portion(
            &mut reader,
            size,
            Some((1, 11)),
            &tail.cursor,
            &Cancellation::default(),
        )
        .unwrap();
        assert!(tail.add(update));
        assert_eq!(tail.rotations, 1);
        assert_eq!(tail.lines()[0], "new");
        assert_eq!(&tail.bytes, reader.0.get_ref());
    }

    #[test]
    fn stop_during_a_large_log_read_skips_remaining_chunks_and_publication() {
        let mut input = Bytes::new(vec![b'x'; MAX_BYTES]);
        let mut checks = 0;
        let cancel = Cancellation::at_checkpoint(move || {
            checks += 1;
            checks >= 3
        });
        let result = portion(
            &mut input,
            MAX_BYTES as u64,
            None,
            &Cursor::default(),
            &cancel,
        );
        assert!(matches!(result, Err(TransferError::Cancelled)));
        assert!(input.position() > 0 && input.position() < MAX_BYTES as u64);
    }

    #[test]
    fn huge_file_and_long_pause_are_bounded_by_bytes_and_lines() {
        let mut tail = Tail::default();
        let mut full = b"first\n".to_vec();
        feed(&mut tail, &full, None);
        full.extend(vec![b'x'; MAX_BYTES + 1]);
        feed(&mut tail, &full, None);
        assert!(tail.limited);
        assert_eq!(tail.bytes.len(), MAX_BYTES);
        full.extend("E\n".repeat(MAX_ROWS + 2).as_bytes());
        feed(&mut tail, &full, None);
        assert_eq!(tail.lines().len(), MAX_ROWS);
        assert_eq!(tail.lines()[0], "E");
        full.push(b'z');
        feed(&mut tail, &full, None);
        assert_eq!(tail.lines().len(), MAX_ROWS);
        assert_eq!(tail.lines().last().unwrap(), "z");
    }
}
