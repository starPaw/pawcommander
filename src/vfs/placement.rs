//! Plan local disk placement on a worker, without creating any files.
//! The regular multi-copy path owns conflict handling, policy checks, staging
//! and SHA-256. A route may be retried only on its reviewed volume.
mod packing;
#[cfg(test)]
mod tests;

use super::{
    multi_copy::{self, Plan, Route, MAX_REVIEWED_ITEMS, MAX_TARGETS},
    queue::versions,
    transfer::{canonical, transfer_plan, TransferItem, TransferSourceManifest},
    Location,
};
use crate::{
    fs_ops::TransferKind,
    i18n::text,
    operations::{Cancellation, Progress, TransferError},
    volumes::{destination_space, DiskSpace},
};
use packing::{assign, reserve, Size, Space};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(crate) const MAX_ROOTS: usize = 4096;

pub(crate) struct Disk {
    pub(crate) path: Location,
    pub(crate) free: u64,
    pub(crate) planned: u64,
    pub(crate) remaining: u64,
    pub(crate) shared: bool,
}

pub(crate) struct Assignment {
    pub(crate) source: Location,
    pub(crate) bytes: u64,
    pub(crate) target: Option<usize>,
}

pub(crate) struct Preview {
    pub(crate) disks: Vec<Disk>,
    pub(crate) items: Vec<Assignment>,
    pub(crate) unplaced: usize,
    pub(crate) plan: Option<Plan>,
}

fn invalid() -> TransferError {
    text!("Выберите от 2 до 16 разных папок на локальных дисках и до 4096 исходных объектов. Включая вложенные файлы и папки, предел — 100 000. Ссылки не поддерживаются.").to_owned().into()
}
fn stale() -> TransferError {
    text!("Диск, папка назначения или исходные файлы изменились. Рассчитайте распределение заново.")
        .to_owned()
        .into()
}
fn probe(folder: &Location) -> Result<DiskSpace, TransferError> {
    destination_space(folder.local().ok_or_else(invalid)?).map_err(|_| {
        format!(
            "{} · {}",
            text!("Не удалось проверить локальный диск и свободное место."),
            folder.display()
        )
        .into()
    })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Root {
    source: [u8; 32],
    version: [u8; 32],
    cost: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Guard {
    identity: [u8; 32],
    unit: u64,
    roots: Vec<Root>,
}

fn key(original: &Location) -> [u8; 32] {
    let mut hash = Sha256::new();
    if let Some(server) = original.sftp_endpoint() {
        hash.update(server.label().as_bytes());
    }
    hash.update([0]);
    versions::name(&mut hash, original.path());
    hash.finalize().into()
}

fn measure(
    item: &TransferItem,
    cancel: &Cancellation,
    limit: usize,
) -> Result<(Size, [u8; 32]), TransferError> {
    let source = &item.source;
    let manifest = TransferSourceManifest::capture_recovery_tree(
        source,
        cancel,
        source.local().is_some(),
        Some(limit),
    )?;
    let mut hash = Sha256::new();
    for (path, entry) in &manifest.entries {
        cancel.check()?;
        if !entry.metadata.is_file() && !entry.metadata.is_directory() {
            return Err(invalid());
        }
        versions::name(&mut hash, path.path());
        versions::stamp(&mut hash, &entry.metadata, false)?;
    }
    Ok((
        Size {
            bytes: manifest.bytes,
            entries: manifest.entries.len() as u64,
        },
        hash.finalize().into(),
    ))
}

impl Guard {
    pub(super) fn len(&self) -> usize {
        self.roots.len()
    }

    pub(super) fn valid(&self) -> bool {
        self.unit > 0
            && self.unit <= u64::from(u32::MAX)
            && !self.roots.is_empty()
            && self.roots.len() <= MAX_ROOTS
            && self
                .roots
                .windows(2)
                .all(|pair| pair[0].source < pair[1].source)
            && self
                .roots
                .iter()
                .all(|r| r.cost > 0 && r.cost.is_multiple_of(self.unit))
    }
    fn lookup(&self, source: &Location) -> Result<&Root, TransferError> {
        let id = key(source);
        self.roots
            .binary_search_by_key(&id, |root| root.source)
            .map(|pos| &self.roots[pos])
            .map_err(|_| stale())
    }

    fn require(&self, identity: [u8; 32], available: u64, bytes: u64) -> Result<(), TransferError> {
        if self.identity != identity {
            return Err(stale());
        }
        if available < bytes {
            return Err(text!("На диске уже недостаточно места для этого задания. Рассчитайте распределение заново.").to_owned().into());
        }
        Ok(())
    }

    /// Check only the current subset. A retry or saved queue may have already
    /// published some siblings and must never reserve or repeat them.
    pub(super) fn start(
        &self,
        plan: &[TransferItem],
        folder: &Location,
        kind: TransferKind,
    ) -> Result<DiskSpace, TransferError> {
        if kind != TransferKind::Copy
            || !self.valid()
            || plan.is_empty()
            || plan.len() > self.roots.len()
        {
            return Err(stale());
        }
        let mut bytes = reserve(self.unit).ok_or_else(stale)?;
        for item in plan {
            bytes = bytes
                .checked_add(self.lookup(&item.original)?.cost)
                .ok_or_else(stale)?;
        }
        let current = probe(folder)?;
        self.require(current.identity, current.available, bytes)?;
        Ok(current)
    }

    /// Repeat this check after any conflict or protection prompts, directly
    /// before claiming a root. Expensive scans honor pause and cancellation.
    pub(super) fn check(
        &self,
        item: &TransferItem,
        folder: &Location,
        cancel: &Cancellation,
    ) -> Result<(), TransferError> {
        let root = self.lookup(&item.original)?;
        let (size, version) = measure(item, cancel, MAX_REVIEWED_ITEMS)?;
        if version != root.version || size.estimate(self.unit) != Some(root.cost) {
            return Err(stale());
        }
        self.check_space(item, folder)
    }

    pub(super) fn check_space(
        &self,
        item: &TransferItem,
        folder: &Location,
    ) -> Result<(), TransferError> {
        let root = self.lookup(&item.original)?;
        let bytes = root
            .cost
            .checked_add(reserve(self.unit).ok_or_else(stale)?)
            .ok_or_else(stale)?;
        let current = probe(folder)?;
        self.require(current.identity, current.available, bytes)
    }
}

pub(crate) fn build(
    sources: Vec<Location>,
    folders: Vec<Location>,
    progress: &mut Progress,
) -> Result<Preview, TransferError> {
    if !(2..=MAX_TARGETS).contains(&folders.len())
        || !(1..=MAX_ROOTS).contains(&sources.len())
        || sources.iter().any(Location::is_archive)
        || folders.iter().any(|folder| folder.local().is_none())
    {
        return Err(invalid());
    }
    let mut devices = Vec::new();
    let mut paths = Vec::new();
    let mut spaces = Vec::new();
    for folder in &folders {
        progress.checkpoint()?;
        progress.item(folder.path());
        let disk = probe(folder)?;
        let path = canonical(folder)?;
        if paths
            .iter()
            .any(|p: &std::path::PathBuf| path.starts_with(p) || p.starts_with(&path))
            || devices.contains(&disk.identity)
        {
            return Err(
                text!("Папки назначения совпадают или вложены друг в друга.")
                    .to_owned()
                    .into(),
            );
        }
        paths.push(path);
        devices.push(disk.identity);
        spaces.push(Space {
            pool: disk.pool,
            available: disk.available,
            unit: disk.unit,
        });
    }
    let items = transfer_plan(&sources, &folders[0], TransferKind::Copy, progress)?;
    if items.is_empty() {
        return Err(invalid());
    }
    let mut sizes = Vec::with_capacity(items.len());
    let mut versions = Vec::with_capacity(items.len());
    let mut remaining = MAX_REVIEWED_ITEMS;
    let cancel = progress.cancellation().pausable_scan();
    for item in &items {
        progress.checkpoint()?;
        progress.item(item.original.path());
        if let Some(source) = item.source.local()
            && paths
                .iter()
                .any(|path| path.starts_with(source) || source.parent() == Some(path.as_path()))
        {
            return Err(text!("Исключите папку с исходными файлами.")
                .to_owned()
                .into());
        }
        if remaining == 0 {
            return Err(invalid());
        }
        let (size, version) = measure(item, &cancel, remaining)?;
        remaining -= size.entries as usize;
        sizes.push(size);
        versions.push(version);
    }
    // A long scan may outlive a mount or other writes. Pack only from fresh
    // reports, without silently accepting a new device at that path.
    for (slot, folder) in folders.iter().enumerate() {
        progress.checkpoint()?;
        let current = probe(folder)?;
        if current.identity != devices[slot] {
            return Err(stale());
        }
        spaces[slot].available = current.available;
    }
    let layout = assign(&sizes, &spaces);
    let mut by_disk = vec![Vec::<(Location, Root)>::new(); folders.len()];
    let mut assignments = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let target = layout.owner[index];
        if let Some(slot) = target {
            by_disk[slot].push((
                item.original.clone(),
                Root {
                    source: key(&item.original),
                    version: versions[index],
                    cost: sizes[index]
                        .estimate(spaces[slot].unit)
                        .ok_or_else(invalid)?,
                },
            ));
        }
        assignments.push(Assignment {
            source: item.original,
            bytes: sizes[index].bytes,
            target,
        });
    }
    // Put unplaced inputs at the top even on a short display.
    assignments.sort_by_key(|row| row.target);
    let unplaced = assignments
        .iter()
        .take_while(|row| row.target.is_none())
        .count();
    let mut disks = Vec::with_capacity(folders.len());
    let mut routes = Vec::new();
    let mut guards = Vec::new();
    for (slot, entries) in by_disk.into_iter().enumerate() {
        let same = spaces
            .iter()
            .enumerate()
            .filter(|(_, space)| space.pool == spaces[slot].pool);
        let shared = same.clone().count() > 1;
        let spent = same.map(|(i, _)| layout.planned[i]).sum::<u64>();
        let folder = &folders[slot];
        disks.push(Disk {
            path: folder.clone(),
            free: layout.free[slot],
            planned: layout.planned[slot],
            remaining: layout.free[slot] - spent,
            shared,
        });
        if entries.is_empty() {
            continue;
        }
        let (sources, mut roots): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        roots.sort_by_key(|r| r.source);
        let guard = Guard {
            identity: devices[slot],
            unit: spaces[slot].unit,
            roots,
        };
        if !guard.valid() {
            return Err(invalid());
        }
        guards.push(Arc::new(guard));
        routes.push(Route {
            sources,
            destination: folder.clone(),
        });
    }
    let plan = if routes.is_empty() {
        None
    } else {
        let mut plan = multi_copy::prepare(routes, progress)?;
        for (copy, guard) in plan.copies.iter_mut().zip(guards) {
            if copy.len() != guard.roots.len() {
                return Err(stale());
            }
            copy.placement = Some(guard);
        }
        Some(plan)
    };
    Ok(Preview {
        disks,
        items: assignments,
        unplaced,
        plan,
    })
}
