use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

fn directory() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    (temp, path)
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let (temp, dir) = directory();
    let path = dir.join("item.txt");
    fs::write(&path, b"unchanged").unwrap();
    (temp, path)
}

fn set(file: &File, key: &CStr, bytes: &[u8]) {
    // SAFETY: The fixture owns the descriptor and both input buffers.
    assert_eq!(
        unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                key.as_ptr(),
                bytes.as_ptr().cast(),
                bytes.len(),
                0,
                0,
            )
        },
        0
    );
}

fn get(file: &File, key: &CStr) -> Vec<u8> {
    let mut buffer = vec![0u8; MAX_BYTES];
    // SAFETY: The fixture owns the descriptor, key and bounded output buffer.
    let bytes = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            key.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            0,
            0,
        )
    };
    assert!(bytes >= 0);
    buffer.truncate(bytes as usize);
    buffer
}

fn read(path: &Path) -> Snapshot {
    Snapshot::read(path.to_owned(), None, &mut Progress::default()).unwrap()
}

fn add(path: &Path, name: &str, color: u8) -> Plan {
    let snapshot = Arc::new(read(path));
    let mut tags = snapshot.tags.clone();
    edit(&mut tags, None, name, color).unwrap();
    Plan { snapshot, tags }
}

#[test]
fn binary_plist_round_trips_all_colors_and_preserves_absent_or_zero_suffixes() {
    let mut tags = vec![Tag::parse("Plain").unwrap()];
    for color in 0..=7 {
        let tag = Tag::parse(&format!("České теги {color}\n{color}")).unwrap();
        assert_eq!(tag.color, color);
        tags.push(tag);
    }
    let bytes = encode(&tags).unwrap();
    assert!(bytes.starts_with(b"bplist00"));
    assert_eq!(decode(&bytes).unwrap(), tags);
    assert_eq!(tags[0].raw(), "Plain");
    assert_eq!(tags[1].raw(), "České теги 0\n0");
}

#[test]
fn invalid_plists_oversized_lists_and_unknown_color_formats_are_never_rewritten() {
    let (_temp, path) = fixture();
    let file = open(&path).unwrap();
    let invalid =
        br#"<plist version="1.0"><array><string>OK</string><integer>1</integer></array></plist>"#;
    for bytes in [
        invalid.as_slice(),
        b"not a plist",
        br#"<plist version="1.0"><array><string>Unknown&#10;9</string></array></plist>"#,
    ] {
        set(&file, ATTRIBUTE, bytes);
        assert!(Snapshot::read(path.clone(), None, &mut Progress::default()).is_err());
        assert_eq!(get(&file, ATTRIBUTE), bytes);
    }
    assert!(decode(&vec![0; MAX_BYTES + 1]).is_err());
    assert!(encode(&vec![Tag::parse("a").unwrap(); MAX_TAGS + 1]).is_err());
}

#[test]
fn editing_is_selective_and_respects_canonical_name_equivalence() {
    let mut tags = vec![
        Tag::parse("Café\n5").unwrap(),
        Tag::parse("Shared").unwrap(),
    ];
    let original = tags.clone();
    for invalid in [
        "",
        "  ",
        "cafe\u{301}",
        "bad\nname",
        "bad\0name",
        &"x".repeat(256),
    ] {
        assert!(edit(&mut tags, None, invalid, 3).is_err());
    }
    assert!(edit(&mut tags, Some(0), "SHARED", 6).is_err());
    assert!(edit(&mut tags, None, "Bad", 8).is_err());
    assert_eq!(tags, original);
    edit(&mut tags, Some(1), "Shared renamed", 6).unwrap();
    assert_eq!(tags[0], original[0]);
    assert_eq!(tags[1].raw(), "Shared renamed\n6");
}

#[test]
fn merging_collection_names_never_discards_existing_tags_or_splits_names() {
    let current = vec!["Private".to_owned(), "Café".to_owned()];
    let next = merge_names(
        &current,
        &["PRIVATE".into(), "Cafe\u{301}".into(), "Import".into()],
    )
    .unwrap();
    assert_eq!(next, ["Private", "Café", "Import"]);
    for bad in ["bad,name", " padded", "bad\rname", &"t".repeat(49)] {
        assert!(merge_names(&current, &[bad.to_owned()]).is_err());
    }
    let full = (0..16).map(|i| i.to_string()).collect::<Vec<_>>();
    assert!(merge_names(&full, &["Extra".into()]).is_err());
    assert_eq!(current, ["Private", "Café"]);
}

#[test]
fn create_edit_remove_preserves_bytes_modes_finder_info_and_unrelated_xattrs() {
    let (_temp, path) = fixture();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let file = open(&path).unwrap();
    let other = c"com.pawcommander.test";
    let finder = c"com.apple.FinderInfo";
    set(&file, other, b"keep me");
    let mut info = [0u8; 32];
    info[..8].copy_from_slice(b"TEXTTEST");
    set(&file, finder, &info);
    let initial = get(&file, finder);
    add(&path, "First", 1)
        .apply(&mut Progress::default())
        .unwrap();
    add(&path, "Second", 7)
        .apply(&mut Progress::default())
        .unwrap();
    let snapshot = Arc::new(read(&path));
    let mut tags = snapshot.tags.clone();
    edit(&mut tags, Some(0), "First", 6).unwrap();
    Plan { snapshot, tags }
        .apply(&mut Progress::default())
        .unwrap();
    let snapshot = Arc::new(read(&path));
    assert_eq!(snapshot.tags[0].raw(), "First\n6");
    assert_eq!(snapshot.tags[1].raw(), "Second\n7");
    let tags = vec![snapshot.tags[1].clone()];
    Plan { snapshot, tags }
        .apply(&mut Progress::default())
        .unwrap();
    let snapshot = Arc::new(read(&path));
    assert_eq!(snapshot.tags[0].raw(), "Second\n7");
    Plan {
        snapshot,
        tags: vec![],
    }
    .apply(&mut Progress::default())
    .unwrap();
    assert!(read_attr(&file, &path).unwrap().is_none());
    assert_eq!(get(&file, other), b"keep me");
    assert_eq!(get(&file, finder), initial);
    assert_eq!(fs::read(&path).unwrap(), b"unchanged");
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o640);
}

#[test]
fn folders_can_be_tagged_without_changing_their_children() {
    let (_temp, dir) = directory();
    let child = dir.join("child");
    fs::write(&child, b"test").unwrap();
    add(&dir, "Project", 2)
        .apply(&mut Progress::default())
        .unwrap();
    assert_eq!(read(&dir).tags[0].raw(), "Project\n2");
    assert!(read(&child).tags.is_empty());
}

#[test]
fn links_and_aliases_to_a_parent_are_rejected() {
    let (_temp, path) = fixture();
    let link = path.with_file_name("link");
    symlink(&path, &link).unwrap();
    let parent = path.with_file_name("alias");
    symlink(path.parent().unwrap(), &parent).unwrap();
    for p in [link, parent.join("item.txt")] {
        assert!(Snapshot::read(p, None, &mut Progress::default()).is_err());
    }
    fs::hard_link(&path, path.with_file_name("hard")).unwrap();
    assert!(Snapshot::read(path, None, &mut Progress::default()).is_err());
}

#[test]
fn different_inode_with_the_same_path_and_contents_cannot_receive_an_edit() {
    let (_temp, path) = fixture();
    let plan = add(&path, "Pending", 2);
    let old = path.with_file_name("old");
    fs::rename(&path, &old).unwrap();
    fs::write(&path, b"unchanged").unwrap();
    assert!(plan.apply(&mut Progress::default()).is_err());
    assert!(read(&path).tags.is_empty());
    assert!(read(&old).tags.is_empty());
}

#[test]
fn stale_same_name_new_color_and_external_writes_are_preserved() {
    let (_temp, path) = fixture();
    add(&path, "Pinned", 6)
        .apply(&mut Progress::default())
        .unwrap();
    let plan = add(&path, "Pending", 5);
    let late = encode(&[Tag::parse("Pinned\n7").unwrap()]).unwrap();
    let file = open(&path).unwrap();
    set(&file, ATTRIBUTE, &late);
    assert!(plan.apply(&mut Progress::default()).is_err());
    assert_eq!(get(&file, ATTRIBUTE), late);
    let plan = add(&path, "Pending", 2);
    fs::write(&path, b"changed").unwrap();
    assert!(plan.apply(&mut Progress::default()).is_err());
    assert_eq!(get(&file, ATTRIBUTE), late);
}

#[test]
fn cancellation_and_existing_file_lock_leave_metadata_untouched() {
    let (_temp, path) = fixture();
    let plan = add(&path, "Skipped", 2);
    let mut progress = Progress::default();
    progress.cancellation().request();
    assert!(matches!(
        plan.apply(&mut progress),
        Err(TransferError::Cancelled)
    ));
    let plan = add(&path, "Blocked", 3);
    let blocker = open(&path).unwrap();
    blocker.try_lock().unwrap();
    assert!(plan.apply(&mut Progress::default()).is_err());
    assert!(read(&path).tags.is_empty());
}

#[test]
fn protected_folder_refusal_and_concurrent_tag_change_after_preview_stop_the_write() {
    use crate::vfs::protection::{Gate, Root};
    use std::{thread, time::Duration};
    let (_temp, path) = fixture();
    for approve in [false, true] {
        let plan = add(&path, "Reviewed", 4);
        let mut progress = Progress::default();
        let root = Root::capture(
            Location::Local(path.parent().unwrap().to_owned()),
            &mut progress,
        )
        .unwrap();
        let requests = Gate::attach(&mut progress, &[root], false, || {});
        let worker = thread::spawn(move || plan.apply(&mut progress));
        let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(&request.hits[0].change,Change::FinderTags(Location::Local(p)) if p==&path)
        );
        if approve {
            set(
                &open(&path).unwrap(),
                ATTRIBUTE,
                &encode(&[Tag::parse("Other\n1").unwrap()]).unwrap(),
            );
        }
        request.reply.send(approve).unwrap();
        assert!(worker.join().unwrap().is_err());
        let tags = read(&path).tags;
        if approve {
            assert_eq!(tags[0].raw(), "Other\n1");
        } else {
            assert!(tags.is_empty());
        }
    }
}

#[test]
fn member_identity_and_saved_collection_tags_must_match() {
    let (_temp, path) = fixture();
    let member = Member::capture(&path, vec!["Private".into()]).unwrap();
    let mut changed = member.clone();
    assert!(same_member(&member, &changed));
    changed.tags.push("new".into());
    assert!(!same_member(&member, &changed));
    Snapshot::read(path.clone(), Some(&member), &mut Progress::default()).unwrap();
    fs::rename(&path, path.with_file_name("old")).unwrap();
    fs::write(&path, b"unchanged").unwrap();
    assert!(Snapshot::read(path, Some(&member), &mut Progress::default()).is_err());
}
