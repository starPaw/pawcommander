use super::*;
use crate::{
    conflict::{Answer, Decision},
    fs_ops::TransferKind,
    vfs::{self, Endpoint},
};
use std::{fs, os::unix::fs::symlink, thread};

fn fixture() -> (tempfile::TempDir, Location, Root) {
    let temp = tempfile::tempdir().unwrap();
    let top = Location::Local(temp.path().canonicalize().unwrap());
    let folder = top.join("project/private");
    fs::create_dir_all(folder.join("deep").path()).unwrap();
    let root = Root::capture(folder, &mut Progress::default()).unwrap();
    (temp, top, root)
}

fn answer<T>(
    roots: &[Root],
    approve: bool,
    operation: impl FnOnce(&mut Progress) -> T,
) -> (T, Vec<Hit>) {
    let mut progress = Progress::default();
    let events = Gate::attach(&mut progress, roots, false, || {});
    let responder = thread::spawn(move || {
        let request = events.recv_timeout(Duration::from_secs(8)).unwrap();
        request.reply.send(approve).unwrap();
        request.hits
    });
    let outcome = operation(&mut progress);
    drop(progress);
    (outcome, responder.join().unwrap())
}

#[test]
fn checks_whole_components_descendants_and_ancestors_in_both_directions() {
    for (a, b) in [
        ("/a/b", "/a/b"),
        ("/a/b", "/a/b/c"),
        ("/a/b", "/a"),
        ("/", "/a"),
        ("/a/CAFÉ", "/A/cafe\u{301}/data"),
    ] {
        assert!(overlap(Path::new(a), Path::new(b)));
        assert!(overlap(Path::new(b), Path::new(a)));
    }
    assert!(!overlap(Path::new("/a/b"), Path::new("/a/bak")));
    assert!(!overlap(Path::new("/a/b"), Path::new("/a/x/b")));
    assert!(!valid(&Location::Local("relative".into())));
    assert!(!valid(&Location::Local("/a/../outside".into())));
}

#[test]
fn sftp_rules_survive_key_changes_and_do_not_cross_users_ports_or_local_space() {
    let remote = |host: &str, user: &str, port: u16, path: &str| Location::Sftp {
        endpoint: Endpoint {
            host: host.into(),
            user: user.into(),
            port,
            key: Some("/private/secret-key".into()),
            jump: None,
        },
        path: path.into(),
    };
    let folder = remote("example.invalid", "ann", 22, "/dir");
    let root = Root::from_saved(folder.clone(), folder).unwrap();
    assert!(root.selected.sftp_endpoint().unwrap().key.is_none());
    assert!(root.covers(&remote("EXAMPLE.INVALID", "ann", 22, "/dir/file")));
    assert!(!root.covers(&remote("example.invalid", "bob", 22, "/dir/file")));
    assert!(!root.covers(&remote("example.invalid", "ann", 2222, "/dir/file")));
    assert!(!root.covers(&Location::Local("/dir/file".into())));
}

#[test]
fn alias_and_protected_ancestor_are_checked_but_unrelated_siblings_are_not() {
    let (_temp, top, root) = fixture();
    let alias = top.join("alias");
    symlink(root.selected.path(), alias.path()).unwrap();
    let changes = [
        Change::Replace(alias.join("deep/child")),
        Change::Delete(top.join("project")),
        Change::Move(top.join("from"), root.selected.join("to")),
        Change::Delete(top.join("project/private-copy")),
    ];
    let (result, hits) = answer(&[root], false, |p| p.authorize(changes.clone()));
    assert!(matches!(result, Err(TransferError::Cancelled)));
    let found = hits.into_iter().map(|hit| hit.change).collect::<Vec<_>>();
    assert_eq!(found, changes[..3]);
}

#[test]
fn alias_retarget_while_approval_is_open_fails_closed() {
    let (_temp, top, root) = fixture();
    let alias = top.join("alias");
    symlink(root.selected.path(), alias.path()).unwrap();
    let mut progress = Progress::default();
    let events = Gate::attach(&mut progress, &[root], false, || {});
    let child = alias.join("child");
    let reply = thread::spawn(move || {
        let request = events.recv_timeout(Duration::from_secs(8)).unwrap();
        fs::remove_file(alias.path()).unwrap();
        symlink(top.path(), alias.path()).unwrap();
        request.reply.send(true).unwrap();
    });
    assert!(progress.authorize([Change::Delete(child)]).is_err());
    reply.join().unwrap();
}

#[test]
fn dropped_ui_invalid_settings_and_requested_stop_cannot_allow_a_rename() {
    let (_temp, top, root) = fixture();
    let from = top.join("project/private/original");
    fs::write(from.path(), "keep").unwrap();
    for case in 0..3 {
        let mut progress = Progress::default();
        let receiver = Gate::attach(&mut progress, std::slice::from_ref(&root), case == 1, || {});
        if case == 2 {
            progress.cancellation().request();
        }
        drop(receiver);
        assert!(vfs::rename_with_undo(&from, "new", &mut progress).is_err());
        assert_eq!(fs::read(from.path()).unwrap(), b"keep");
        assert!(!top.join("project/private/new").path().exists());
    }
}

#[test]
fn approving_a_rename_does_not_authorize_undo() {
    let (_temp, _top, root) = fixture();
    let from = root.selected.join("deep/original");
    fs::write(from.path(), "fixture").unwrap();
    let ((current, mut undo), hits) = answer(std::slice::from_ref(&root), true, |p| {
        let current = vfs::rename_with_undo(&from, "new", p).unwrap();
        (current, std::mem::take(&mut p.undo))
    });
    assert_eq!(hits[0].change, Change::Move(from.clone(), current.clone()));
    let (result, reverse) = answer(&[root], false, |p| undo.restore(p));
    assert!(matches!(result, Err(TransferError::Cancelled)));
    assert_eq!(
        reverse[0].change,
        Change::Move(current.clone(), from.clone())
    );
    assert!(!from.path().exists());
    assert_eq!(fs::read(current.path()).unwrap(), b"fixture");
}

#[test]
fn replace_all_conflicts_still_requires_a_separate_batch_decision_before_any_copy() {
    let (_temp, top, root) = fixture();
    let dest = root.selected.clone();
    let files = [top.join("a"), top.join("b")];
    for (name, source) in ["a", "b"].into_iter().zip(&files) {
        fs::write(source.path(), "new").unwrap();
        fs::write(dest.join(name).path(), "keep").unwrap();
    }
    let mut conflicts = 0;
    let (summary, hits) = answer(&[root], false, |progress| {
        vfs::transfer_with_conflicts(
            &files,
            &dest,
            TransferKind::Copy,
            progress,
            |_| {
                conflicts += 1;
                Ok(Answer {
                    decision: Decision::Replace,
                    apply_to_group: true,
                })
            },
            |_, _| unreachable!(),
        )
        .unwrap()
    });
    assert!(summary.cancelled && summary.completed == 0);
    assert_eq!(conflicts, 1);
    assert_eq!(hits.len(), 2);
    for name in ["a", "b"] {
        assert_eq!(fs::read(dest.join(name).path()).unwrap(), b"keep");
        assert_eq!(fs::read(top.join(name).path()).unwrap(), b"new");
    }
}

#[test]
fn refusing_a_move_into_a_protected_directory_does_not_publish_or_remove_any_item() {
    let (_temp, top, root) = fixture();
    let dest = root.selected.clone();
    let source = top.join("source");
    fs::write(source.path(), "kept").unwrap();
    let (summary, hits) = answer(&[root], false, |progress| {
        vfs::transfer_with_conflicts(
            std::slice::from_ref(&source),
            &dest,
            TransferKind::Move,
            progress,
            |_| unreachable!(),
            |_, _| unreachable!(),
        )
        .unwrap()
    });
    assert!(summary.cancelled && summary.completed == 0);
    assert_eq!(hits.len(), 1);
    assert_eq!(fs::read(source.path()).unwrap(), b"kept");
    assert!(!dest.join("source").path().exists());
}

#[test]
fn replacing_a_file_during_confirmation_never_authorizes_its_new_occupant() {
    let (_temp, top, root) = fixture();
    let source = root.selected.join("file");
    fs::write(source.path(), b"old").unwrap();
    let replacement = top.join("replacement");
    fs::write(replacement.path(), b"new").unwrap();
    let target = source.clone();
    let mut progress = Progress::default();
    let inbox = Gate::attach(&mut progress, &[root], false, || {});
    let responder = thread::spawn(move || {
        let request = inbox.recv_timeout(Duration::from_secs(8)).unwrap();
        fs::rename(replacement.path(), target.path()).unwrap();
        request.reply.send(true).unwrap();
    });
    let outcome = vfs::rename_with_undo(&source, "renamed", &mut progress);
    responder.join().unwrap();
    assert!(outcome.is_err());
    assert_eq!(fs::read(source.path()).unwrap(), b"new");
    assert!(!top.join("project/private/renamed").path().exists());
}

#[test]
fn batch_rename_requires_review_of_every_selected_change_together() {
    let (_temp, _top, root) = fixture();
    let inputs = [root.selected.join("a"), root.selected.join("b")];
    for file in &inputs {
        fs::write(file.path(), b"keep").unwrap();
    }
    let rules = vfs::BatchRenameRules {
        template: "changed-{stem}".into(),
        ..vfs::BatchRenameRules::default()
    };
    let plan = vfs::BatchRenamePreview::build(&inputs, &rules, &Cancellation::default()).unwrap();
    assert!(plan.can_apply());
    let (result, hits) = answer(&[root], false, |p| plan.apply(p));
    assert!(matches!(result, Err(TransferError::Cancelled)));
    assert_eq!(hits.len(), 2);
    for file in &inputs {
        assert_eq!(fs::read(file.path()).unwrap(), b"keep");
    }
}

#[test]
fn refusing_sync_replacement_preserves_every_original_before_any_copy() {
    let (_temp, top, root) = fixture();
    let dest = root.selected.join("deep");
    let source = top.join("source");
    fs::create_dir(source.path()).unwrap();
    fs::write(source.join("a").path(), "new").unwrap();
    fs::write(source.join("b").path(), "different file").unwrap();
    fs::write(dest.join("b").path(), "old").unwrap();
    let plan = vfs::SyncPlan::build(
        [source, dest.clone()],
        false,
        vfs::Exclusions::default(),
        &mut Progress::default(),
    )
    .unwrap();
    assert_eq!(plan.replacements, 1);
    let (report, hits) = answer(&[root], false, |p| plan.apply(p));
    assert!(matches!(report.result, Err(TransferError::Cancelled)));
    assert_eq!(report.completed, 0);
    assert_eq!(hits[0].change, Change::Replace(dest.join("b")));
    assert!(!dest.join("a").path().exists());
    assert_eq!(fs::read(dest.join("b").path()).unwrap(), b"old");
}

#[test]
fn keeping_both_or_skipping_a_copy_never_prompts_for_a_replacement() {
    for decision in [Decision::KeepBoth, Decision::Skip] {
        let (_temp, top, root) = fixture();
        let source = top.join("same.txt");
        let target = root.selected.join("same.txt");
        fs::write(source.path(), "new").unwrap();
        fs::write(target.path(), "original").unwrap();
        let mut progress = Progress::default();
        let directory = root.selected.clone();
        let receiver = Gate::attach(&mut progress, &[root], false, || {});
        drop(receiver);
        let report = vfs::transfer_with_conflicts(
            &[source],
            &directory,
            TransferKind::Copy,
            &mut progress,
            |_| {
                Ok(Answer {
                    decision,
                    apply_to_group: true,
                })
            },
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(report.completed + report.skipped, 1);
        assert_eq!(fs::read(target.path()).unwrap(), b"original");
    }
}
