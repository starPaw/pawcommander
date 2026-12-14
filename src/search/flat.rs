//! Recursive file listings. Traversal, sorting and preflight checks run on a worker.
use super::directory::{Directory, EntryKind};
use super::panel::{ReadyAction, TabTarget};
use super::{check_cancelled, sftp_warning, MAX_OPEN_DIRECTORIES};
use crate::i18n::text;
use crate::vfs::{search, Location};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAX_FILES: usize = 100_000;
const MAX_PATH_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_COPY: usize = 1_000;

#[derive(Default)]
pub(crate) struct Listing {
    pub paths: Vec<PathBuf>,
    pub by_name: Vec<usize>,
    pub warning: String,
}

#[derive(Default)]
struct Builder {
    rows: Listing,
    bytes: usize,
}

impl Builder {
    fn push(&mut self, path: PathBuf) -> bool {
        self.bytes += path.as_os_str().len();
        if self.rows.paths.len() == MAX_FILES || self.bytes > MAX_PATH_BYTES {
            self.warn(text!(
                "Достигнут лимит плоского списка. Откройте более узкую папку."
            ));
            return false;
        }
        self.rows.paths.push(path);
        true
    }

    fn warn(&mut self, message: &str) {
        if !message.is_empty() {
            if !self.rows.warning.is_empty() {
                self.rows.warning.push('\n');
            }
            self.rows.warning.push_str(message);
        }
    }

    fn local(&mut self, root: PathBuf, stopped: &impl Fn() -> bool) -> Result<(), String> {
        let first = std::fs::canonicalize(root)
            .and_then(Directory::open)
            .map_err(|error| crate::tr_format!("Could not read folder: {error}", error = error))?;
        let mut stack = vec![first];
        let mut unreadable = 0;
        let mut too_deep = false;
        let mut visited = 0;
        while !stack.is_empty() {
            check_cancelled(stopped)?;
            let depth = stack.len();
            let folder = stack.last_mut().expect("non-empty traversal stack");
            let entry = match folder.next_entry() {
                Ok(Some(item)) => item,
                result => {
                    unreadable += usize::from(result.is_err());
                    stack.pop();
                    continue;
                }
            };
            visited += 1;
            if visited > 200_000 {
                self.warn(text!(
                    "Достигнут лимит плоского списка. Откройте более узкую папку."
                ));
                break;
            }
            match entry.kind {
                Ok(EntryKind::File) => {
                    if !self.push(folder.path.join(entry.name)) {
                        break;
                    }
                }
                Ok(EntryKind::Other) => {}
                Ok(EntryKind::Directory) if depth == MAX_OPEN_DIRECTORIES => too_deep = true,
                Ok(EntryKind::Directory) => match folder.open_child(&entry.name) {
                    Ok(Some(child)) => stack.push(child),
                    _ => unreadable += 1,
                },
                Err(_) => unreadable += 1,
            }
        }
        if unreadable != 0 {
            self.warn(&crate::tr_format!(
                "Some files or folders could not be read ({unreadable}).",
                unreadable = unreadable
            ));
        }
        if too_deep {
            self.warn(text!("Поиск пропустил слишком глубоко вложенные папки."));
        }
        Ok(())
    }
}

pub(crate) fn scan(root: &Location, stopped: &impl Fn() -> bool) -> Result<Listing, String> {
    check_cancelled(stopped)?;
    let mut builder = Builder::default();
    match root {
        Location::Local(folder) => builder.local(folder.clone(), stopped)?,
        Location::Sftp { .. } => {
            let coverage = search::walk(
                root,
                MAX_OPEN_DIRECTORIES,
                Instant::now() + Duration::from_secs(60),
                stopped,
                |location, stat| {
                    if stat.is_file() && !builder.push(location.path().into()) {
                        search::Visit::Stop
                    } else {
                        search::Visit::Continue
                    }
                },
            )
            .map_err(|error| crate::i18n::file_error(&error))?;
            builder.warn(&sftp_warning(&coverage, 0));
        }
        Location::Archive { .. } => return Err(crate::i18n::archive_read_only().into()),
    }
    check_cancelled(stopped)?;
    let mut rows = builder.rows;
    rows.paths.sort_unstable();
    check_cancelled(stopped)?;
    rows.by_name = (0..rows.paths.len()).collect();
    rows.by_name
        .sort_unstable_by_key(|&i| (rows.paths[i].file_name(), i));
    check_cancelled(stopped)?;
    Ok(rows)
}

pub(crate) fn check(
    target: TabTarget,
    paths: Vec<Location>,
    destination: Option<Location>,
    stopped: &impl Fn() -> bool,
) -> Result<ReadyAction, String> {
    check_cancelled(stopped)?;
    if paths.is_empty() || paths.len() > MAX_COPY || (destination.is_none() && paths.len() != 1) {
        return Err(text!("Выберите от 1 до 1000 файлов для копирования.").into());
    }
    if let Some(destination) = &destination {
        let mut seen = BTreeSet::new();
        for path in &paths {
            let name = path.path().file_name().expect("flat file name");
            let key = if destination.remote() {
                name.to_owned()
            } else {
                name.to_str().map_or_else(
                    || name.to_owned(),
                    |value| crate::name_match::normalize(value).as_ref().into(),
                )
            };
            if !seen.insert(key) {
                return Err(text!(
                    "У выбранных файлов совпадают имена. Копируйте их по отдельности."
                )
                .into());
            }
        }
    }
    let remote = if target.location.remote() {
        Some(
            search::SftpSearchConnection::open(&target.location)
                .map_err(|error| crate::i18n::file_error(&error))?,
        )
    } else {
        None
    };
    for path in &paths {
        check_cancelled(stopped)?;
        let regular = match (&remote, path.local()) {
            (Some(connection), _) => connection
                .regular_at_canonical_path(path)
                .map_err(|error| crate::i18n::file_error(&error))?
                .is_some(),
            (None, Some(local)) => {
                local.symlink_metadata().is_ok_and(|meta| meta.is_file())
                    && local.canonicalize().is_ok_and(|resolved| resolved == local)
            }
            _ => false,
        };
        if !regular {
            return Err(format!(
                "{} {}",
                text!("Исходный объект изменился или отсутствует."),
                path.display()
            ));
        }
    }
    check_cancelled(stopped)?;
    Ok(match destination {
        Some(destination) => ReadyAction::Copy { paths, destination },
        None => ReadyAction::Reveal {
            path: paths.into_iter().next().expect("one path"),
            target,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn flat_files_skip_links_keep_distinct_paths_and_refuse_colliding_copies() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        for folder in ["a", "z"] {
            fs::create_dir(base.join(folder)).unwrap();
            fs::write(base.join(folder).join("same.txt"), folder).unwrap();
        }
        fs::write(base.join("z/first.txt"), "file").unwrap();
        symlink(&base, base.join("a/loop")).unwrap();
        symlink(base.join("z/first.txt"), base.join("skip-link")).unwrap();
        let target = TabTarget {
            pane: 0,
            tab: 1,
            location: base.clone().into(),
        };
        let rows = scan(&target.location, &|| false).unwrap();
        assert_eq!(
            rows.paths,
            ["a/same.txt", "z/first.txt", "z/same.txt"].map(|path| base.join(path))
        );
        assert_eq!(rows.by_name, [1, 0, 2]);
        assert!(rows.warning.is_empty());
        let destination = Some(base.join("destination").into());
        let selected = vec![rows.paths[0].clone().into(), rows.paths[2].clone().into()];
        assert!(matches!(
            check(target.clone(), selected, destination, &|| false),
            Err(error) if error == text!("У выбранных файлов совпадают имена. Копируйте их по отдельности.")
        ));
        assert!(!base.join("destination").exists());
        fs::remove_file(base.join("z/first.txt")).unwrap();
        symlink(base.join("z/same.txt"), base.join("z/first.txt")).unwrap();
        assert!(check(target, vec![rows.paths[1].clone().into()], None, &|| false).is_err());
    }

    #[test]
    fn flat_files_cancel_and_mark_partial_results() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let location = Location::Local(base.clone());
        fs::write(base.join("top"), "visible").unwrap();
        fs::create_dir_all(base.join("a/".repeat(MAX_OPEN_DIRECTORIES))).unwrap();
        let rows = scan(&location, &|| false).unwrap();
        assert_eq!(rows.paths, [base.join("top")]);
        assert!(!rows.warning.is_empty());
        assert!(scan(&location, &|| true).is_err());
        assert!(scan(&location.join("missing"), &|| false).is_err());
        let mut builder = Builder {
            bytes: MAX_PATH_BYTES,
            ..Default::default()
        };
        assert!(!builder.push(base.join("too much")));
        assert!(!builder.rows.warning.is_empty());
    }
}
