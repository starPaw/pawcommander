//! Scope every SFTP call, including staging, rollback and version capture, to
//! the already authenticated SSH session. Never reconnect midway through a job.
use super::{cached_channel, lock_sessions, Endpoint, Session};
use crate::{i18n::text, operations::TransferError};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, sync::Arc};

struct Pinned {
    endpoint: Endpoint,
    session: Arc<Session>,
}

thread_local! {
    static CURRENT: RefCell<Option<Pinned>> = const { RefCell::new(None) };
}

fn disconnected() -> TransferError {
    text!("Подключитесь к исходному серверу SFTP и повторите сверку.").into()
}

pub(super) fn channel(endpoint: &Endpoint) -> Option<Result<ssh2::Sftp, TransferError>> {
    CURRENT.with_borrow(|slot| {
        let pinned = slot.as_ref()?;
        Some(if endpoint == &pinned.endpoint {
            cached_channel(endpoint, &pinned.session)
                .and_then(|state| state.ready().ok_or_else(disconnected))
        } else {
            Err(disconnected())
        })
    })
}

pub(in crate::vfs) fn run<T>(
    endpoint: &Endpoint,
    expected: Option<[u8; 32]>,
    work: impl FnOnce([u8; 32]) -> Result<T, TransferError>,
) -> Result<T, TransferError> {
    let session = lock_sessions(endpoint)?
        .get(endpoint)
        .cloned()
        .ok_or_else(disconnected)?;
    if !session.authenticated() {
        return Err(disconnected());
    }
    let (key, _) = session.host_key().ok_or_else(disconnected)?;
    let server = Sha256::digest(key).into();
    if expected.is_some_and(|known| known != server) {
        return Err(text!(
            "Отпечаток сервера изменился. Офлайн-копия сохранена, отправка заблокирована."
        )
        .into());
    }
    struct Reset(Option<Pinned>);
    impl Drop for Reset {
        fn drop(&mut self) {
            CURRENT.replace(self.0.take());
        }
    }
    let _reset = Reset(CURRENT.replace(Some(Pinned {
        endpoint: endpoint.clone(),
        session,
    })));
    work(server)
}
