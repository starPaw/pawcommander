use super::*;
use crate::{operations::Cancellation, vfs::JumpHost};
use std::{fs, os::unix::fs::symlink, path::Path, sync::Mutex};

fn disconnected() -> Server {
    Server {
        endpoint: Endpoint {
            host: "fixture.invalid".into(),
            port: 2222,
            user: "reader".into(),
            key: Some("/secret-key".into()),
            jump: Some(Box::new(JumpHost {
                host: "via.invalid".into(),
                port: 22,
                user: "proxy".into(),
                key: Some("/secret-jump".into()),
            })),
        },
        session: Weak::new(),
    }
}

#[test]
fn finished_servers_are_rechecked_in_column_order_after_the_slowest_finishes() {
    let mut stale = matrix::Snapshot::new();
    stale.insert(PathBuf::from("obsolete"), Value::Folder);
    let mut live = matrix::Snapshot::new();
    live.insert(PathBuf::new(), Value::Folder);
    let mut results = vec![
        Ok(stale),
        Ok(live),
        Err(Problem::Missing),
        Err(Problem::Denied),
    ];
    let mut updates = Vec::new();
    recheck_sessions(
        &mut results,
        |index| index == 1,
        |i, state| updates.push((i, state)),
    );
    let offline = Status::Failed(Problem::Offline);
    assert_eq!(updates, vec![(0, offline), (2, offline)]);
    let report = Report::build(results, || false).unwrap();
    assert_eq!(
        report.states,
        vec![
            offline,
            Status::Ready(1),
            offline,
            Status::Failed(Problem::Denied)
        ]
    );
    assert_eq!(report.rows.len(), 1);
    assert_eq!(report.rows[0].difference, Difference::Unverified);
    assert_eq!(
        report.rows[0].cells,
        vec![None, Some(Value::Folder), None, None]
    );
}

#[test]
fn labels_hide_both_private_keys_and_tab_hints_require_the_exact_route() {
    let server = disconnected();
    let label = server.label();
    assert!(!label.contains("secret"));
    assert!(label.contains("reader@fixture.invalid") && label.contains("proxy@via.invalid"));
    let endpoint = server.endpoint.clone();
    let tabs = [
        Location::Sftp {
            endpoint: Endpoint {
                jump: None,
                ..endpoint.clone()
            },
            path: "/other".into(),
        },
        Location::Sftp {
            endpoint,
            path: "/exact".into(),
        },
    ];
    assert_eq!(server.tab_path(&tabs), Some("/exact"));
}

#[test]
fn group_paths_must_be_absolute_and_unambiguous() {
    for path in ["/", "/data/test", "/обмен/abc 1"] {
        assert!(valid_path(path));
    }
    for path in [
        "", "relative", "/a/", "/./b", "/../a", "/b//c", "/a\\b", "/a\nb", "/\0?",
    ] {
        assert!(!valid_path(path));
    }
    assert!(!valid_path(&"/long".repeat(129)));
    assert!(!valid_path(&format!("/{}", "a".repeat(4096))));
}

#[test]
fn lost_session_and_pre_cancel_never_attempt_to_reconnect() {
    let server = disconnected();
    let cancel = Cancellation::default();
    assert_eq!(
        reader::observe(&server, Path::new("/"), &cancel),
        Err(Problem::Offline)
    );
    cancel.request();
    assert_eq!(
        reader::observe(&server, Path::new("/"), &cancel),
        Err(Problem::Stopped)
    );
    let (mut progress, _) = Progress::tracked();
    assert!(compare(
        vec![(server.clone(), "/".into()), (server, "/".into())],
        &mut progress,
        |_, _| panic!()
    )
    .is_err());
}

// Invoked by the two-server disposable OpenSSH suite, including internal-sftp -R.
pub(in crate::vfs) fn sftp_group(input: &Location, output: &Location) {
    let servers = available().unwrap();
    let choose = |loc: &Location| {
        servers
            .iter()
            .find(|s| Some(&s.endpoint) == loc.sftp_endpoint())
            .unwrap()
            .clone()
    };
    let left = choose(input);
    let right = choose(output);
    let a = tempfile::tempdir_in(input.path()).unwrap();
    let b = tempfile::tempdir_in(output.path()).unwrap();
    for dir in [a.path(), b.path()] {
        fs::create_dir(dir.join("nested")).unwrap();
        fs::write(dir.join("nested/é"), b"identical").unwrap();
        symlink("nested", dir.join("shortcut")).unwrap();
    }
    fs::write(a.path().join("diff"), b"one").unwrap();
    fs::write(b.path().join("diff"), b"two").unwrap();
    fs::write(a.path().join("unique"), b"only").unwrap();
    let run = |first: PathBuf, second: PathBuf| {
        let (mut progress, _) = Progress::tracked();
        let updates = Mutex::new(Vec::new());
        let report = compare(
            vec![(left.clone(), first), (right.clone(), second)],
            &mut progress,
            |i, state| updates.lock().unwrap().push((i, state)),
        )
        .unwrap();
        let mut states = updates.into_inner().unwrap();
        states.sort_by_key(|(i, _)| *i);
        assert_eq!(states, [(0, report.states[0]), (1, report.states[1])]);
        report
    };
    let report = run(a.path().into(), b.path().into());
    assert_eq!(report.states, [Status::Ready(6), Status::Ready(5)]);
    assert_eq!(report.differences.len(), 2);
    assert_eq!(report.rows[1].difference, Difference::Changed);
    assert_eq!(report.rows.last().unwrap().difference, Difference::Partial);
    let file = run(a.path().join("nested/é"), b.path().join("nested/é"));
    assert_eq!(file.rows[0].difference, Difference::Same);
    let missing = run(a.path().join("diff"), b.path().join("absent"));
    assert_eq!(missing.states[1], Status::Failed(Problem::Missing));
    assert_eq!(missing.rows[0].difference, Difference::Partial);
    let unsafe_parent = run(a.path().join("diff"), b.path().join("shortcut/é"));
    assert_eq!(
        unsafe_parent.states[1],
        Status::Failed(Problem::UnsafeParent)
    );
    assert_eq!(unsafe_parent.rows[0].difference, Difference::Unverified);
    let mut stale = right.clone();
    stale.session = Weak::new();
    let (mut progress, _) = Progress::tracked();
    let offline = compare(
        vec![(left.clone(), a.path().into()), (stale, b.path().into())],
        &mut progress,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(
        offline.states,
        [Status::Ready(6), Status::Failed(Problem::Offline)]
    );
    assert_eq!(offline.rows[0].difference, Difference::Unverified);
    assert!(right.pinned().is_ok());
    progress.cancellation().request();
    assert!(matches!(
        compare(
            vec![(left, a.path().into()), (right, b.path().into())],
            &mut progress,
            |_, _| panic!()
        ),
        Err(TransferError::Cancelled)
    ));
    assert_eq!(fs::read(a.path().join("diff")).unwrap(), b"one");
    assert_eq!(fs::read(b.path().join("diff")).unwrap(), b"two");
    assert!(!b.path().join("absent").exists());
}
