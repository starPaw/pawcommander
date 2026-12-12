use super::*;
use crate::operations::Cancellation;
use std::{fs, os::unix::fs::symlink};

fn prepare(root: &Path) -> Plan {
    let mut draft = Template::starter();
    let index = draft.append(1, true).unwrap();
    draft.nodes[index].name = "{name}.txt".into();
    draft.nodes[index].body = Some("{name} {date}".into());
    Plan::prepare(
        Location::Local(root.to_owned()),
        &draft,
        "Projekt",
        "2026-12-12",
        &mut Progress::default(),
    )
    .unwrap()
}

#[test]
fn creates_the_exact_rendered_tree_and_refuses_a_second_publication() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let plan = prepare(root);
    assert_eq!(plan.tree().nodes.len(), 5);
    plan.apply(&mut Progress::default()).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("Projekt/src/Projekt.txt")).unwrap(),
        "Projekt 2026-12-12"
    );
    assert_eq!(
        fs::read_to_string(root.join("Projekt/notes-2026-12-12.txt")).unwrap(),
        "Projekt\n2026-12-12\n"
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    let result = Plan::prepare(
        Location::Local(root.to_owned()),
        &Template::starter(),
        "Projekt",
        "date",
        &mut Progress::default(),
    );
    assert!(result.is_err());
}

#[test]
fn late_files_directories_and_symlinks_stay_untouched() {
    for kind in 0..3 {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let target = root.join("Projekt");
        let plan = prepare(root);
        match kind {
            0 => fs::write(&target, b"keep").unwrap(),
            1 => fs::create_dir(&target).unwrap(),
            _ => symlink("missing", &target).unwrap(),
        }
        let result = plan.apply(&mut Progress::default());
        assert!(result.is_err());
        match kind {
            0 => assert_eq!(fs::read(&target).unwrap(), b"keep"),
            1 => assert_eq!(fs::read_dir(&target).unwrap().count(), 0),
            _ => assert_eq!(fs::read_link(&target).unwrap(), Path::new("missing")),
        }
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn a_replaced_parent_cannot_redirect_a_preview() {
    let temp = tempfile::tempdir().unwrap();
    let selected = temp.path().join("selected");
    let old = temp.path().join("old");
    fs::create_dir(&selected).unwrap();
    let plan = prepare(&selected);
    fs::rename(&selected, &old).unwrap();
    fs::create_dir(&selected).unwrap();
    assert!(plan.apply(&mut Progress::default()).is_err());
    assert!(!old.join("Projekt").exists());
    assert!(!selected.join("Projekt").exists());
}

#[test]
fn cancelling_after_staging_leaves_neither_a_root_nor_hidden_work() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_owned();
    let plan = prepare(&root);
    let cancel = Cancellation::at_checkpoint(move || {
        fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|entry| entry.path().join("incoming/src").exists())
    });
    let outcome = plan.apply(&mut Progress::with_cancellation(cancel));
    assert!(matches!(outcome, Err(TransferError::Cancelled)));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}
