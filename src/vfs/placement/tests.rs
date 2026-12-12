use super::*;
use std::fs;

fn fixture() -> (tempfile::TempDir, Vec<Location>, Vec<Location>) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let mut folders = Vec::new();
    for dir in ["one", "two"] {
        fs::create_dir(base.join(dir)).unwrap();
        folders.push(Location::Local(base.join(dir)));
    }
    fs::create_dir(base.join("tree")).unwrap();
    fs::write(base.join("tree/child"), b"first").unwrap();
    fs::write(base.join("second"), b"second").unwrap();
    (
        temp,
        vec![
            Location::Local(base.join("tree")),
            Location::Local(base.join("second")),
        ],
        folders,
    )
}

#[test]
fn placement_preview_shares_a_device_and_assigns_each_root_once_without_writes() {
    let (_temp, files, folders) = fixture();
    let preview = build(files.clone(), folders.clone(), &mut Progress::default()).unwrap();
    assert_eq!(preview.unplaced, 0);
    assert_eq!(preview.items.len(), 2);
    assert!(preview
        .disks
        .iter()
        .all(|d| d.shared && d.remaining < d.free));
    assert_eq!(preview.disks[0].remaining, preview.disks[1].remaining);
    let plan = preview.plan.unwrap();
    assert_eq!(plan.copies().len(), 2);
    let sources: Vec<_> = plan.copies().iter().flat_map(|job| job.sources()).collect();
    assert_eq!(sources.len(), 2);
    assert!(files.iter().all(|file| sources.contains(file)));
    assert!(folders
        .iter()
        .all(|dir| fs::read_dir(dir.path()).unwrap().count() == 0));
}

#[test]
fn placement_rechecks_volume_available_space_folder_and_tree() {
    let (temp, files, folders) = fixture();
    let mut progress = Progress::default();
    let source = files[0].clone();
    let preview = build(vec![source.clone()], folders, &mut progress).unwrap();
    let copy = preview.plan.unwrap().into_copies().pop().unwrap();
    let guard = copy.placement.unwrap();
    let out = copy.destination;
    let items = transfer_plan(
        std::slice::from_ref(&source),
        &out,
        TransferKind::Copy,
        &mut progress,
    )
    .unwrap();
    let cancel = progress.cancellation();
    assert!(guard.start(&items, &out, TransferKind::Move).is_err());
    guard.start(&items, &out, TransferKind::Copy).unwrap();
    guard.check(&items[0], &out, &cancel).unwrap();
    let mut swapped = guard.identity;
    swapped[0] ^= 1;
    assert!(guard.require(swapped, u64::MAX, 1).is_err());
    assert!(guard.require(guard.identity, 9, 10).is_err());
    assert!(guard.require(guard.identity, 10, 10).is_ok());
    fs::write(source.join("child").path(), b"a changed file").unwrap();
    assert!(guard.check(&items[0], &out, &cancel).is_err());
    fs::rename(out.path(), temp.path().join("detached")).unwrap();
    fs::create_dir(out.path()).unwrap();
    assert!(guard.start(&items, &out, TransferKind::Copy).is_err());
    assert!(!out.join("tree").path().exists());
}

#[test]
fn placement_rejects_aliases_nested_destinations_links_and_cancellation() {
    let (_temp, files, folders) = fixture();
    let mut progress = Progress::default();
    let same = vec![folders[0].clone(); 2];
    assert!(build(files.clone(), same, &mut progress).is_err());
    let nested = folders[0].join("nested");
    fs::create_dir(nested.path()).unwrap();
    assert!(build(
        files.clone(),
        vec![folders[0].clone(), nested],
        &mut progress
    )
    .is_err());
    std::os::unix::fs::symlink(files[1].path(), files[0].join("link").path()).unwrap();
    assert!(build(files.clone(), folders.clone(), &mut progress).is_err());
    progress.cancellation().request();
    assert!(build(vec![files[1].clone()], folders, &mut progress).is_err());
}

#[test]
fn placement_validates_review_bounds_and_rejects_duplicate_roots() {
    let mut guard = Guard {
        identity: [1; 32],
        unit: 4096,
        roots: vec![Root {
            source: [2; 32],
            version: [7; 32],
            cost: 8192,
        }],
    };
    assert!(guard.valid());
    guard.roots.push(guard.roots[0].clone());
    assert!(!guard.valid());
    guard.roots[1].source = [3; 32];
    assert!(guard.valid());
    guard.roots[1].cost = 999;
    assert!(!guard.valid());
    guard.unit = 0;
    assert!(!guard.valid());
}
