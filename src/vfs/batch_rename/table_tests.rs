use super::*;
use crate::vfs::UndoOutcome;
use std::fs;

fn files(root: &Location) -> [Location; 2] {
    ["one.txt", "two.txt"].map(|name| {
        let file = root.join(name);
        fs::write(file.path(), name).unwrap();
        file
    })
}

fn preview(sources: &[Location], names: &[&str]) -> BatchRenamePreview {
    let names: Vec<_> = names.iter().map(|name| name.to_string()).collect();
    BatchRenamePreview::build_table(sources, &names, &Cancellation::default()).unwrap()
}

fn rename_then_undo(root: Location) {
    let sources = files(&root);
    let names = ["{n} $1, котик.txt", "新しい.txt"];
    let plan = preview(&sources, &names);
    assert!(plan.can_apply());
    let mut progress = Progress::default();
    assert_eq!(
        plan.apply(&mut progress).unwrap(),
        BatchRenameOutcome::Renamed(2)
    );
    for (name, original) in names.iter().zip(["one.txt", "two.txt"]) {
        assert_eq!(
            fs::read(root.join(name).path()).unwrap(),
            original.as_bytes()
        );
    }
    assert_eq!(
        progress.undo.restore(&mut Progress::default()).unwrap(),
        UndoOutcome::Restored(2)
    );
    for source in sources {
        assert_eq!(fs::read(source.path()).unwrap(), source.name().as_bytes());
    }
    assert!(names.iter().all(|name| !root.join(name).path().exists()));
}

pub(in crate::vfs) fn sftp_table_rename(remote: &Location) {
    use crate::{
        file_error::{Failure, MutationError},
        vfs::sftp_access::{Access, Account},
    };
    let fixture = tempfile::tempdir_in(remote.path()).unwrap();
    let root = remote.with_path(fixture.path().to_owned());
    let sources = files(&root);
    let plan = preview(&sources, &["preview-a", "preview-b"]);
    let mut access = Access::default();
    access.set(Account::from(root.sftp_endpoint().unwrap()), true);
    let error = access
        .run(|| plan.apply(&mut Progress::default()))
        .unwrap_err();
    assert!(
        matches!(error,TransferError::Failed(Failure::Mutation(reason)) if matches!(reason.as_ref(), MutationError::ReadOnlySftp(_)))
    );
    assert_eq!(fs::read(sources[0].path()).unwrap(), b"one.txt");
    assert_eq!(fs::read(sources[1].path()).unwrap(), b"two.txt");
    rename_then_undo(root);
}

#[test]
fn literal_table_names_publish_with_the_existing_undo_batch() {
    let temp = tempfile::tempdir().unwrap();
    rename_then_undo(Location::Local(temp.path().to_owned()));
}

#[test]
fn count_path_length_aliases_and_occupied_names_block_the_batch() {
    let temp = tempfile::tempdir().unwrap();
    let root = Location::Local(temp.path().to_owned());
    let sources = files(&root);
    assert!(BatchRenamePreview::build_table(
        &sources,
        &["one".to_owned()],
        &Cancellation::default()
    )
    .is_err());
    let long = "a".repeat(MAX_RULE_BYTES + 1);
    for values in [
        ["two.txt", "one.txt"],
        ["same", "same"],
        ["é", "e\u{301}"],
        ["../escape", "ok"],
        ["", "ok"],
        [&long, "ok"],
    ] {
        let plan = preview(&sources, &values);
        assert!(plan.conflicts > 0);
        assert!(!plan.can_apply());
        assert!(plan.apply(&mut Progress::default()).is_err());
        assert_eq!(fs::read(sources[0].path()).unwrap(), b"one.txt");
        assert_eq!(fs::read(sources[1].path()).unwrap(), b"two.txt");
    }
}

#[test]
fn preflight_refuses_a_late_conflict_or_changed_source() {
    for late_conflict in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = Location::Local(temp.path().to_owned());
        let sources = files(&root);
        let plan = preview(&sources, &["first", "last"]);
        let changed = if late_conflict {
            root.join("last")
        } else {
            sources[1].clone()
        };
        fs::write(changed.path(), b"edited externally").unwrap();
        let mut progress = Progress::default();
        assert!(plan.apply(&mut progress).is_err());
        assert_eq!(progress.undo.len(), 0);
        assert_eq!(fs::read(changed.path()).unwrap(), b"edited externally");
        assert!(sources[0].path().exists());
        assert!(!root.join("first").path().exists());
    }
}

#[test]
fn stopped_table_job_only_undoes_confirmed_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = Location::Local(temp.path().to_owned());
    let sources = files(&root);
    let plan = preview(&sources, &["first", "last"]);
    let mut progress = Progress::default();
    let cancel = progress.cancellation();
    let result = plan
        .apply_using(&mut progress, |source, target| {
            rename_for_publication(source, target)?;
            cancel.request();
            Ok(())
        })
        .unwrap();
    assert_eq!(
        result,
        BatchRenameOutcome::Stopped {
            completed: 1,
            remaining: 1
        }
    );
    assert_eq!(
        progress.undo.restore(&mut Progress::default()).unwrap(),
        UndoOutcome::Restored(1)
    );
    assert_eq!(fs::read(sources[0].path()).unwrap(), b"one.txt");
    assert_eq!(fs::read(sources[1].path()).unwrap(), b"two.txt");
}

#[test]
fn rejecting_one_protected_batch_prompt_changes_nothing() {
    use crate::vfs::protection::{Change, Gate, Root};
    let temp = tempfile::tempdir().unwrap();
    let root = Location::Local(temp.path().canonicalize().unwrap());
    let sources = files(&root);
    let plan = preview(&sources, &["a", "b"]);
    let mut progress = Progress::default();
    let rule = Root::capture(root.clone(), &mut progress).unwrap();
    let events = Gate::attach(&mut progress, &[rule], false, || {});
    let reply = std::thread::spawn(move || {
        let prompt = events
            .recv_timeout(std::time::Duration::from_secs(8))
            .unwrap();
        prompt.reply.send(false).unwrap();
        prompt.hits
    });
    let outcome = plan.apply(&mut progress);
    drop(progress);
    let hits = reply.join().unwrap();
    assert!(matches!(outcome, Err(TransferError::Cancelled)));
    assert_eq!(hits.len(), 2);
    assert_eq!(
        hits[0].change,
        Change::Move(sources[0].clone(), root.join("a"))
    );
    assert_eq!(
        hits[1].change,
        Change::Move(sources[1].clone(), root.join("b"))
    );
    assert_eq!(fs::read(sources[0].path()).unwrap(), b"one.txt");
    assert_eq!(fs::read(sources[1].path()).unwrap(), b"two.txt");
}
