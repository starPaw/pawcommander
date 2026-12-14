//! Read metadata only on the already authenticated profile route.
//! Never open a connection, consult credentials or post an auth prompt.
use super::{sftp::lock_sessions, Location};
use crate::{i18n::text, operations::TransferError};
use std::sync::{Arc, Weak};

#[derive(Clone)]
pub(crate) struct Connected(Weak<ssh2::Session>);
impl PartialEq for Connected {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}
impl Eq for Connected {}

pub(crate) fn probe(location: &Location) -> Result<Option<Connected>, TransferError> {
    let Location::Sftp { endpoint, path } = location else {
        return Ok(None);
    };
    let session = lock_sessions(endpoint)?.get(endpoint).cloned();
    let Some(session) = session else {
        return Ok(None);
    };
    let unavailable = || {
        TransferError::from(text!(
            "Нет ответа SFTP или доступа к папке. Проверьте сеанс вручную."
        ))
    };
    let channel = session.sftp().map_err(|_| unavailable())?;
    if !channel.stat(path).map_err(|_| unavailable())?.is_dir() {
        return Err(unavailable());
    }
    let current = lock_sessions(endpoint)?;
    Ok(current
        .get(endpoint)
        .filter(|live| Arc::ptr_eq(&session, live))
        .map(|live| Connected(Arc::downgrade(live))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sync_events_do_not_open_a_missing_session() {
        let path = Location::Sftp {
            endpoint: crate::vfs::Endpoint {
                host: "no-session.invalid".into(),
                port: 65534,
                user: "sync-probe".into(),
                key: None,
                jump: None,
            },
            path: "/test".into(),
        };
        assert!(probe(&path).unwrap().is_none());
    }
}
