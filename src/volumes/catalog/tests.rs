use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

fn target(root: &Path, id: u8) -> Target {
    Target {
        uuid: [id; 16],
        name: "Shelf drive".to_owned(),
        path: root.to_owned(),
        fsid: [4, 7],
        device: CString::new("/dev/disk42").unwrap(),
        media_id: 8,
    }
}

fn index(store: &Store, root: &Target, old: Option<Revision>) -> Row {
    store
        .publish(
            root,
            old,
            &File::open(&root.path).unwrap(),
            &Progress::default(),
            || Ok(()),
        )
        .unwrap()
}

fn search_for(store: &Store, query: &str) -> Report {
    store
        .run(Request::Search(query.to_owned()), &Progress::default())
        .unwrap()
}

#[test]
fn disconnected_names_paths_dates_and_hidden_entries_are_searchable_without_file_contents() {
    let temp = tempfile::tempdir().unwrap();
    let disk = temp.path().join("Drive");
    let store_dir = temp.path().join("Catalogs");
    let store = Store::open(store_dir.clone()).unwrap();
    let selected = target(&disk, 1);
    fs::create_dir_all(disk.join("Café")).unwrap();
    fs::write(disk.join("Café/Счёт.txt"), b"private payload 147-234").unwrap();
    fs::write(disk.join(".hidden"), b"hidden").unwrap();
    fs::create_dir(temp.path().join("elsewhere")).unwrap();
    fs::write(temp.path().join("elsewhere/secret.txt"), b"private").unwrap();
    symlink(temp.path().join("elsewhere"), disk.join("out")).unwrap();
    symlink(&disk, disk.join("loop")).unwrap();
    let row = index(&store, &selected, None);
    let summary = row.summary.unwrap();
    assert_eq!((summary.entries, summary.skipped), (3, 2));
    assert!(summary.indexed > 0);
    let file = store_dir.join(filename(selected.uuid));
    assert_eq!(
        fs::metadata(&store_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let secret = b"private payload";
    assert!(!fs::read(file)
        .unwrap()
        .windows(secret.len())
        .any(|part| part == secret));
    drop(store);
    fs::rename(&disk, temp.path().join("unmounted")).unwrap();
    let store = Store::open(store_dir).unwrap();
    let found = search_for(&store, "cafe\u{301}/сЧЁ");
    assert_eq!(found.matches, 1);
    let hit = &found.hits[0];
    assert!(!hit.folder);
    assert_eq!(normalize(&hit.path.to_string_lossy()), "café/счёт.txt");
    let info = found.rows[hit.row].summary.as_ref().unwrap();
    assert_eq!(info.name, selected.name);
    assert_eq!(info.indexed, summary.indexed);
    assert_eq!(search_for(&store, ".hidden").matches, 1);
    assert_eq!(search_for(&store, "secret").matches, 0);
}

#[test]
fn remount_requires_one_matching_volume_and_cannot_reuse_a_stale_live_target() {
    let old = target(Path::new("/Volumes/First"), 1);
    let mut new = target(Path::new("/Volumes/Renamed"), 1);
    new.media_id += 1;
    let impostor = target(&old.path, 2);
    assert!(matches!(
        scan::unique([impostor].into_iter(), old.uuid, None),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        scan::unique([old.clone(), new.clone()].into_iter(), old.uuid, None),
        Err(Error::Ambiguous)
    ));
    assert!(matches!(
        scan::unique([new.clone()].into_iter(), old.uuid, Some(&old)),
        Err(Error::Changed)
    ));
    assert_eq!(
        scan::unique([new.clone()].into_iter(), old.uuid, None).unwrap(),
        new
    );
}

#[test]
fn interrupted_failed_and_oversized_refresh_keep_the_previous_bytes_and_remove_staging() {
    let temp = tempfile::tempdir().unwrap();
    let disk = temp.path().join("drive");
    fs::create_dir(&disk).unwrap();
    let selected = target(&disk, 3);
    let store = Store::open(temp.path().join("indexes")).unwrap();
    fs::write(disk.join("original"), b"test").unwrap();
    let expected = Some(index(&store, &selected, None).revision);
    let index_file = store.directory.join(filename(selected.uuid));
    let before = fs::read(&index_file).unwrap();
    fs::write(disk.join("new"), b"test").unwrap();
    let progress = Progress::default();
    let result = store.publish(
        &selected,
        expected,
        &File::open(&disk).unwrap(),
        &progress,
        || {
            progress.cancel();
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::Stopped)));
    let result = store.publish(
        &selected,
        expected,
        &File::open(&disk).unwrap(),
        &Progress::default(),
        || Err(Error::Changed),
    );
    assert!(matches!(result, Err(Error::Changed)));
    let progress = Progress::default();
    progress.count.store(MAX_ENTRIES, Ordering::Relaxed);
    let result = store.publish(
        &selected,
        expected,
        &File::open(&disk).unwrap(),
        &progress,
        || Ok(()),
    );
    assert!(matches!(result, Err(Error::Limit)));
    assert_eq!(fs::read(index_file).unwrap(), before);
    assert_eq!(fs::read_dir(&store.directory).unwrap().count(), 2);
    assert_eq!(search_for(&store, "new").matches, 0);
}

#[test]
fn updating_one_disk_with_a_new_mount_path_and_removing_a_catalog_are_independent() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("indexes")).unwrap();
    let disk = temp.path().join("volume");
    fs::create_dir(&disk).unwrap();
    fs::write(disk.join("before"), b"old").unwrap();
    let old = index(&store, &target(&disk, 4), None);
    index(&store, &target(&disk, 5), None);
    assert_eq!(search_for(&store, "before").matches, 2);
    let renamed = temp.path().join("new mount");
    fs::rename(&disk, &renamed).unwrap();
    fs::rename(renamed.join("before"), renamed.join("after")).unwrap();
    let updated = index(&store, &target(&renamed, 4), Some(old.revision));
    assert_eq!(search_for(&store, "after").matches, 1);
    assert_eq!(search_for(&store, "before").matches, 1);
    assert!(matches!(
        store.run(Request::Delete(old), &Progress::default()),
        Err(Error::Changed)
    ));
    let report = store
        .run(Request::Delete(updated), &Progress::default())
        .unwrap();
    assert_eq!(report.rows.len(), 1);
    assert_eq!(report.rows[0].uuid, [5; 16]);
    assert_eq!(fs::read(renamed.join("after")).unwrap(), b"old");
    assert_eq!(search_for(&store, "after").matches, 0);
}

#[test]
fn damaged_index_cannot_leak_partial_results_or_follow_an_index_symlink() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("indexes")).unwrap();
    let disk = temp.path().join("volume");
    fs::create_dir(&disk).unwrap();
    let original = disk.join("visible");
    fs::write(&original, b"original").unwrap();
    let row = index(&store, &target(&disk, 6), None);
    let path = store.directory.join(filename(row.uuid));
    OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"extra")
        .unwrap();
    let report = search_for(&store, "visible");
    assert!(report.rows[0].summary.is_none());
    assert!(report.hits.is_empty());
    assert_eq!(report.matches, 0);
    fs::remove_file(&path).unwrap();
    symlink(&original, &path).unwrap();
    assert!(store
        .run(Request::Delete(row), &Progress::default())
        .is_err());
    assert_eq!(fs::read(&original).unwrap(), b"original");
    assert!(path.is_symlink());
}

#[test]
fn search_caps_results_and_cancels_without_mutating_the_catalog() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("indexes")).unwrap();
    let disk = temp.path().join("volume");
    fs::create_dir(&disk).unwrap();
    for index in 0..MAX_RESULTS + 1 {
        fs::write(disk.join(format!("report-{index}")), []).unwrap();
    }
    index(&store, &target(&disk, 7), None);
    let report = search_for(&store, "report-");
    assert_eq!(report.hits.len(), MAX_RESULTS);
    assert_eq!(report.matches, MAX_RESULTS + 1);
    let progress = Progress::default();
    progress.cancel();
    assert!(matches!(
        store.run(Request::Search("report".into()), &progress),
        Err(Error::Stopped)
    ));
    assert_eq!(search_for(&store, "report-").matches, MAX_RESULTS + 1);
}

#[test]
fn symlinked_profile_and_shared_index_directory_are_rejected_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real");
    fs::create_dir(&real).unwrap();
    let alias = temp.path().join("redirect");
    symlink(&real, &alias).unwrap();
    assert!(matches!(
        Store::open(alias.join("catalog")),
        Err(Error::Unsafe)
    ));
    assert!(!real.join("catalog").exists());
    let shared = real.join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(Store::open(shared.clone()), Err(Error::Unsafe)));
    assert!(fs::read_dir(shared).unwrap().next().is_none());
}
