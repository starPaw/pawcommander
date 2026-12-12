use super::*;
use std::os::unix::fs::symlink;

fn fixture() -> (tempfile::TempDir, Location, Location) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let source = Location::Local(dir.join("in"));
    let target = Location::Local(dir.join("out"));
    fs::create_dir(source.path()).unwrap();
    fs::create_dir(target.path()).unwrap();
    for file in [
        "One.CR3",
        "One.jpg",
        "One.CR3.xmp",
        "One.XMP",
        "Two.NEF",
        "Two.JPEG",
        "memo.txt",
    ] {
        fs::write(source.join(file).path(), file).unwrap();
    }
    (temp, source, target)
}

fn choices(source: &Location, stems: &[&str]) -> Vec<Choice> {
    let sets = scan(source.clone(), &mut Progress::default()).unwrap();
    sets.into_iter()
        .zip(stems)
        .map(|(set, &stem)| Choice {
            set,
            stem: stem.into(),
        })
        .collect()
}

#[test]
fn photo_sets_copy_verifies_every_member_keeps_extensions_and_preserves_sources() {
    let (_temp, source, target) = fixture();
    let mut progress = Progress::default();
    let plan = prepare(
        source.clone(),
        Some(target.clone()),
        choices(&source, &["Съёмка 1"]),
        &mut progress,
    )
    .unwrap();
    assert!(plan.ready());
    assert_eq!(plan.lines.len(), 4);
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);
    plan.apply(&mut progress).unwrap();
    assert!(progress.copy_verification());
    for suffix in [".CR3", ".jpg", ".CR3.xmp", ".XMP"] {
        let original = format!("One{suffix}");
        assert_eq!(
            fs::read(source.join(&original).path()).unwrap(),
            original.as_bytes()
        );
        assert_eq!(
            fs::read(target.join(format!("Съёмка 1{suffix}")).path()).unwrap(),
            original.as_bytes()
        );
    }
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 4);
}

#[test]
fn photo_sets_block_every_alias_existing_other_extension_and_duplicated_destinations() {
    let (_temp, source, target) = fixture();
    let mut progress = Progress::default();
    fs::write(target.join("A.dng").path(), "unrelated").unwrap();
    fs::write(target.join("B.xmp").path(), "unrelated").unwrap();
    for stems in [["a", "b"], ["same", "SAME"], ["../unsafe", ".hidden"]] {
        let plan = prepare(
            source.clone(),
            Some(target.clone()),
            choices(&source, &stems),
            &mut progress,
        )
        .unwrap();
        assert_eq!(plan.blocked, 2);
        assert!(plan.apply(&mut progress).is_err());
    }
    assert_eq!(fs::read_dir(target.path()).unwrap().count(), 2);
}

#[test]
fn photo_sets_check_all_groups_again_before_the_first_change() {
    for change in 0..4 {
        let (_temp, source, target) = fixture();
        let mut progress = Progress::default();
        let plan = prepare(
            source.clone(),
            Some(target.clone()),
            choices(&source, &["One", "Two"]),
            &mut progress,
        )
        .unwrap();
        match change {
            0 => fs::write(target.join("Two.JPEG").path(), "prior").unwrap(),
            1 => fs::write(source.join("Two.xmp").path(), "late sibling").unwrap(),
            2 => fs::write(source.join("Two.NEF").path(), "modified original").unwrap(),
            _ => progress.cancellation().request(),
        }
        assert!(plan.apply(&mut progress).is_err());
        assert!(!target.join("One.CR3").path().exists());
        if change == 0 {
            assert_eq!(fs::read(target.join("Two.JPEG").path()).unwrap(), b"prior");
        }
    }
}

#[test]
fn photo_sets_do_not_follow_links_or_merge_ambiguous_neighbors() {
    let (_temp, source, target) = fixture();
    fs::write(source.join("Two.ARW").path(), b"second raw").unwrap();
    fs::write(source.join("orphan.xmp").path(), b"orphan").unwrap();
    symlink(target.path(), source.join("unsafe.raw").path()).unwrap();
    let rows = scan(source, &mut Progress::default()).unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows.iter().filter(|row| row.available).count(), 1);
}

#[test]
fn photo_sets_rename_in_place_and_undo_every_member() {
    let (_temp, source, _target) = fixture();
    let mut progress = Progress::default();
    let plan = prepare(
        source.clone(),
        None,
        choices(&source, &["New"]),
        &mut progress,
    )
    .unwrap();
    plan.apply(&mut progress).unwrap();
    assert_eq!(progress.undo.len(), 4);
    for suffix in [".CR3", ".jpg", ".CR3.xmp", ".XMP"] {
        assert!(!source.join(format!("One{suffix}")).path().exists());
        assert!(source.join(format!("New{suffix}")).path().exists());
    }
    progress.undo.restore(&mut Progress::default()).unwrap();
    assert!(source.join("One.CR3.xmp").path().exists());
    assert!(!source.join("New.CR3.xmp").path().exists());
}

#[test]
fn photo_sets_declining_protected_creation_or_rename_writes_nothing() {
    use crate::vfs::protection::{Change, Gate, Root};
    for rename in [false, true] {
        let (_temp, source, target) = fixture();
        let mut progress = Progress::default();
        let output = if rename {
            source.clone()
        } else {
            target.clone()
        };
        let root = Root::from_saved(output.clone(), output.clone()).unwrap();
        let plan = prepare(
            source.clone(),
            (!rename).then_some(target),
            choices(&source, &["Other"]),
            &mut progress,
        )
        .unwrap();
        let rx = Gate::attach(&mut progress, &[root], false, || {});
        let worker = std::thread::spawn(move || plan.apply(&mut progress));
        let request = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(request.hits.len(), 4);
        assert!(request.hits.iter().all(|hit| matches!(
            (&hit.change, rename),
            (Change::Create(_), false) | (Change::Move(_, _), true)
        )));
        request.reply.send(false).unwrap();
        assert!(matches!(
            worker.join().unwrap(),
            Err(TransferError::Cancelled)
        ));
        assert!(source.join("One.jpg").path().exists());
        assert!(!output.join("Other.jpg").path().exists());
    }
}

#[test]
fn photo_sets_rename_preserves_all_original_inodes() {
    use std::os::unix::fs::MetadataExt;
    let (_temp, source, _target) = fixture();
    let mut progress = Progress::default();
    let choices = choices(&source, &["Trip"]);
    let originals = choices[0]
        .set
        .members
        .iter()
        .map(|m| {
            let old = source.join(&m.name);
            let id = fs::metadata(old.path()).unwrap().ino();
            (old, source.join(choices[0].name(m)), id)
        })
        .collect::<Vec<_>>();
    let plan = prepare(source.clone(), None, choices, &mut progress).unwrap();
    plan.apply(&mut progress).unwrap();
    for (old, new, id) in originals {
        assert!(!old.path().exists());
        assert_eq!(fs::metadata(new.path()).unwrap().ino(), id);
    }
}

fn renamed(source: &Location) -> Progress {
    let mut progress = Progress::default();
    let plan = prepare(
        source.clone(),
        None,
        choices(source, &["New"]),
        &mut progress,
    )
    .unwrap();
    plan.apply(&mut progress).unwrap();
    progress
}

#[test]
fn photo_sets_undo_rejects_late_companions_occupied_originals_and_changed_members() {
    for intruder in ["One.CR3", "One.jpg.xmp", "New.NEF", "New.jpg"] {
        let (_temp, source, _) = fixture();
        let mut forward = renamed(&source);
        fs::write(source.join(intruder).path(), b"other photo or sidecar").unwrap();
        assert!(forward.undo.restore(&mut Progress::default()).is_err());
        assert_eq!(forward.undo.len(), 4);
        for suffix in [".CR3", ".jpg", ".CR3.xmp", ".XMP"] {
            let original = format!("One{suffix}");
            let target = format!("New{suffix}");
            assert_eq!(source.join(&original).path().exists(), intruder == original);
            assert!(source.join(&target).path().is_file());
        }
        assert_eq!(
            fs::read(source.join(intruder).path()).unwrap(),
            b"other photo or sidecar"
        );
    }
}

#[test]
fn photo_sets_undo_rolls_back_late_membership_change_after_renaming() {
    let (_temp, source, _) = fixture();
    let mut forward = renamed(&source);
    let extra = source.join("One.jpg.xmp");
    let mut insert = true;
    let result = forward
        .undo
        .restore_checking(&mut Progress::default(), |path| {
            if insert {
                insert = false;
                fs::write(extra.path(), b"foreign")?;
            }
            entry_metadata(path)
        });
    assert!(result.is_err());
    assert_eq!(forward.undo.len(), 4);
    for suffix in [".CR3", ".jpg", ".CR3.xmp", ".XMP"] {
        let original = format!("One{suffix}");
        assert!(!source.join(&original).path().exists());
        assert_eq!(
            fs::read(source.join(format!("New{suffix}")).path()).unwrap(),
            original.as_bytes()
        );
    }
    assert_eq!(fs::read(extra.path()).unwrap(), b"foreign");
}

#[test]
fn photo_sets_undo_does_not_move_a_replacement_or_retry_a_partial_group() {
    let (_temp, source, _) = fixture();
    let mut forward = renamed(&source);
    let original = source.join("One.CR3");
    let preserved = source.join("rescued");
    let mut insert = true;
    let result = forward
        .undo
        .restore_checking(&mut Progress::default(), |path| {
            if insert {
                insert = false;
                fs::rename(original.path(), preserved.path())?;
                fs::write(original.path(), b"foreign")?;
            }
            entry_metadata(path)
        });
    assert!(matches!(
        result,
        Err(TransferError::PublicationUnconfirmed(_))
    ));
    assert_eq!(forward.undo.len(), 4);
    assert!(forward.undo.restore(&mut Progress::default()).is_err());
    assert_eq!(fs::read(preserved.path()).unwrap(), b"One.CR3");
    assert_eq!(fs::read(original.path()).unwrap(), b"foreign");
    assert!(!source.join("New.CR3").path().exists());
    for name in ["New.jpg", "New.CR3.xmp", "New.XMP"] {
        assert!(source.join(name).path().is_file());
    }
}

#[test]
fn photo_sets_stop_during_undo_finishes_only_the_active_group() {
    let (_temp, source, _) = fixture();
    let mut forward = Progress::default();
    prepare(
        source.clone(),
        None,
        choices(&source, &["New", "Other"]),
        &mut forward,
    )
    .unwrap()
    .apply(&mut forward)
    .unwrap();
    let mut back = Progress::default();
    let cancel = back.cancellation();
    let result = forward
        .undo
        .restore_checking(&mut back, |path| {
            cancel.request();
            entry_metadata(path)
        })
        .unwrap();
    assert!(matches!(
        result,
        crate::vfs::undo::UndoOutcome::Stopped {
            restored: 2,
            remaining: 4
        }
    ));
    for name in [
        "Two.NEF",
        "Two.JPEG",
        "New.CR3",
        "New.jpg",
        "New.CR3.xmp",
        "New.XMP",
    ] {
        assert!(source.join(name).path().is_file());
    }
    forward.undo.restore(&mut Progress::default()).unwrap();
    assert_eq!(forward.undo.weight(), 0);
}

#[test]
fn photo_sets_separate_ordinary_receipts_keep_their_single_file_behavior() {
    use crate::vfs::{transfer::TransferSourceManifest, undo::Capture};
    let (_temp, source, _) = fixture();
    let mut forward = renamed(&source);
    let before = source.join("memo.txt");
    let after = source.join("memo-new.txt");
    let capture = Capture::before(&before, &after, None).unwrap();
    let manifest = TransferSourceManifest::capture_move_observed(
        &before,
        &forward.cancellation(),
        &mut |_, _| {},
    )
    .unwrap();
    fs::rename(before.path(), after.path()).unwrap();
    forward
        .undo
        .push(capture.finish(&before, &manifest).unwrap());
    fs::write(source.join("One.CR3").path(), b"foreign").unwrap();
    assert!(forward.undo.restore(&mut Progress::default()).is_err());
    assert_eq!(forward.undo.len(), 4);
    assert_eq!(fs::read(before.path()).unwrap(), b"memo.txt");
    assert!(!after.path().exists());
    assert!(source.join("New.CR3").path().is_file());
    assert_eq!(fs::read(source.join("One.CR3").path()).unwrap(), b"foreign");
}

#[test]
fn photo_sets_copy_rejects_new_companions_during_staging() {
    for on_card in [false, true] {
        let (_temp, source, target) = fixture();
        let mut progress = Progress::default();
        let plan = prepare(
            source.clone(),
            Some(target.clone()),
            choices(&source, &["New"]),
            &mut progress,
        )
        .unwrap();
        let extra = if on_card {
            source.join("One.jpg.xmp")
        } else {
            target.join("New.NEF")
        };
        let check = target.clone();
        let late = extra.clone();
        progress.cancellation().set_checkpoint(move || {
            if !late.path().exists()
                && fs::read_dir(check.path())
                    .unwrap()
                    .any(|entry| entry.unwrap().path().is_dir())
            {
                fs::write(late.path(), b"keep this").unwrap();
            }
            false
        });
        assert!(plan.apply(&mut progress).is_err());
        assert_eq!(fs::read(extra.path()).unwrap(), b"keep this");
        assert_eq!(fs::read(source.join("One.CR3").path()).unwrap(), b"One.CR3");
        assert_eq!(
            fs::read_dir(target.path()).unwrap().count(),
            usize::from(!on_card)
        );
    }
}

#[test]
fn photo_sets_copy_cancellation_removes_only_held_staged_payloads() {
    for replace in [false, true] {
        let (_temp, source, target) = fixture();
        let mut progress = Progress::default();
        let plan = prepare(
            source.clone(),
            Some(target.clone()),
            choices(&source, &["New"]),
            &mut progress,
        )
        .unwrap();
        let check = target.clone();
        progress.cancellation().set_checkpoint(move || {
            for item in fs::read_dir(check.path()).unwrap() {
                let stage = item.unwrap().path();
                let payload = stage.join("member-0");
                if !payload.exists() {
                    continue;
                }
                if replace {
                    fs::rename(&payload, stage.join("moved")).unwrap();
                    fs::write(&payload, b"do not remove").unwrap();
                }
                return true;
            }
            false
        });
        let result = plan.apply(&mut progress);
        assert!(result.is_err());
        assert_eq!(fs::read(source.join("One.CR3").path()).unwrap(), b"One.CR3");
        assert!(!target.join("New.CR3").path().exists());
        if replace {
            let stage = fs::read_dir(target.path())
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert_eq!(fs::read(stage.join("member-0")).unwrap(), b"do not remove");
        } else {
            assert!(matches!(result, Err(TransferError::Cancelled)));
            assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);
        }
    }
}

#[test]
fn photo_sets_declining_protected_group_undo_keeps_all_names_and_receipts() {
    use crate::vfs::protection::{Change, Gate, Root};
    let (_temp, source, _) = fixture();
    let mut forward = renamed(&source);
    let mut back = Progress::default();
    let root = Root::from_saved(source.clone(), source.clone()).unwrap();
    let rx = Gate::attach(&mut back, &[root], false, || {});
    let worker = std::thread::spawn(move || {
        let result = forward.undo.restore(&mut back);
        (result, forward.undo.len())
    });
    let request = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(request.hits.len(), 4);
    assert!(request
        .hits
        .iter()
        .all(|hit| matches!(hit.change, Change::Move(_, _))));
    request.reply.send(false).unwrap();
    assert!(matches!(
        worker.join().unwrap(),
        (Err(TransferError::Cancelled), 4)
    ));
    for suffix in [".CR3", ".jpg", ".CR3.xmp", ".XMP"] {
        assert!(!source.join(format!("One{suffix}")).path().exists());
        assert!(source.join(format!("New{suffix}")).path().is_file());
    }
}
