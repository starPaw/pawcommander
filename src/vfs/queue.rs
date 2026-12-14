//! Recovery of unstarted transfer roots. Only typed manifests become runnable.
//! No operation label, password, private-key path, or prior approval is stored.
use super::{
    transfer::{transfer_plan, TransferItem},
    Endpoint, Location,
};
use crate::{
    fs_ops::TransferKind,
    i18n::text,
    operations::{Progress, TransferError},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

mod journal;
mod service;
#[cfg(test)]
mod tests;
pub(super) mod versions;

pub(crate) use journal::scan;
pub(crate) use service::{Deferral, Service, Ticket};

const MAX_ROOTS: usize = 4096;
const MAX_MANIFEST: usize = 4 * 1024 * 1024;

fn invalid() -> TransferError {
    text!("Сохранённая очередь повреждена, занята или недоступна. Передача не запущена.")
        .to_owned()
        .into()
}
fn stale() -> TransferError {
    text!("Путь, состав папки или версия файла изменились. Проверьте обе папки и создайте передачу заново.").to_owned().into()
}
fn unsupported() -> TransferError {
    text!(
        "Нельзя сохранить эту передачу. Проверьте пути и доступ или отключите сохранение очереди."
    )
    .to_owned()
    .into()
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Server {
    host: String,
    port: u16,
    user: String,
}

impl Server {
    fn valid(&self) -> bool {
        self.port != 0
            && !self.host.is_empty()
            && !self.user.is_empty()
            && self.host.len() <= 255
            && self.user.len() <= 255
            && self
                .host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-:[]%".contains(&c))
            && self
                .user
                .chars()
                .all(|c| c.is_alphanumeric() || "._-".contains(c))
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Route {
    server: Server,
    jump: Option<Server>,
}

impl Route {
    fn endpoint(endpoint: &Endpoint) -> Self {
        Self {
            server: Server {
                host: endpoint.host.clone(),
                port: endpoint.port,
                user: endpoint.user.clone(),
            },
            jump: endpoint.jump.as_ref().map(|jump| Server {
                host: jump.host.clone(),
                port: jump.port,
                user: jump.user.clone(),
            }),
        }
    }

    fn valid(&self) -> bool {
        self.server.valid() && self.jump.as_ref().is_none_or(Server::valid)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    route: Option<Route>,
    path: Vec<u8>,
}

impl Saved {
    fn encode(item: &Location) -> Result<Self, TransferError> {
        if item.is_archive() {
            return Err(unsupported());
        }
        let saved = Self {
            route: item.sftp_endpoint().map(Route::endpoint),
            path: item.path().as_os_str().as_bytes().to_owned(),
        };
        if !saved.valid() {
            return Err(unsupported());
        }
        Ok(saved)
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(OsString::from_vec(self.path.clone()))
    }

    fn valid(&self) -> bool {
        let path = self.path();
        self.path.len() <= 8192
            && !self.path.contains(&0)
            && path.is_absolute()
            && !path.components().any(|c| c == Component::ParentDir)
            && !self.path.split(|&v| v == b'/').any(|part| part == b".")
            && self.route.as_ref().is_none_or(Route::valid)
    }

    fn display(&self) -> String {
        let mut label = String::new();
        if let Some(route) = &self.route {
            for host in route.jump.iter().chain([&route.server]) {
                if !label.is_empty() {
                    label.push_str(" -> ");
                }
                label.push_str(&format!("sftp://{}@{}:{}", host.user, host.host, host.port));
            }
        }
        // Debug formatting makes controls and non-UTF8 names visible.
        format!("{label}{:?}", self.path())
    }

    fn resolve(&self, known: &[Endpoint]) -> Result<Location, TransferError> {
        if !self.valid() {
            return Err(invalid());
        }
        let path = self.path();
        let Some(route) = &self.route else {
            return Ok(Location::Local(path));
        };
        let reconnect = || {
            TransferError::from(text!("Подключитесь к исходному профилю SFTP. Сервер, пользователь и промежуточный узел должны совпасть.").to_owned())
        };
        let mut matches = known.iter().filter(|e| &Route::endpoint(e) == route);
        let endpoint = matches.next().ok_or_else(reconnect)?;
        if matches.any(|other| other != endpoint) {
            return Err(reconnect());
        }
        Ok(Location::Sftp {
            endpoint: endpoint.clone(),
            path,
        })
    }
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Root {
    source: Saved,
    evidence: [u8; 32],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    placement: Option<std::sync::Arc<super::placement::Guard>>,
    created: u64,
    moving: bool,
    verify: bool,
    destination: Saved,
    directory: [u8; 32],
    roots: Vec<Root>,
}

pub(crate) struct Request {
    pub placement: Option<std::sync::Arc<super::placement::Guard>>,
    pub sources: Vec<Location>,
    pub destination: Location,
    pub kind: TransferKind,
    pub verify: bool,
}

impl Manifest {
    fn build(input: Request, progress: &mut Progress) -> Result<Self, TransferError> {
        let Request {
            placement,
            sources,
            destination,
            kind,
            verify,
        } = input;
        if sources.is_empty() || sources.len() > MAX_ROOTS {
            return Err(unsupported());
        }
        let target = Saved::encode(&destination)?;
        let plan = transfer_plan(&sources, &destination, kind, progress)?;
        let directory = versions::directory(&destination)?;
        let mut roots = Vec::with_capacity(plan.len());
        let mut budget = versions::Budget::default();
        for item in &plan {
            roots.push(Root {
                source: Saved::encode(&item.original)?,
                evidence: versions::item(item, &destination, progress, &mut budget)?,
            });
        }
        Ok(Self {
            placement,
            created: crate::result_history::now(),
            moving: kind == TransferKind::Move,
            verify,
            destination: target,
            directory,
            roots,
        })
    }

    fn valid(&self) -> bool {
        self.created > 0
            && self.destination.valid()
            && !self.roots.is_empty()
            && self.roots.len() <= MAX_ROOTS
            && !(self.moving && self.verify)
            && self.placement.as_ref().is_none_or(|guard| {
                !self.moving && self.verify && guard.len() == self.roots.len() && guard.valid()
            })
            && self
                .roots
                .iter()
                .all(|r| r.source.valid() && r.source.path().file_name().is_some())
    }
}

pub(crate) struct Offer {
    path: PathBuf,
    stamp: [u8; 32],
    manifest: Manifest,
    remaining: Vec<usize>,
}
impl Offer {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn moving(&self) -> bool {
        self.manifest.moving
    }
    pub(crate) fn verify(&self) -> bool {
        self.manifest.verify
    }
    pub(crate) fn target(&self) -> String {
        self.manifest.destination.display()
    }
    pub(crate) fn count(&self) -> usize {
        self.remaining.len()
    }
    pub(crate) fn excluded(&self) -> usize {
        self.manifest.roots.len() - self.count()
    }
    pub(crate) fn source(&self, index: usize) -> String {
        self.manifest.roots[self.remaining[index]].source.display()
    }
    pub(crate) fn request(&self, known: &[Endpoint]) -> Result<Request, TransferError> {
        let sources = self
            .remaining
            .iter()
            .map(|&index| self.manifest.roots[index].source.resolve(known))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Request {
            sources,
            destination: self.manifest.destination.resolve(known)?,
            kind: if self.moving() {
                TransferKind::Move
            } else {
                TransferKind::Copy
            },
            verify: self.verify(),
            placement: self.manifest.placement.clone(),
        })
    }
    pub(crate) fn discard(self) -> Result<String, TransferError> {
        journal::reopen(&self)?.remove()?;
        Ok(text!("Запись очереди удалена. Файлы не изменены.").into())
    }
}

pub(super) struct Receipt {
    record: Option<journal::Record>,
    cleanup: Option<service::Dispatch>,
    restored: bool,
    defer: Option<Deferral>,
    indices: HashMap<Location, usize>,
}

impl Receipt {
    fn new(record: journal::Record, cleanup: service::Dispatch, restored: bool) -> Self {
        Self {
            record: Some(record),
            cleanup: Some(cleanup),
            restored,
            defer: None,
            indices: HashMap::new(),
        }
    }

    pub(super) fn check(
        &mut self,
        plan: &[TransferItem],
        destination: &Location,
        kind: TransferKind,
        progress: &mut Progress,
    ) -> Result<(), TransferError> {
        let record = self.record.as_ref().ok_or_else(invalid)?;
        let manifest = &record.manifest;
        if (kind == TransferKind::Move) != manifest.moving
            || Saved::encode(destination)? != manifest.destination
            || versions::directory(destination)? != manifest.directory
            || plan.len() != record.remaining.len()
        {
            return Err(stale());
        }
        let mut available = BTreeMap::new();
        for &idx in &record.remaining {
            let item = &manifest.roots[idx];
            let encoded = serde_json::to_vec(&item.source).map_err(|_| invalid())?;
            if available.insert(encoded, idx).is_some() {
                return Err(invalid());
            }
        }
        let mut budget = versions::Budget::default();
        for item in plan {
            progress.checkpoint()?;
            let key = serde_json::to_vec(&Saved::encode(&item.original)?).map_err(|_| invalid())?;
            let index = available.remove(&key).ok_or_else(stale)?;
            if self.restored
                && versions::item(item, destination, progress, &mut budget)?
                    != manifest.roots[index].evidence
            {
                return Err(stale());
            }
            self.indices.insert(item.original.clone(), index);
        }
        Ok(())
    }

    pub(super) fn claim(
        &mut self,
        item: &TransferItem,
        destination: &Location,
        progress: &mut Progress,
    ) -> Result<(), TransferError> {
        let index = self.indices.remove(&item.original).ok_or_else(stale)?;
        let record = self.record.as_mut().ok_or_else(invalid)?;
        if versions::directory(destination)? != record.manifest.directory
            || versions::item(
                item,
                destination,
                progress,
                &mut versions::Budget::default(),
            )? != record.manifest.roots[index].evidence
        {
            return Err(stale());
        }
        progress.checkpoint()?;

        // Version checks can take a long time over SFTP. Verify the disk
        // again before making this entry ineligible for queue recovery.
        if let Some(guard) = &record.manifest.placement {
            guard.check_space(item, destination)?;
        }
        record.claim(index)
    }
}

impl Drop for Receipt {
    fn drop(&mut self) {
        if let Some(record) = self.record.take()
            && let Some(dispatch) = self.cleanup.take()
        {
            let retain = std::thread::panicking()
                || self.defer.as_ref().is_some_and(Deferral::retained)
                || (self.restored && !record.remaining.is_empty());
            dispatch.cleanup(record, retain);
        }
    }
}
