//! Per-account write restrictions for PawCommander's macOS SFTP client.
//! The queue owns this policy. It is intentionally independent of cached SSH
//! sessions, authentication material, app language and environment labels.

use super::{Endpoint, Location};
use crate::{file_error::MutationError, operations::TransferError};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::BTreeSet, net::IpAddr, sync::Arc};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Account {
    host: String,
    port: u16,
    user: String,
}

fn server(host: &str) -> String {
    let host = host.trim_end_matches('.');
    host.parse::<IpAddr>().map_or_else(
        |_| host.to_ascii_lowercase(),
        |ip| ip.to_canonical().to_string(),
    )
}

impl From<&Endpoint> for Account {
    fn from(endpoint: &Endpoint) -> Self {
        Self {
            host: server(endpoint.host_name()),
            port: endpoint.port,
            user: endpoint.user.clone(),
        }
    }
}

impl Account {
    fn valid(&self) -> bool {
        !self.host.is_empty()
            && self.host == server(&self.host)
            && !self.user.is_empty()
            && self.port != 0
    }

    pub(crate) fn label(&self) -> String {
        format!("{}@{} · {}", self.user, self.host, self.port)
    }
}

// A damaged setting defaults to read-only for *every* account. Repair by
// explicitly enabling a single account never silently unlocks another one.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    read_only_by_default: bool,
    exceptions: BTreeSet<Account>,
}

#[derive(Clone, Default)]
pub(crate) struct Access {
    rules: Arc<Rules>,
    damaged: bool,
}

impl Access {
    pub(crate) fn load(value: Option<&str>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        match ron::from_str::<Rules>(value) {
            Ok(rules) if rules.exceptions.iter().all(Account::valid) => Self {
                rules: Arc::new(rules),
                damaged: false,
            },
            _ => Self {
                rules: Arc::new(Rules {
                    read_only_by_default: true,
                    ..Default::default()
                }),
                damaged: true,
            },
        }
    }

    pub(crate) fn saved(&self) -> Option<String> {
        if self.damaged {
            return None;
        }
        ron::to_string(self.rules.as_ref()).ok()
    }

    pub(crate) fn damaged(&self) -> bool {
        self.damaged
    }

    pub(crate) fn restricted(&self, endpoint: &Endpoint) -> bool {
        let rules = &self.rules;
        if rules.exceptions.is_empty() {
            return rules.read_only_by_default;
        }
        rules.read_only_by_default ^ rules.exceptions.contains(&Account::from(endpoint))
    }

    pub(crate) fn blocks(&self, location: &Location) -> bool {
        location
            .sftp_endpoint()
            .is_some_and(|endpoint| self.restricted(endpoint))
    }

    pub(crate) fn set(&mut self, account: Account, read_only: bool) {
        let rules = Arc::make_mut(&mut self.rules);
        if read_only == rules.read_only_by_default {
            rules.exceptions.remove(&account);
        } else {
            rules.exceptions.insert(account);
        }
        self.damaged = false;
    }

    /// Called on the worker, never on the UI thread. Guard every SFTP write,
    /// including recovery, metadata and staging helpers that have no Progress.
    /// No state is installed on libssh2's connection cache or proxy threads.
    pub(crate) fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Reset(Access);
        impl Drop for Reset {
            fn drop(&mut self) {
                CURRENT.replace(std::mem::take(&mut self.0));
            }
        }
        let _reset = Reset(CURRENT.replace(self.clone()));
        work()
    }
}

thread_local! {
    static CURRENT: RefCell<Access> = RefCell::default();
}

pub(super) fn checking_writes() -> bool {
    CURRENT.with_borrow(|access| {
        access.rules.read_only_by_default || !access.rules.exceptions.is_empty()
    })
}

pub(super) fn require_write(path: &Location) -> Result<(), TransferError> {
    if path.remote() && CURRENT.with_borrow(|access| access.blocks(path)) {
        return Err(MutationError::ReadOnlySftp(path.clone()).into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        file_error::Failure,
        fs_ops::TransferKind,
        operations::Progress,
        vfs::{
            self,
            protection::{Change, Gate},
            JumpHost,
        },
    };

    fn endpoint() -> Endpoint {
        Endpoint {
            user: "User".into(),
            host: "Host.Example.".into(),
            port: 2222,
            jump: None,
            key: Some("/SECRET_KEY".into()),
        }
    }

    fn server_folder() -> Location {
        Location::Sftp {
            endpoint: endpoint(),
            path: "/dir".into(),
        }
    }

    fn locked() -> Access {
        let mut policy = Access::default();
        policy.set(Account::from(&endpoint()), true);
        policy
    }

    fn denied(error: &TransferError) -> bool {
        matches!(error, TransferError::Failed(Failure::Mutation(reason)) if matches!(reason.as_ref(), MutationError::ReadOnlySftp(_)))
    }

    #[test]
    fn read_only_follows_the_account_not_keys_jump_or_path() {
        let encoded = locked().saved().unwrap();
        assert!(!encoded.contains("SECRET_KEY"));
        assert!(!encoded.contains("/dir"));
        let policy = Access::load(Some(&encoded));
        assert!(policy.blocks(&server_folder().join("elsewhere")));
        assert!(!policy.blocks(&Location::Local("/dir".into())));
        let mut other = endpoint();
        other.host = "host.example".into();
        other.key = None;
        other.jump = Some(Box::new(JumpHost {
            user: "other".into(),
            host: "relay".into(),
            port: 22,
            key: None,
        }));
        assert!(policy.restricted(&other));
        other.port = 22;
        assert!(!policy.restricted(&other));
        other.port = 2222;
        other.user = "user".into();
        assert!(!policy.restricted(&other));
        let mut address = endpoint();
        address.host = "[2001:0db8::1]".into();
        let ip = Account::from(&address);
        address.host = "2001:db8:0:0::1".into();
        assert_eq!(ip, Account::from(&address));
    }

    #[test]
    fn read_only_damage_fails_closed_and_an_explicit_unlock_is_narrow() {
        let mut policy = Access::load(Some("bad data"));
        assert!(policy.damaged());
        assert!(policy.saved().is_none());
        assert!(policy.restricted(&endpoint()));
        policy.set(Account::from(&endpoint()), false);
        let policy = Access::load(policy.saved().as_deref());
        assert!(!policy.restricted(&endpoint()));
        let mut other = endpoint();
        other.port += 1;
        assert!(policy.restricted(&other));
    }

    #[test]
    fn read_only_blocks_before_confirmation_or_a_network_request() {
        let folder = server_folder();
        let file = folder.join("source");
        let local = Location::Local("/destination".into());
        locked().run(|| {
            let mut progress = Progress::default();
            let _events = Gate::attach(&mut progress, &[], true, || panic!("unexpected approval"));
            for change in [
                Change::Move(file.clone(), local.clone()),
                Change::Move(local.clone(), file.clone()),
                Change::Delete(file.clone()),
                Change::Replace(file.clone()),
            ] {
                assert!(denied(&progress.authorize([change]).unwrap_err()));
            }
            assert!(denied(
                &vfs::create_directory(&folder, "child").unwrap_err()
            ));
            assert!(denied(&vfs::rename_entry(&file, "different").unwrap_err()));
            assert!(denied(
                &vfs::create_checksum_manifest(&folder, "files.sha256", &[], &mut progress)
                    .unwrap_err()
            ));
            assert!(denied(
                &vfs::trash_entries_with_progress(std::slice::from_ref(&file), &mut progress)
                    .unwrap_err()
                    .error
            ));
            for (source, destination, kind) in [
                (&file, &local, TransferKind::Move),
                (&local, &folder, TransferKind::Move),
                (&local, &folder, TransferKind::Copy),
            ] {
                let error = vfs::transfer_with_conflicts(
                    std::slice::from_ref(source),
                    destination,
                    kind,
                    &mut progress,
                    |_| panic!("unexpected conflict"),
                    |_, _| panic!("unexpected move"),
                )
                .unwrap_err();
                assert!(denied(&error.error));
                assert_eq!(error.summary.completed, 0);
            }
        });
        assert!(require_write(&file).is_ok());
    }

    #[test]
    fn read_only_worker_scope_does_not_leak_or_survive_unwinding() {
        let folder = server_folder();
        let policy = locked();
        let interrupted = std::panic::catch_unwind(|| {
            policy.run(|| {
                assert!(require_write(&folder).is_err());
                std::thread::scope(|scope| {
                    scope.spawn(|| assert!(require_write(&folder).is_ok()));
                });
                panic!("worker interrupted");
            });
        });
        assert!(interrupted.is_err());
        assert!(require_write(&folder).is_ok());
    }
}
