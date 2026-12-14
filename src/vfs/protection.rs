//! Per-job mutation decisions. No setting, answer, or credential is process-global.
//! Capture at dispatch. Resolve aliases on the worker, never from an egui frame.
use super::{
    transfer::{canonical, entry_metadata, TransferSourceEntry},
    Location,
};
use crate::{
    i18n::text,
    operations::{Cancellation, Progress, TransferError},
};
use std::{
    collections::HashMap,
    path::{Component, Path},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::Duration,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Root {
    pub(crate) selected: Location,
    pub(crate) resolved: Location,
}

impl Root {
    pub(crate) fn capture(
        folder: Location,
        progress: &mut Progress,
    ) -> Result<Self, TransferError> {
        progress.checkpoint()?;
        if !valid(&folder) {
            return Err(invalid());
        }
        let resolved = folder.with_path(canonical(&folder)?);
        if !super::transfer::entry_metadata(&resolved)?.is_some_and(|meta| meta.is_directory()) {
            return Err(invalid());
        }
        progress.checkpoint()?;
        Self::from_saved(folder, resolved).ok_or_else(invalid)
    }

    pub(crate) fn from_saved(mut selected: Location, mut resolved: Location) -> Option<Self> {
        if !valid(&selected) || !valid(&resolved) || !same_space(&selected, &resolved) {
            return None;
        }
        // Rules identify the server/user/path across keys and connection routes.
        // Never save keys, jump hosts or credentials in the protection document.
        for value in [&mut selected, &mut resolved] {
            if let Location::Sftp { endpoint, .. } = value {
                endpoint.key = None;
                endpoint.jump = None;
            }
        }
        Some(Self { selected, resolved })
    }

    pub(crate) fn same_folder(&self, other: &Self) -> bool {
        self.selects(&other.selected) && self.resolved.path() == other.resolved.path()
    }

    pub(crate) fn selects(&self, folder: &Location) -> bool {
        same_space(&self.selected, folder) && self.selected.path() == folder.path()
    }

    pub(crate) fn covers(&self, entry: &Location) -> bool {
        same_space(&self.selected, entry)
            && (overlap(self.selected.path(), entry.path())
                || overlap(self.resolved.path(), entry.path()))
    }
}

fn invalid() -> TransferError {
    text!("Невозможно проверить защиту пути. Операция заблокирована. Проверьте раздел «Защищённые папки».").into()
}

fn valid(location: &Location) -> bool {
    !location.is_archive()
        && location.path().is_absolute()
        && !location.path().as_os_str().as_encoded_bytes().contains(&0)
        && location
            .path()
            .components()
            .all(|item| matches!(item, Component::RootDir | Component::Normal(_)))
        && location.sftp_endpoint().is_none_or(|endpoint| {
            endpoint.port != 0 && !endpoint.host.is_empty() && !endpoint.user.is_empty()
        })
}

fn same_space(left: &Location, right: &Location) -> bool {
    match (left, right) {
        (Location::Local(_), Location::Local(_)) => true,
        (Location::Sftp { endpoint: a, .. }, Location::Sftp { endpoint: b, .. }) => {
            a.same_authority(b)
        }
        _ => false,
    }
}

// Compare whole components in either direction. A change to an ancestor also
// moves or removes every protected folder inside it. Err toward confirmation
// on case-sensitive volumes with distinct case or canonical Unicode spellings.
fn overlap(a: &Path, b: &Path) -> bool {
    a.iter().zip(b).all(|(a, b)| {
        a == b
            || match (a.to_str(), b.to_str()) {
                (Some(a), Some(b)) => {
                    crate::name_match::normalize(a) == crate::name_match::normalize(b)
                }
                _ => false,
            }
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Create(Location),
    Delete(Location),
    Move(Location, Location),
    Replace(Location),
    ImageCopy(Location),
    FinderTags(Location),
    Git {
        path: Location,
        branch: String,
        checkout: bool,
    },
}

impl Change {
    fn paths(&self) -> impl Iterator<Item = &Location> {
        let (first, second) = match self {
            Self::Create(path)
            | Self::Delete(path)
            | Self::Replace(path)
            | Self::ImageCopy(path)
            | Self::FinderTags(path) => (path, None),
            Self::Git { path, .. } => (path, None),
            Self::Move(source, target) => (source, Some(target)),
        };
        std::iter::once(first).chain(second)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub(crate) change: Change,
    pub(crate) roots: Vec<usize>,
}

pub(crate) struct Request {
    pub(crate) hits: Vec<Hit>,
    pub(crate) reply: Sender<bool>,
}

pub(crate) struct Gate {
    roots: Vec<Root>,
    invalid_settings: bool,
    events: Sender<Request>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Gate {
    pub(crate) fn attach(
        progress: &mut Progress,
        roots: &[Root],
        invalid_settings: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Receiver<Request> {
        let (events, rx) = mpsc::channel();
        progress.protection = Some(Self {
            roots: roots.to_vec(),
            invalid_settings,
            events,
            wake: Box::new(wake),
        });
        rx
    }

    fn confirm(
        &self,
        changes: impl IntoIterator<Item = Change>,
        cancel: &Cancellation,
    ) -> Result<(), TransferError> {
        let mut changes = changes.into_iter().peekable();
        if changes.peek().is_none() {
            return Ok(());
        }
        if self.invalid_settings {
            return Err(invalid());
        }
        let mut parents = HashMap::new();
        let mut hits = Vec::new();
        for change in changes {
            cancel.check()?;
            let mut matching = Vec::new();
            for entry in change.paths() {
                if !valid(entry) {
                    return Err(invalid());
                }
                if !self
                    .roots
                    .iter()
                    .any(|root| same_space(&root.selected, entry))
                {
                    continue;
                }
                // Follow only parent components. Removing a link mutates its
                // directory entry, not the target of that final link.
                let resolved = resolve_entry(entry, &mut parents)?;
                for (id, root) in self.roots.iter().enumerate() {
                    if (root.covers(entry) || root.covers(&resolved)) && !matching.contains(&id) {
                        matching.push(id);
                    }
                }
            }
            if !matching.is_empty() {
                hits.push(Hit {
                    change,
                    roots: matching,
                });
            }
        }
        if hits.is_empty() {
            return Ok(());
        }
        // A prompt can remain open while the directory changes. Record the
        // objects and absent destinations, not only their printable paths.
        let mut versions = HashMap::new();
        for path in hits.iter().flat_map(|hit| hit.change.paths()) {
            cancel.check()?;
            if let std::collections::hash_map::Entry::Vacant(slot) = versions.entry(path.clone()) {
                let version = entry_metadata(path)?.map(|metadata| TransferSourceEntry {
                    metadata,
                    children: None,
                });
                slot.insert(version);
            }
        }
        let (reply, answer) = mpsc::channel();
        self.events
            .send(Request { hits, reply })
            .map_err(|_| invalid())?;
        (self.wake)();
        loop {
            cancel.check()?;
            match answer.recv_timeout(Duration::from_millis(40)) {
                Ok(true) => break,
                Ok(false) => return Err(TransferError::Cancelled),
                Err(RecvTimeoutError::Disconnected) => return Err(invalid()),
                Err(RecvTimeoutError::Timeout) => continue,
            }
        }
        // A prompt is not a grant for a retargeted alias. Keep the existing
        // operation-specific object/version checks following this barrier.
        for (parent, expected) in parents {
            cancel.check()?;
            if canonical(&parent)? != expected.path() {
                return Err(invalid());
            }
        }
        for (path, expected) in versions {
            cancel.check()?;
            let unchanged = match (expected, entry_metadata(&path)?) {
                (Some(expected), Some(actual)) => expected.matches_metadata(&actual)?,
                (None, None) => true,
                _ => false,
            };
            if !unchanged {
                return Err(super::guarded_directory::stale(&path));
            }
        }
        cancel.check()?;
        Ok(())
    }
}

fn resolve_entry(
    entry: &Location,
    parents: &mut HashMap<Location, Location>,
) -> Result<Location, TransferError> {
    let Some(parent) = entry.parent() else {
        return Ok(entry.clone());
    };
    let resolved = match parents.get(&parent) {
        Some(known) => known.clone(),
        None => {
            let value = parent.with_path(canonical(&parent)?);
            if !valid(&value) {
                return Err(invalid());
            }
            parents.insert(parent, value.clone());
            value
        }
    };
    Ok(resolved.join(entry.path().file_name().ok_or_else(invalid)?))
}

impl Progress {
    pub(crate) fn authorize(
        &self,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<(), TransferError> {
        if super::sftp_access::checking_writes() {
            let mut reviewed = Vec::new();
            for change in changes {
                for path in change.paths() {
                    super::sftp_access::require_write(path)?;
                }
                if self.protection.is_some() {
                    reviewed.push(change);
                }
            }
            return match &self.protection {
                Some(gate) => gate.confirm(reviewed, &self.cancellation()),
                None => Ok(()),
            };
        }
        match &self.protection {
            Some(gate) => gate.confirm(changes, &self.cancellation()),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
