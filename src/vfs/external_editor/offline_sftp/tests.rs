use super::*;
use crate::vfs::JumpHost;
use std::os::unix::fs::{symlink, PermissionsExt};

fn endpoint() -> Endpoint {
    Endpoint {
        host: "offline.invalid".into(),
        port: 2222,
        user: "fixture".into(),
        key: Some("/SECRET_PRIVATE_KEY_PATH".into()),
        jump: Some(Box::new(JumpHost {
            host: "secret-proxy.invalid".into(),
            port: 22,
            user: "proxy-user".into(),
            key: Some("/SECRET_PROXY_KEY".into()),
        })),
    }
}

fn row() -> Record {
    Record {
        account: Account::from(&endpoint()),
        server: [1; 32],
        remote: "/folder/český файл.txt".into(),
        slot: "edit-Aa01Bb".into(),
        folder_id: 3,
        base: [2; 32],
    }
}

fn root(temp: &tempfile::TempDir) -> PathBuf {
    fs::canonicalize(temp.path())
        .unwrap()
        .join("PawCommander/Offline SFTP")
}

fn make_copy(root: &Path) -> Record {
    prepare(root).unwrap();
    let mut record = row();
    let folder = root.join(&record.slot);
    ensure(&folder, true).unwrap();
    record.folder_id = directory(&folder, true).unwrap();
    fs::write(record.local(root), b"local data").unwrap();
    record
}

#[test]
fn editor_save_during_sftp_read_invalidates_the_comparison() {
    let temp = tempfile::tempdir().unwrap();
    let folder = root(&temp);
    let record = make_copy(&folder);
    let file = record.local(&folder);
    let source = Location::Local(file.clone());
    let remote = Location::Local(folder.join("fixture-server"));
    fs::write(remote.path(), b"local data").unwrap();
    let result = compared_pair(&source, &mut Progress::default(), |progress| {
        let old = Revision::read(&remote, progress)?;
        fs::write(&file, b"newer data").unwrap();
        Ok(old)
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&file).unwrap(), b"newer data");
    assert_eq!(fs::read(remote.path()).unwrap(), b"local data");
}

#[test]
fn three_way_content_comparison_covers_convergence_and_divergence() {
    let (a, b, c) = ([1; 32], [2; 32], [3; 32]);
    assert_eq!(difference(a, a, a), Difference::Equal);
    assert_eq!(difference(a, b, b), Difference::Equal);
    assert_eq!(difference(a, b, a), Difference::Local);
    assert_eq!(difference(a, a, c), Difference::Server);
    assert_eq!(difference(a, b, c), Difference::Conflict);
}

#[test]
fn profile_round_trip_excludes_authentication_material_and_proxy() {
    let record = row();
    let encoded = ron::to_string(&record).unwrap();
    for secret in ["SECRET", "proxy", "jump", "key:", "password", "passphrase"] {
        assert!(!encoded.contains(secret));
    }
    let restored: Record = ron::from_str(&encoded).unwrap();
    assert_eq!(restored, record);
    assert!(restored.valid());
    let mut connected = endpoint();
    connected.key = None;
    connected.jump = None;
    assert!(restored.matches(&connected));
    assert_eq!(
        restored.target(&connected).unwrap().sftp_endpoint(),
        Some(&connected)
    );
    for wrong in [
        Endpoint {
            user: "other".into(),
            ..connected.clone()
        },
        Endpoint {
            port: 22,
            ..connected.clone()
        },
        Endpoint {
            host: "elsewhere".into(),
            ..connected.clone()
        },
    ] {
        assert!(restored.target(&wrong).is_err());
    }
}

#[test]
fn malformed_profile_paths_cannot_redirect_a_copy() {
    let mut record = row();
    for name in [
        "../escape",
        "/absolute",
        "edit-..",
        "edit-123456/x",
        "edit-",
        "edit-abcdef\0",
    ] {
        record.slot = name.into();
        assert!(!record.valid());
    }
    let mut record = row();
    for path in [
        "/",
        "../name",
        "/a/../b",
        "/a/./b",
        "/a//b",
        "/name/",
        "/bad\0name",
    ] {
        record.remote = path.into();
        assert!(!record.valid(), "{path:?}");
    }
}

#[test]
fn private_root_refuses_links_and_exposed_directories() {
    let temp = tempfile::tempdir().unwrap();
    let root = root(&temp);
    prepare(&root).unwrap();
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(prepare(&root).is_err());
    let other = root.with_file_name("other");
    fs::rename(&root, &other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(other, &root).unwrap();
    assert!(prepare(&root).is_err());
}

#[test]
fn editor_atomic_save_is_allowed_but_replacing_the_folder_is_not() {
    let temp = tempfile::tempdir().unwrap();
    let root = root(&temp);
    let record = make_copy(&root);
    let path = record.local(&root);
    let replacement = path.with_file_name("replacement");
    fs::write(&replacement, b"atomic save").unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(record.verify_copy(&root).is_ok());
    let folder = root.join(&record.slot);
    fs::rename(&folder, root.join("original")).unwrap();
    ensure(&folder, true).unwrap();
    fs::write(&path, b"swapped").unwrap();
    assert!(record.verify_copy(&root).is_err());
}

#[test]
fn local_aliases_missing_and_non_regular_copies_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = root(&temp);
    let record = make_copy(&root);
    let path = record.local(&root);
    let other = path.with_file_name("other");
    fs::rename(&path, &other).unwrap();
    assert!(record.verify_copy(&root).is_err());
    symlink(&other, &path).unwrap();
    assert!(record.verify_copy(&root).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&other, &path).unwrap();
    assert!(record.verify_copy(&root).is_err());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(record.verify_copy(&root).is_err());
    assert_eq!(fs::read(other).unwrap(), b"local data");
}

#[test]
fn disconnected_checks_are_read_only_and_never_request_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let root = root(&temp);
    let record = make_copy(&root);
    let path = record.local(&root);
    assert!(record
        .compare(&root, &endpoint(), &mut Progress::default())
        .is_err());
    assert!(
        offline_session::run(&endpoint(), None, |_| -> Result<(), TransferError> {
            panic!("no authenticated session")
        })
        .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), b"local data");
}

#[test]
fn cancellation_and_invalid_batches_do_not_create_a_store() {
    let temp = tempfile::tempdir().unwrap();
    let root = root(&temp);
    let source = row().target(&endpoint()).unwrap();
    for list in [
        Vec::new(),
        vec![source.clone(); MAX_SELECTION + 1],
        vec![source.clone(), Location::Local(root.clone())],
    ] {
        assert!(download(list, &root, &mut Progress::default(), |_| panic!()).is_err());
    }
    let mut progress = Progress::default();
    progress.cancellation().request();
    assert!(matches!(
        download(vec![source], &root, &mut progress, |_| panic!()),
        Err(TransferError::Cancelled)
    ));
    assert!(!root.exists());
}

// Called by the disposable loopback OpenSSH integration fixture only.
pub(in crate::vfs) fn openssh(local: &Location, remote: &Location) {
    use crate::vfs::{
        protection::{Gate, Root},
        sftp_access::Access,
        versions,
    };
    use std::{thread, time::Duration};
    let temp = tempfile::tempdir_in(local.path()).unwrap();
    let server = tempfile::tempdir_in(remote.path()).unwrap();
    let root = root(&temp);
    let directory = remote.with_path(fs::canonicalize(server.path()).unwrap());
    let source = directory.join("offline.txt");
    let second = directory.join("unchanged.txt");
    fs::write(source.path(), b"original").unwrap();
    fs::write(second.path(), b"second").unwrap();
    for path in [source.path(), second.path()] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let endpoint = remote.sftp_endpoint().unwrap();
    let mut access = Access::default();
    access.set(Account::from(endpoint), true);
    let mut rows = Vec::new();
    access
        .run(|| {
            download(
                vec![source.clone(), second.clone()],
                &root,
                &mut Progress::default(),
                |r| rows.push(r),
            )
        })
        .unwrap();
    assert_eq!(rows.len(), 2);
    let row: Record = ron::from_str(&ron::to_string(&rows[0]).unwrap()).unwrap();
    let copy = row.local(&root);
    assert_eq!(fs::read(&copy).unwrap(), b"original");
    assert_eq!(fs::metadata(&copy).unwrap().mode() & 0o077, 0);
    let review = || {
        row.compare(&root, endpoint, &mut Progress::default())
            .unwrap()
    };
    assert_eq!(review().difference(), Difference::Equal);
    let mut invalid = row.clone();
    invalid.server[0] ^= 1;
    assert!(invalid
        .compare(&root, endpoint, &mut Progress::default())
        .is_err());
    fs::write(&copy, b"mine!!!!").unwrap();
    assert_eq!(review().difference(), Difference::Local);
    assert!(access
        .run(|| review().publish(&root, &mut Progress::default()))
        .is_err());
    let rule = Root::capture(directory.clone(), &mut Progress::default()).unwrap();
    let mut progress = Progress::default();
    let questions = Gate::attach(&mut progress, &[rule], false, || {});
    let decline = thread::spawn(move || {
        let prompt = questions.recv_timeout(Duration::from_secs(10)).unwrap();
        prompt.reply.send(false).unwrap();
    });
    assert!(matches!(
        review().publish(&root, &mut progress),
        Err(TransferError::Cancelled)
    ));
    decline.join().unwrap();
    let stale = review();
    fs::write(&copy, b"lateedit").unwrap();
    assert!(stale.publish(&root, &mut Progress::default()).is_err());
    assert_eq!(fs::read(source.path()).unwrap(), b"original");
    let stale = review();
    let mtime = fs::metadata(source.path()).unwrap().modified().unwrap();
    fs::write(source.path(), b"replaced").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(source.path())
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(mtime))
        .unwrap();
    assert!(stale.publish(&root, &mut Progress::default()).is_err());
    assert_eq!(review().difference(), Difference::Conflict);
    assert!(review().publish(&root, &mut Progress::default()).is_err());
    let other = access
        .run(|| review().keep_both(&root, &mut Progress::default()))
        .unwrap();
    assert_ne!(other.local(&root), copy);
    assert_eq!(fs::read(other.local(&root)).unwrap(), b"replaced");
    assert_eq!(fs::read(&copy).unwrap(), b"lateedit");
    assert_eq!(fs::read(source.path()).unwrap(), b"replaced");
    fs::write(&copy, b"original").unwrap();
    assert_eq!(review().difference(), Difference::Server);
    fs::write(&copy, b"replaced").unwrap();
    let equal = review();
    assert!(equal.can_accept());
    fs::write(&copy, b"still editing").unwrap();
    assert!(equal.agreed(&root, &mut Progress::default()).is_err());
    fs::write(&copy, b"replaced").unwrap();
    let equal = review();
    fs::write(source.path(), b"later on server").unwrap();
    assert!(equal.agreed(&root, &mut Progress::default()).is_err());
    assert_eq!(fs::read(&copy).unwrap(), b"replaced");
    fs::write(source.path(), b"replaced").unwrap();
    let equal = review();
    fs::write(&copy, b"both advanced").unwrap();
    fs::write(source.path(), b"both advanced").unwrap();
    assert!(equal.agreed(&root, &mut Progress::default()).is_err());
    fs::write(&copy, b"replaced").unwrap();
    fs::write(source.path(), b"replaced").unwrap();
    let accepted = access
        .run(|| review().agreed(&root, &mut Progress::default()))
        .unwrap();
    assert_eq!(accepted.base, other.base);
    assert!(!accepted
        .compare(&root, endpoint, &mut Progress::default())
        .unwrap()
        .can_accept());
    fs::write(other.local(&root), b"merged").unwrap();
    let store = root.with_file_name("versions");
    let checked = other
        .compare(&root, endpoint, &mut Progress::default())
        .unwrap();
    let mut progress = Progress::default();
    let (sent, _) = versions::run(true, Some(store.clone()), progress.cancellation(), || {
        checked.publish(&root, &mut progress)
    })
    .unwrap();
    assert_eq!(fs::read(source.path()).unwrap(), b"merged");
    assert_eq!(fs::read(&copy).unwrap(), b"replaced");
    let history = versions::scan(&store, 0, 0, None, &mut Progress::default()).unwrap();
    assert_eq!(history.rows.len(), 1);
    assert_eq!(history.rows[0].size, 8);
    assert_eq!(
        sent.compare(&root, endpoint, &mut Progress::default())
            .unwrap()
            .difference(),
        Difference::Equal
    );
    let alias = directory.join("alias");
    symlink(source.path(), alias.path()).unwrap();
    let mut done = 0;
    assert!(
        download(vec![second, alias], &root, &mut Progress::default(), |_| {
            done += 1
        })
        .is_err()
    );
    assert_eq!(done, 1);
    fs::remove_file(source.path()).unwrap();
    assert!(sent
        .compare(&root, endpoint, &mut Progress::default())
        .is_err());
    assert_eq!(fs::read(sent.local(&root)).unwrap(), b"merged");
}

#[test]
fn send_snapshot_is_immutable_after_an_editor_save() {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("approved");
    fs::write(&source, b"approved").unwrap();
    let digest = Sha256::digest(b"approved").into();
    let (mut frozen, size) = freeze(
        &source,
        fs::File::open(&source).unwrap(),
        8,
        digest,
        &mut Progress::default(),
    )
    .unwrap();
    fs::write(&source, b"new data").unwrap();
    let mut bytes = Vec::new();
    frozen.read_to_end(&mut bytes).unwrap();
    assert_eq!(size, 8);
    assert_eq!(bytes, b"approved");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    assert!(freeze(
        &source,
        fs::File::open(&source).unwrap(),
        8,
        digest,
        &mut Progress::default()
    )
    .is_err());
    assert_eq!(fs::read(&source).unwrap(), b"new data");
}

#[test]
fn short_or_stopped_snapshots_leave_no_staging_files() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("file");
    let mut progress = Progress::default();
    assert!(freeze(&source, b"short".as_slice(), 6, [1; 32], &mut progress).is_err());
    progress.cancellation().request();
    assert!(matches!(
        freeze(&source, b"a".as_slice(), 1, [1; 32], &mut progress),
        Err(TransferError::Cancelled)
    ));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}
