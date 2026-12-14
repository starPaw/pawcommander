//! Every destination gets its own reviewed transfer. Keep the source list on
//! the route so a placement planner can submit different subsets per disk.
use super::{
    sftp,
    transfer::{canonical, entry_metadata, transfer_plan},
    Location, RetryTransfer,
};
use crate::{
    fs_ops::TransferKind,
    i18n::text,
    operations::{Progress, TransferError},
};
use std::path::PathBuf;

pub(crate) const MAX_TARGETS: usize = 16;
pub(crate) const MAX_REVIEWED_ITEMS: usize = 100_000;

pub(crate) struct Route {
    pub(crate) sources: Vec<Location>,
    pub(crate) destination: Location,
}

pub(crate) struct Plan {
    pub(super) copies: Vec<RetryTransfer>,
}
impl Plan {
    pub(crate) fn copies(&self) -> &[RetryTransfer] {
        &self.copies
    }
    pub(crate) fn into_copies(self) -> Vec<RetryTransfer> {
        self.copies
    }
}

fn reject() -> TransferError {
    text!("Выберите от 2 до 16 разных папок. Общий предел — 100 000 объектов во всех заданиях.")
        .to_owned()
        .into()
}

struct Target {
    host: Option<String>,
    canonical: PathBuf,
    local_id: Option<(u64, u64)>,
}

impl Target {
    fn inspect(folder: &Location) -> Result<Self, TransferError> {
        use super::transfer::EntryMetadata;
        use std::os::unix::fs::MetadataExt;
        sftp::require_write(folder)?;
        let local_id = match entry_metadata(folder)? {
            Some(EntryMetadata::Local(meta)) if meta.is_dir() => Some((meta.dev(), meta.ino())),
            Some(EntryMetadata::Remote(meta)) if meta.is_dir() => None,
            _ => {
                return Err(format!(
                    "{} · {}",
                    text!("Папка назначения недоступна или является ссылкой."),
                    folder.display()
                )
                .into())
            }
        };
        Ok(Self {
            host: folder
                .sftp_endpoint()
                .map(|endpoint| endpoint.host.trim_end_matches('.').to_ascii_lowercase()),
            canonical: canonical(folder)?,
            local_id,
        })
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.host == other.host
            && ((self.local_id.is_some() && self.local_id == other.local_id)
                || self.canonical.starts_with(&other.canonical)
                || other.canonical.starts_with(&self.canonical))
    }
}

pub(crate) fn duplicate(
    sources: Vec<Location>,
    targets: Vec<Location>,
    progress: &mut Progress,
) -> Result<Plan, TransferError> {
    if !(2..=MAX_TARGETS).contains(&targets.len())
        || sources.is_empty()
        || sources.len().saturating_mul(targets.len()) > MAX_REVIEWED_ITEMS
    {
        return Err(reject());
    }
    let routes = targets
        .into_iter()
        .map(|destination| Route {
            sources: sources.clone(),
            destination,
        })
        .collect();
    prepare(routes, progress)
}

pub(crate) fn prepare(routes: Vec<Route>, progress: &mut Progress) -> Result<Plan, TransferError> {
    if routes.is_empty()
        || routes.len() > MAX_TARGETS
        || routes
            .iter()
            .fold(0usize, |n, route| n.saturating_add(route.sources.len()))
            > MAX_REVIEWED_ITEMS
    {
        return Err(reject());
    }
    let mut copies = Vec::with_capacity(routes.len());
    let mut targets = Vec::with_capacity(routes.len());
    for Route {
        sources,
        destination,
    } in routes
    {
        progress.checkpoint()?;
        if sources.is_empty()
            || destination.is_archive()
            || sources.iter().any(Location::is_archive)
        {
            return Err(reject());
        }
        progress.item(destination.path());
        let target = Target::inspect(&destination)?;
        if targets.iter().any(|other| target.overlaps(other)) {
            return Err(format!(
                "{} · {}",
                text!("Папки назначения совпадают или вложены друг в друга."),
                destination.display()
            )
            .into());
        }
        let items = transfer_plan(&sources, &destination, TransferKind::Copy, progress)?;
        if items.iter().any(|item| {
            item.source.same_backend(&destination)
                && item.source.path().parent() == Some(target.canonical.as_path())
        }) {
            return Err(format!(
                "{} · {}",
                text!("Исключите папку с исходными файлами."),
                destination.display()
            )
            .into());
        }
        let cancel = progress.cancellation();
        let checked = RetryTransfer::reviewed_copy(destination, &items, &cancel)?;
        copies.push(checked);
        targets.push(target);
    }
    Ok(Plan { copies })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn multi_copy_checks_duplicate_nested_and_unavailable_targets_before_queueing() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let source = Location::Local(base.join("source"));
        fs::write(source.path(), b"source").unwrap();
        let first = Location::Local(base.join("first"));
        let second = Location::Local(base.join("second"));
        let nested = first.join("nested");
        fs::create_dir_all(nested.path()).unwrap();
        fs::create_dir(second.path()).unwrap();
        let alias = Location::Local(base.join("alias"));
        std::os::unix::fs::symlink(first.path(), alias.path()).unwrap();
        for invalid in [
            first.clone(),
            nested,
            alias,
            Location::Local(base.clone()),
            Location::Local(base.join("missing")),
        ] {
            assert!(duplicate(
                vec![source.clone()],
                vec![first.clone(), invalid],
                &mut Progress::default()
            )
            .is_err());
        }
        assert!(duplicate(
            vec![source.clone()],
            vec![first.clone()],
            &mut Progress::default()
        )
        .is_err());
        let approved = duplicate(
            vec![source.clone()],
            vec![first.clone(), second.clone()],
            &mut Progress::default(),
        )
        .unwrap();
        let copies = approved.into_copies();
        assert_eq!(copies.len(), 2);
        assert!(copies
            .iter()
            .all(|copy| copy.checking()
                && copy.sources().as_slice() == std::slice::from_ref(&source)));
        assert!(!first.join("source").path().exists() && !second.join("source").path().exists());
    }

    #[test]
    fn multi_copy_rejects_a_source_replaced_after_review() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let file = Location::Local(base.join("item"));
        let out = Location::Local(base.join("out"));
        fs::write(file.path(), b"first").unwrap();
        fs::create_dir(out.path()).unwrap();
        let sources = vec![file.clone()];
        let mut progress = Progress::default();
        let review = prepare(
            vec![Route {
                sources: sources.clone(),
                destination: out.clone(),
            }],
            &mut progress,
        )
        .unwrap();
        fs::rename(file.path(), base.join("original")).unwrap();
        fs::write(file.path(), b"other").unwrap();
        let current = transfer_plan(&sources, &out, TransferKind::Copy, &mut progress).unwrap();
        assert!(review.copies()[0]
            .verify(&current[0], &progress.cancellation())
            .is_err());
        assert!(!out.join("item").path().exists());
    }
}
