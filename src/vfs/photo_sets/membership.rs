//! Look for companions with *other* suffixes as well as a collision at the
//! exact target. This bounded, name-only scan uses the held parent descriptor.
use super::{format, key, Folder, MAX_ENTRIES};
use crate::{
    operations::{Cancellation, TransferError},
    vfs::guarded_directory::stale,
};
use rustix::fs::{fstat, Dir};
use std::io;

fn alias(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.trim_end_matches([' ', '.'])
            .eq_ignore_ascii_case(b.trim_end_matches([' ', '.']))
    } else {
        key(a) == key(b)
    }
}

// The expected and vacant names each belong to a single reviewed stem.
// Other sets sharing the directory are deliberately independent.
pub(super) fn check(
    folder: &Folder,
    expected: &[&str],
    vacant: &[&str],
    cancel: Option<&Cancellation>,
) -> Result<(), TransferError> {
    let bad = || stale(folder.path());
    let stem = |names: &[&str]| -> Result<Option<String>, TransferError> {
        let mut stem = None;
        for name in names {
            let (base, _, _) = format::split(name).ok_or_else(bad)?;
            if stem.as_deref().is_some_and(|s| s != base) {
                return Err(bad());
            }
            stem = Some(base.to_owned());
        }
        Ok(stem)
    };
    let stems = [stem(expected)?, stem(vacant)?];
    let mut missing = expected.to_vec();
    folder.verify()?;
    let fd = folder.directory.descriptor.as_ref().ok_or_else(bad)?;
    let stamp = || {
        fstat(fd)
            .map(|s| (s.st_mtime, s.st_mtime_nsec, s.st_ctime, s.st_ctime_nsec))
            .map_err(io::Error::from)
    };
    let before = stamp()?;
    for (i, item) in Dir::read_from(fd).map_err(io::Error::from)?.enumerate() {
        // Allow dot entries and the private copy staging folder.
        if i >= MAX_ENTRIES + 3 {
            return Err(super::too_many());
        }
        if i % 256 == 0
            && let Some(stop) = cancel
        {
            stop.check()?;
        }
        let item = item.map_err(io::Error::from)?;
        let Ok(name) = item.file_name().to_str() else {
            continue;
        };
        if let Some(position) = missing.iter().position(|&s| s == name) {
            missing.swap_remove(position);
            continue;
        }
        let name = name.trim_end_matches([' ', '.']);
        if let Some(apple_double) = name.strip_prefix("._") {
            if vacant.iter().any(|target| alias(apple_double, target)) {
                return Err(bad());
            }
            continue;
        }
        if let Some((base, _, _)) = format::split(name)
            && stems.iter().flatten().any(|stem| alias(stem, base))
        {
            return Err(bad());
        }
    }
    if !missing.is_empty() || stamp()? != before {
        return Err(bad());
    }
    folder.verify()
}
