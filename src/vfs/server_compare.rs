//! Compare only sessions explicitly chosen from the authenticated cache.
//! The normal file-operation channel can reconnect. Group reads must never
//! log in again, look up credentials or evict another job's session.
mod matrix;
mod reader;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::sftp_group;

use super::{sftp::sessions, Endpoint, Location};
use crate::{
    i18n::text,
    operations::{Progress, TransferError},
};
pub(crate) use matrix::{Difference, Problem, Report, Status, Value};
use ssh2::Session;
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
    thread,
};

pub(crate) const MAX_SERVERS: usize = 6;

#[derive(Clone)]
pub(crate) struct Server {
    endpoint: Endpoint,
    session: Weak<Session>,
}

impl Server {
    pub(crate) fn label(&self) -> String {
        let mut label = self.endpoint.label();
        if let Some(jump) = &self.endpoint.jump {
            label.push_str(" · ");
            label.push_str(&jump.label());
        }
        label.escape_debug().to_string()
    }

    pub(crate) fn tab_path<'a>(&self, tabs: &'a [Location]) -> Option<&'a str> {
        tabs.iter()
            .find(|location| location.sftp_endpoint() == Some(&self.endpoint))?
            .path()
            .to_str()
    }

    fn pinned(&self) -> Result<Arc<Session>, Problem> {
        let current = sessions()
            .lock()
            .map_err(|_| Problem::Offline)?
            .get(&self.endpoint)
            .cloned()
            .ok_or(Problem::Offline)?;
        if !self.session.ptr_eq(&Arc::downgrade(&current)) {
            return Err(Problem::Offline);
        }
        Ok(current)
    }
}

pub(crate) fn available() -> Result<Vec<Server>, &'static str> {
    let cache = sessions()
        .try_lock()
        .map_err(|_| text!("Список сеансов занят. Обновите список серверов."))?;
    let mut servers: Vec<_> = cache
        .iter()
        .map(|(endpoint, session)| Server {
            endpoint: endpoint.clone(),
            session: Arc::downgrade(session),
        })
        .collect();
    drop(cache);
    servers.sort_by(|a, b| a.endpoint.cmp(&b.endpoint));
    Ok(servers)
}

pub(crate) fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 4096
        && path.matches('/').count() <= 128
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && (path == "/"
            || path[1..]
                .split('/')
                .all(|segment| !matches!(segment, "" | "." | "..")))
}

// A fast server may finish long before the slowest one. Discard its
// observation (including a confirmed absence) if the selected session
// disappeared or the cache now contains a replacement for that endpoint.
fn recheck_sessions(
    observations: &mut [matrix::Observation],
    pinned: impl Fn(usize) -> bool,
    mut update: impl FnMut(usize, Status),
) {
    for (index, observation) in observations.iter_mut().enumerate() {
        if matrix::status(observation).comparable() && !pinned(index) {
            *observation = Err(Problem::Offline);
            update(index, Status::Failed(Problem::Offline));
        }
    }
}

pub(crate) fn compare(
    selected: Vec<(Server, PathBuf)>,
    progress: &mut Progress,
    update: impl Fn(usize, Status) + Sync,
) -> Result<Report, TransferError> {
    if !(2..=MAX_SERVERS).contains(&selected.len())
        || selected
            .iter()
            .any(|(_, path)| !path.to_str().is_some_and(valid_path))
    {
        return Err(
            text!("Выберите от двух до шести сеансов и укажите абсолютные пути SFTP.").into(),
        );
    }
    for (i, (server, _)) in selected.iter().enumerate() {
        if selected[..i]
            .iter()
            .any(|(other, _)| server.session.ptr_eq(&other.session))
        {
            return Err(text!("Каждый сеанс можно выбрать только один раз.").into());
        }
    }
    let cancel = progress.cancellation();
    cancel.check()?;
    let mut observations: Vec<_> = thread::scope(|scope| {
        let mut workers = Vec::with_capacity(selected.len());
        let publish = &update;
        for (index, (server, path)) in selected.iter().enumerate() {
            let stop = cancel.clone();
            workers.push(
                thread::Builder::new()
                    .name("pawcommander-sftp-compare".into())
                    .spawn_scoped(scope, move || {
                        let result = reader::observe(server, path, &stop);
                        publish(index, matrix::status(&result));
                        result
                    }),
            );
        }
        workers
            .into_iter()
            .map(|worker| {
                worker
                    .ok()
                    .and_then(|thread| thread.join().ok())
                    .unwrap_or(Err(Problem::Unreadable))
            })
            .collect()
    });
    cancel.check()?;
    recheck_sessions(
        &mut observations,
        |index| selected[index].0.pinned().is_ok(),
        update,
    );
    cancel.check()?;
    Report::build(observations, || cancel.is_requested()).map_err(|_| TransferError::Cancelled)
}
