//! A fresh, tightly constrained PNG. A denylist of known metadata namespaces
//! cannot cover arbitrary text, future tags or opaque application blocks.
use super::{Stamp, MAX_OUTPUT};
use crate::{
    i18n::text,
    operations::{Cancellation, TransferError},
};
use std::{
    fs::File,
    io::{Read, Seek},
    os::fd::AsRawFd,
};

#[cfg(test)]
mod tests;

pub(super) const GPS: u8 = 1;
pub(super) const PHOTO: u8 = 2;
pub(super) const IPTC: u8 = 4;
pub(super) const OTHER: u8 = 8;
pub(super) const KNOWN: u8 = GPS | PHOTO | IPTC | OTHER;

unsafe extern "C" {
    fn paw_image_metadata_groups(bytes: *const u8, len: usize, verify: i32) -> i32;
}

pub(super) fn groups(bytes: &[u8], verify: bool) -> Option<u8> {
    // SAFETY: ImageIO borrows the slice only for this call in the isolated
    // helper. It returns category bits and never returns personal field values.
    let bits = unsafe { paw_image_metadata_groups(bytes.as_ptr(), bytes.len(), i32::from(verify)) };
    u8::try_from(bits).ok().filter(|v| *v & !KNOWN == 0)
}

const PNG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn layout(bytes: &[u8], size: [u32; 2], mut output: Option<&mut Vec<u8>>) -> Option<()> {
    if bytes.len() > MAX_OUTPUT {
        return None;
    }
    let mut remaining = bytes.strip_prefix(PNG)?;
    if let Some(clean) = output.as_mut() {
        clean.extend_from_slice(PNG);
    }
    let mut header = false;
    let mut pixels = false;
    for _ in 0..65536 {
        let length = u32::from_be_bytes(remaining.get(..4)?.try_into().ok()?) as usize;
        let chunk = remaining.get(..length.checked_add(12)?)?;
        let kind = &chunk[4..8];
        let payload = &chunk[8..8 + length];
        let mut crc = flate2::Crc::new();
        crc.update(&chunk[4..8 + length]);
        if crc.sum().to_be_bytes() != chunk[8 + length..] {
            return None;
        }
        remaining = &remaining[chunk.len()..];
        match kind {
            b"IHDR"
                if !header
                    && length == 13
                    && payload[..4] == size[0].to_be_bytes()
                    && payload[4..8] == size[1].to_be_bytes()
                    && matches!(&payload[8..], [8, 2 | 6, 0, 0, 0]) =>
            {
                header = true
            }
            b"IDAT" if header && length > 0 => pixels = true,
            b"IEND" if pixels && length == 0 && remaining.is_empty() => {}
            // Strip every ancillary chunk, even profiles, comments or unknown
            // private chunks. Verification treats any such chunk as a failure.
            _ if output.is_some()
                && header
                && kind.iter().all(u8::is_ascii_alphabetic)
                && kind[0].is_ascii_lowercase() =>
            {
                continue
            }
            _ => return None,
        }
        if let Some(clean) = output.as_mut() {
            clean.extend_from_slice(chunk);
        }
        if kind == b"IEND" {
            return Some(());
        }
    }
    None
}

pub(super) fn strip(encoded: &[u8], size: [u32; 2]) -> Option<Vec<u8>> {
    let mut clean = Vec::with_capacity(encoded.len());
    layout(encoded, size, Some(&mut clean))?;
    layout(&clean, size, None)?;
    (groups(&clean, true) == Some(0)).then_some(clean)
}

pub(super) fn valid(bytes: &[u8], size: [u32; 2]) -> bool {
    layout(bytes, size, None).is_some()
}

pub(super) fn failed() -> TransferError {
    text!("В копии обнаружены лишние данные или проверка метаданных не завершена. Файл не создан.")
        .into()
}

pub(super) fn check_file(
    file: &mut File,
    expected: &[u8],
    size: [u32; 2],
    cancel: &Cancellation,
) -> Result<(), TransferError> {
    // Verify the exact bytes that are about to be published, separately from
    // the in-memory estimate and from the ImageIO checks in the child.
    let before = Stamp::file(file)?;
    if before.size != expected.len() as u64 || expected.len() > MAX_OUTPUT {
        return Err(failed());
    }
    file.rewind()?;
    let mut bytes = vec![0; expected.len()];
    for chunk in bytes.chunks_mut(64 * 1024) {
        cancel.check()?;
        file.read_exact(chunk)?;
    }
    // macOS may add com.apple.provenance even to a new empty file.
    // Leave that system attribute alone and reject every other name.
    let mut names = [0u8; 256];
    // SAFETY: The supplied slice has the exact length passed to flistxattr
    // and the file is held throughout. No attribute values are requested.
    let count =
        unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len(), 0) };
    let attributes = usize::try_from(count).ok().and_then(|n| names.get(..n));
    if !matches!(attributes, Some(b"" | b"com.apple.provenance\0"))
        || bytes != expected
        || !valid(&bytes, size)
        || Stamp::file(file)? != before
    {
        return Err(failed());
    }
    Ok(())
}
