use crate::{
    i18n::text,
    operations::{Cancellation, TransferError},
};
use std::{
    collections::HashSet,
    ffi::CString,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
};

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    is_dir: bool,
}

fn unavailable() -> TransferError {
    TransferError::from(text!(
        "Не удалось прочитать все выбранные объекты. Проверьте доступ и повторите выбор."
    ))
}

fn inspect(path: &Path) -> Result<Stamp, TransferError> {
    let info = fs::symlink_metadata(path).map_err(|_| unavailable())?;
    if !(info.is_file() || info.is_dir()) {
        return Err(
            text!("Ссылки и специальные файлы нельзя отправить. Измените выделение.").into(),
        );
    }
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| unavailable())?;
    let mode = if info.is_dir() {
        libc::R_OK | libc::X_OK
    } else {
        libc::R_OK
    };
    // SAFETY: name is NUL-terminated and lives through this non-mutating check.
    if unsafe { libc::access(name.as_ptr(), mode) } != 0 {
        return Err(unavailable());
    }
    Ok(Stamp {
        device: info.dev(),
        inode: info.ino(),
        mode: info.mode(),
        size: info.len(),
        modified: (info.mtime(), info.mtime_nsec()),
        changed: (info.ctime(), info.ctime_nsec()),
        is_dir: info.is_dir(),
    })
}

// A native sharing service receives a single selection. Never omit an
// unavailable item or substitute the active cursor for an empty selection.
pub(super) fn prepare<T>(
    folder: &Path,
    paths: &[PathBuf],
    cancelled: &Cancellation,
    mut convert: impl FnMut(&Path, bool) -> Option<T>,
) -> Result<Vec<T>, TransferError> {
    cancelled.check()?;
    if paths.is_empty()
        || !folder.is_absolute()
        || folder
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(text!("Выберите локальные файлы или папки для отправки.").into());
    }
    let mut stamps = Vec::with_capacity(paths.len());
    let mut distinct = HashSet::with_capacity(paths.len());
    let mut output = Vec::with_capacity(paths.len());
    for path in paths {
        cancelled.check()?;
        if path.parent() != Some(folder) || path.file_name().is_none() || !distinct.insert(path) {
            return Err(text!("Выберите локальные файлы или папки для отправки.").into());
        }
        let stamp = inspect(path)?;
        output.push(convert(path, stamp.is_dir).ok_or_else(unavailable)?);
        stamps.push(stamp);
    }
    // A previous item may have been replaced while later URLs were built.
    // Revisit the whole set on this worker before publishing any URL to AppKit.
    for (path, expected) in paths.iter().zip(stamps) {
        cancelled.check()?;
        if inspect(path)? != expected {
            return Err(
                text!("Выбранные объекты изменились. Проверьте их и повторите отправку.").into(),
            );
        }
    }
    cancelled.check()?;
    Ok(output)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Pending,
    Cancelled,
    Completed,
    Unavailable,
    Failed,
}

impl Outcome {
    // Keep in sync with PawShareState in the AppKit bridge. A success callback
    // describes the service finishing, not delivery to any particular person.
    pub(super) fn from_native(value: i32) -> Self {
        match value {
            0 => Self::Pending,
            1 => Self::Cancelled,
            2 => Self::Completed,
            3 => Self::Unavailable,
            _ => Self::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn native_status_never_assumes_delivery_or_treats_unknown_as_success() {
        assert_eq!(Outcome::from_native(0), Outcome::Pending);
        assert_eq!(Outcome::from_native(1), Outcome::Cancelled);
        assert_eq!(Outcome::from_native(2), Outcome::Completed);
        assert_eq!(Outcome::from_native(3), Outcome::Unavailable);
        assert_eq!(Outcome::from_native(4), Outcome::Failed);
        assert_eq!(Outcome::from_native(-1), Outcome::Failed);
    }

    #[test]
    fn visible_files_and_directories_keep_order_and_names() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let file = base.join("é 1 # % 🐾.txt");
        let folder = base.join("папка");
        fs::write(&file, b"unchanged").unwrap();
        fs::create_dir(&folder).unwrap();
        let items = prepare(
            base,
            &[folder.clone(), file.clone()],
            &Cancellation::default(),
            |path, is_dir| Some((path.to_owned(), is_dir)),
        )
        .unwrap();
        assert_eq!(items, [(folder, true), (file.clone(), false)]);
        assert_eq!(fs::read(file).unwrap(), b"unchanged");
    }

    #[test]
    fn mixed_unreadable_duplicate_or_redirected_items_never_return_a_partial_selection() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let file = base.join("valid");
        let link = base.join("link");
        let pipe = base.join("pipe");
        fs::write(&file, b"unchanged").unwrap();
        symlink(&file, &link).unwrap();
        let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: a private temporary path with a live NUL-terminated name.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let stop = Cancellation::default();
        for other in [
            link,
            pipe,
            base.join("missing"),
            file.clone(),
            base.to_owned(),
            base.join("../valid"),
            PathBuf::from("valid"),
        ] {
            assert!(prepare(base, &[file.clone(), other], &stop, |_, _| Some(())).is_err());
        }
        assert!(prepare(base, &[], &stop, |_, _| Some(())).is_err());
        assert!(prepare(base, std::slice::from_ref(&file), &stop, |_, _| None::<()>).is_err());
        assert_eq!(fs::read(file).unwrap(), b"unchanged");
    }

    #[test]
    fn rechecks_earlier_items_after_converting_the_last_url() {
        for change in ["replace", "edit", "redirect", "remove"] {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path();
            let first = base.join("first");
            let second = base.join("second");
            fs::write(&first, b"initial").unwrap();
            fs::write(&second, b"other").unwrap();
            let mut conversions = 0;
            let result = prepare(
                base,
                &[first.clone(), second.clone()],
                &Cancellation::default(),
                |path, _| {
                    conversions += 1;
                    if path == second {
                        match change {
                            "replace" => {
                                let replacement = base.join("replacement");
                                fs::write(&replacement, b"another").unwrap();
                                fs::rename(replacement, &first).unwrap();
                            }
                            "edit" => fs::write(&first, b"edited in place").unwrap(),
                            "redirect" => {
                                fs::remove_file(&first).unwrap();
                                symlink(&second, &first).unwrap();
                            }
                            "remove" => fs::remove_file(&first).unwrap(),
                            _ => unreachable!(),
                        }
                    }
                    Some(path.to_owned())
                },
            );
            assert_eq!(conversions, 2);
            assert!(result.is_err(), "accepted {change}");
            assert_eq!(fs::read(second).unwrap(), b"other");
        }
    }

    #[test]
    fn cancelling_during_preparation_discards_the_whole_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test");
        fs::write(&path, b"unchanged").unwrap();
        let stop = Cancellation::default();
        let result = prepare(dir.path(), std::slice::from_ref(&path), &stop, |_, _| {
            stop.request();
            Some(())
        });
        assert!(matches!(result, Err(TransferError::Cancelled)));
        assert!(matches!(
            prepare::<()>(dir.path(), &[path], &stop, |_, _| panic!()),
            Err(TransferError::Cancelled)
        ));
    }
}
