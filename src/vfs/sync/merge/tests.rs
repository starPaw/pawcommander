use super::*;
use crate::operations::Cancellation;
use std::{fs, os::unix::fs::symlink};

fn pair() -> ([tempfile::TempDir; 2], [Location; 2]) {
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let folders = roots.each_ref().map(|dir| dir.path().to_owned().into());
    (roots, folders)
}

fn row(plan: &MergePlan, path: &str) -> usize {
    plan.entries()
        .iter()
        .position(|row| row.path == Path::new(path))
        .unwrap()
}

fn pick(plan: &mut MergePlan, path: &str, checked: bool) {
    plan.select(row(plan, path), checked);
}

fn preview(folders: &[Location; 2]) -> MergePlan {
    MergePlan::build(folders.clone(), &mut Progress::default()).unwrap()
}

#[test]
fn explicit_files_only_even_below_a_new_parent() {
    let (_dirs, folders) = pair();
    let [source, target] = &folders;
    fs::create_dir_all(source.join("new/deep").path()).unwrap();
    fs::create_dir(source.join("empty").path()).unwrap();
    fs::write(source.join("new/deep/copy").path(), b"copy").unwrap();
    fs::write(source.join("new/deep/*").path(), b"literal").unwrap();
    symlink("copy", source.join("new/deep/link").path()).unwrap();
    for name in ["replace", "keep"] {
        fs::write(source.join(name).path(), b"new").unwrap();
        fs::write(target.join(name).path(), b"old").unwrap();
    }
    fs::write(target.join("extra").path(), b"extra").unwrap();
    let mut plan = preview(&folders);
    assert_eq!(plan.selected(), [0, 0]);
    plan.select_new();
    assert_eq!(plan.selected(), [3, 0]);
    pick(&mut plan, "new/deep/*", false);
    pick(&mut plan, "replace", true);
    pick(&mut plan, "new/deep/link", true);
    assert_eq!(plan.selected(), [2, 1]);
    let report = plan.apply(&mut Progress::default());
    report.result.unwrap();
    assert_eq!(report.completed, 5);
    assert!(target.join("empty").path().is_dir());
    assert_eq!(
        fs::read(target.join("new/deep/copy").path()).unwrap(),
        b"copy"
    );
    assert_eq!(
        fs::read_dir(target.join("new/deep").path())
            .unwrap()
            .count(),
        1
    );
    assert_eq!(fs::read(target.join("replace").path()).unwrap(), b"new");
    assert_eq!(fs::read(target.join("keep").path()).unwrap(), b"old");
    assert_eq!(fs::read(target.join("extra").path()).unwrap(), b"extra");
    assert_eq!(
        fs::read(source.join("new/deep/*").path()).unwrap(),
        b"literal"
    );
}

#[test]
fn mixed_types_and_link_targets_cannot_be_authorized_as_replacements() {
    let (_dirs, folders) = pair();
    let [source, target] = &folders;
    fs::create_dir_all(source.join("a").path()).unwrap();
    fs::write(source.join("a/nested").path(), b"new").unwrap();
    fs::write(target.join("a").path(), b"old").unwrap();
    fs::write(source.join("b").path(), b"new").unwrap();
    fs::create_dir_all(target.join("b").path()).unwrap();
    fs::write(target.join("b/keep").path(), b"old").unwrap();
    symlink("b", target.join("linked").path()).unwrap();
    fs::create_dir(source.join("linked").path()).unwrap();
    fs::write(source.join("linked/keep").path(), b"never").unwrap();
    let mut plan = preview(&folders);
    for index in 0..plan.entries().len() {
        plan.select(index, true);
    }
    assert_eq!(
        plan.entries()[row(&plan, "linked/keep")].decision,
        Decision::Blocked
    );
    assert_eq!(plan.selected(), [0, 0]);
    assert_eq!(plan.apply(&mut Progress::default()).completed, 0);
    assert_eq!(fs::read(target.join("a").path()).unwrap(), b"old");
    assert_eq!(fs::read(target.join("b/keep").path()).unwrap(), b"old");
    assert!(target.join("linked").path().is_symlink());
}

#[test]
fn validate_both_full_snapshots_before_any_write() {
    for changed in 0..2 {
        let (_dirs, folders) = pair();
        let [source, target] = &folders;
        fs::write(source.join("a-copy").path(), b"new").unwrap();
        fs::write(source.join("z-edit").path(), b"want").unwrap();
        fs::write(target.join("z-edit").path(), b"have").unwrap();
        let mut plan = preview(&folders);
        plan.select_new();
        pick(&mut plan, "z-edit", true);
        fs::write(folders[changed].join("z-edit").path(), b"edit").unwrap();
        let report = plan.apply(&mut Progress::default());
        assert_eq!(report.completed, 0);
        assert!(report.result.is_err());
        assert!(!target.join("a-copy").path().exists());
        assert_eq!(
            fs::read(target.join("z-edit").path()).unwrap(),
            if changed == 0 { b"have" } else { b"edit" }
        );
    }
}

#[test]
fn stop_mid_queue_keeps_completed_addition_and_unpublished_original() {
    let (_dirs, folders) = pair();
    let [source, target] = &folders;
    fs::write(source.join("a").path(), b"first").unwrap();
    fs::write(source.join("b").path(), b"want").unwrap();
    fs::write(target.join("b").path(), b"have").unwrap();
    let mut plan = preview(&folders);
    plan.select_new();
    pick(&mut plan, "b", true);
    let first = target.join("a");
    let cancel = Cancellation::at_checkpoint(move || first.path().is_file());
    let report = plan.apply(&mut Progress::with_cancellation(cancel));
    assert!(matches!(report.result, Err(TransferError::Cancelled)));
    assert_eq!(report.completed, 1);
    assert_eq!(fs::read(target.join("a").path()).unwrap(), b"first");
    assert_eq!(fs::read(target.join("b").path()).unwrap(), b"have");
    assert_eq!(fs::read(source.join("b").path()).unwrap(), b"want");
}

#[test]
fn cancelling_scan_and_clearing_selection_leave_no_writes() {
    let (_dirs, folders) = pair();
    fs::write(folders[0].join("add").path(), b"new").unwrap();
    let (mut progress, controls) = Progress::tracked();
    controls.cancel.request();
    assert!(matches!(
        MergePlan::build(folders.clone(), &mut progress),
        Err(TransferError::Cancelled)
    ));
    let mut plan = preview(&folders);
    plan.select_new();
    plan.clear();
    let report = plan.apply(&mut Progress::default());
    report.result.unwrap();
    assert_eq!(report.completed, 0);
    assert!(!folders[1].join("add").path().exists());
}

pub(in crate::vfs::sync) fn round_trip(remote: &Location) {
    for upload in [true, false] {
        let local = tempfile::tempdir().unwrap();
        let fixture = tempfile::tempdir_in(remote.path()).unwrap();
        let mut folders = [
            local.path().to_owned().into(),
            remote.with_path(fixture.path().to_owned()),
        ];
        if !upload {
            folders.swap(0, 1);
        }
        let [source, target] = &folders;
        fs::create_dir(source.join("new").path()).unwrap();
        fs::write(source.join("new/copy").path(), b"copy").unwrap();
        fs::write(source.join("new/skip").path(), b"skip").unwrap();
        fs::write(source.join("edit").path(), b"want").unwrap();
        fs::write(target.join("edit").path(), b"have").unwrap();
        fs::write(target.join("only").path(), b"keep").unwrap();
        let mut plan = preview(&folders);
        pick(&mut plan, "new/copy", true);
        pick(&mut plan, "edit", true);
        plan.apply(&mut Progress::default()).result.unwrap();
        assert_eq!(fs::read(target.join("new/copy").path()).unwrap(), b"copy");
        assert!(!target.join("new/skip").path().exists());
        assert_eq!(fs::read(target.join("edit").path()).unwrap(), b"want");
        assert_eq!(fs::read(target.join("only").path()).unwrap(), b"keep");
        assert_eq!(fs::read(source.join("new/skip").path()).unwrap(), b"skip");
    }
}
