use super::*;
use std::{
    ffi::CString,
    fs::{self, File, FileTimes},
    os::unix::fs::{symlink, PermissionsExt},
    time::{Duration, UNIX_EPOCH},
};

fn fixture() -> (tempfile::TempDir, Store, Folder) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tree");
    fs::create_dir(&root).unwrap();
    let store = Store::open(dir.path().join("storage")).unwrap();
    let folder = scan::identify(&root, &store).unwrap();
    (dir, store, folder)
}

fn save(store: &Store, folder: &Folder) -> Row {
    run_in(store, Request::Save(folder.clone()), &Progress::default())
        .unwrap()
        .rows
        .remove(0)
}

fn stored(store: &Store, row: &Row) -> PathBuf {
    store.directory.join(format!("{}.pcsnap", row.id))
}

fn compare(store: &Store, folder: &Folder, row: &Row) -> Changes {
    run_in(
        store,
        Request::Compare(folder.clone(), Box::new(row.clone())),
        &Progress::default(),
    )
    .unwrap()
    .changes
    .unwrap()
}

fn fifo(path: &Path) {
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a NUL-terminated disposable fixture path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
}

#[test]
fn captures_hidden_items_dates_and_all_four_groups_without_opening_files_or_links() {
    let (tmp, store, folder) = fixture();
    let root = &folder.path;
    let private = tmp.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("outside"), b"not in snapshot").unwrap();
    symlink(&private, root.join("link")).unwrap();
    symlink(root, root.join("loop")).unwrap();
    symlink(private.join("missing"), root.join("dangling")).unwrap();
    fs::write(root.join(".old"), b"file contents must not be stored").unwrap();
    fs::write(root.join("dated"), b"same length").unwrap();
    fifo(&root.join("pipe"));
    let row = save(&store, &folder);
    let summary = row.summary.as_ref().unwrap();
    assert_eq!((summary.entries, summary.unreadable), (6, 1));
    let bytes = fs::read(stored(&store, &row)).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("file contents must not be stored"));
    let old = storage::load(&store, &row, &Progress::default()).unwrap();
    assert_eq!(old.tree[Path::new("link")].unwrap().kind, Kind::Link);
    assert!(!old.tree.contains_key(Path::new("link/outside")));
    assert_eq!(old.tree[Path::new(".old")].unwrap().size, 32);
    fs::remove_file(root.join(".old")).unwrap();
    fs::write(root.join("added"), b"new").unwrap();
    File::open(root.join("dated"))
        .unwrap()
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1700000000)))
        .unwrap();
    let changes = compare(&store, &folder, &row);
    assert_eq!(changes.before, summary.millis);
    assert!(changes.after >= changes.before);
    for (group, name) in [
        (Group::Added, "added"),
        (Group::Missing, ".old"),
        (Group::Modified, "dated"),
        (Group::Unreadable, "pipe"),
    ] {
        let items = &changes.groups[group as usize];
        assert_eq!(items.len(), 1, "{group:?}");
        assert_eq!(items[0].path, Path::new(name));
    }
    assert_eq!(
        changes.groups[Group::Modified as usize][0]
            .after
            .unwrap()
            .modified
            .0,
        1700000000
    );
    assert_eq!(fs::read(stored(&store, &row)).unwrap(), bytes);
}

#[test]
fn unreadable_ancestor_suppresses_false_missing_and_added_descendants_in_both_directions() {
    let (_tmp, store, folder) = fixture();
    let root = &folder.path;
    fs::create_dir(root.join("d")).unwrap();
    fs::write(root.join("d/child"), b"kept").unwrap();
    let row = save(&store, &folder);
    let partial = || {
        let mut old = storage::load(&store, &row, &Progress::default()).unwrap();
        old.tree.remove(Path::new("d/child"));
        old.tree.insert("d".into(), None);
        old
    };
    for reverse in [true, false] {
        let full = scan::read(&folder, &store, &Progress::default()).unwrap();
        let (a, b) = if reverse {
            (partial(), full)
        } else {
            (full, partial())
        };
        let changes = Changes::between(a, b, &Progress::default()).unwrap();
        assert_eq!(changes.groups.each_ref().map(Vec::len), [0, 0, 0, 1]);
        assert_eq!(changes.groups[3][0].path, Path::new("d"));
    }
}

#[test]
fn interrupted_writes_and_comparisons_leave_existing_snapshots_and_sources_intact() {
    let (_tmp, store, folder) = fixture();
    fs::write(folder.path.join("keep"), b"safe").unwrap();
    let row = save(&store, &folder);
    let original = fs::read(stored(&store, &row)).unwrap();
    let measurement = scan::read(&folder, &store, &Progress::default()).unwrap();
    let progress = Progress::default();
    progress.cancel();
    assert!(matches!(
        storage::publish(&store, measurement, &progress),
        Err(Error::Stopped)
    ));
    assert!(matches!(
        scan::read(&folder, &store, &progress),
        Err(Error::Stopped)
    ));
    assert!(matches!(
        storage::load(&store, &row, &progress),
        Err(Error::Stopped)
    ));
    assert!(matches!(
        storage::remove(&store, &row, &progress),
        Err(Error::Stopped)
    ));
    assert_eq!(fs::read_dir(&store.directory).unwrap().count(), 2);
    assert_eq!(fs::read(stored(&store, &row)).unwrap(), original);
    assert_eq!(fs::read(folder.path.join("keep")).unwrap(), b"safe");
}

#[test]
fn dated_snapshots_survive_reopening_and_individual_offline_removal() {
    let (_tmp, store, folder) = fixture();
    fs::write(folder.path.join("file"), b"first").unwrap();
    fs::hard_link(folder.path.join("file"), folder.path.join("alias")).unwrap();
    let mut m = scan::read(&folder, &store, &Progress::default()).unwrap();
    m.summary.millis = 1700000000123;
    let a = storage::publish(&store, m, &Progress::default()).unwrap();
    fs::write(folder.path.join("file"), b"second").unwrap();
    let b = save(&store, &folder);
    assert_ne!(a.id, b.id);
    let location = store.directory.clone();
    drop(store);
    let store = Store::open(location).unwrap();
    let entries = storage::inventory(&store, &Progress::default()).unwrap();
    assert_eq!(entries[0].id, b.id);
    let old = storage::load(&store, &entries[1], &Progress::default()).unwrap();
    let item = old.tree[Path::new("file")].unwrap();
    assert_eq!(old.summary.millis, 1700000000123);
    assert_eq!(item.size, 5);
    assert_eq!(item.inode, old.tree[Path::new("alias")].unwrap().inode);
    assert_eq!(item.allocated % 512, 0);
    let moved = folder.path.with_file_name("offline");
    fs::rename(&folder.path, &moved).unwrap();
    let list = run_in(
        &store,
        Request::List(Some(folder.path)),
        &Progress::default(),
    )
    .unwrap();
    assert!(list.current.is_none());
    let result = run_in(&store, Request::Delete(Box::new(a)), &Progress::default()).unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0].id, b.id);
    assert_eq!(fs::read(moved.join("file")).unwrap(), b"second");
}

#[test]
fn replacement_folder_or_snapshot_never_inherits_a_confirmed_operation() {
    let (_tmp, store, folder) = fixture();
    let a = save(&store, &folder);
    let m = scan::read(&folder, &store, &Progress::default()).unwrap();
    fs::rename(&folder.path, folder.path.with_file_name("old")).unwrap();
    fs::create_dir(&folder.path).unwrap();
    assert!(matches!(
        storage::publish(&store, m, &Progress::default()),
        Err(Error::Changed)
    ));
    let new = scan::identify(&folder.path, &store).unwrap();
    assert_ne!(new, folder);
    assert!(matches!(
        run_in(
            &store,
            Request::Compare(new, Box::new(a.clone())),
            &Progress::default()
        ),
        Err(Error::Changed)
    ));
    let path = stored(&store, &a);
    let replacement = store.directory.join("other");
    fs::copy(&path, &replacement).unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(matches!(
        storage::remove(&store, &a, &Progress::default()),
        Err(Error::Changed)
    ));
    assert!(path.exists());
}

#[test]
fn refuses_unsafe_metadata_files_links_and_overbroad_permissions() {
    let (tmp, store, folder) = fixture();
    let a = save(&store, &folder);
    let path = stored(&store, &a);
    assert_eq!(
        fs::metadata(&store.directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let alias = tmp.path().join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert!(matches!(
        storage::inventory(&store, &Progress::default()),
        Err(Error::Unsafe)
    ));
    fs::remove_file(&alias).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        storage::inventory(&store, &Progress::default()),
        Err(Error::Unsafe)
    ));
    fs::rename(&path, &alias).unwrap();
    symlink(&alias, &path).unwrap();
    assert!(storage::remove(&store, &a, &Progress::default()).is_err());
    assert!(alias.exists());
    let linked = tmp.path().join("linked");
    symlink(&folder.path, &linked).unwrap();
    assert!(scan::identify(&linked, &store).is_err());
    assert!(matches!(
        scan::identify(&store.directory, &store),
        Err(Error::Unsafe)
    ));
}

#[test]
fn rejects_damaged_records_and_unsafe_paths_before_reporting_any_changes() {
    let (_tmp, store, folder) = fixture();
    for path in [
        b"".as_slice(),
        b"/absolute",
        b"../escape",
        b"d/./child",
        b"d//child",
        b"d/",
        b"a\0b",
    ] {
        assert!(matches!(relative(path), Err(Error::Invalid)));
    }
    fs::write(folder.path.join("file"), b"data").unwrap();
    let a = save(&store, &folder);
    let path = stored(&store, &a);
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, &bytes).unwrap();
    let current = storage::inventory(&store, &Progress::default())
        .unwrap()
        .remove(0);
    assert!(matches!(
        storage::load(&store, &current, &Progress::default()),
        Err(Error::Invalid)
    ));
    bytes[10] ^= 1;
    fs::write(&path, &bytes).unwrap();
    let broken = storage::inventory(&store, &Progress::default())
        .unwrap()
        .remove(0);
    assert!(broken.summary.is_none());
    storage::remove(&store, &broken, &Progress::default()).unwrap();
    assert!(folder.path.join("file").exists());
}

#[test]
fn store_is_excluded_from_its_own_ancestor_and_depth_limit_keeps_the_old_snapshot() {
    let (tmp, store, folder) = fixture();
    let old = save(&store, &folder);
    let parent = scan::identify(tmp.path(), &store).unwrap();
    let tree = scan::read(&parent, &store, &Progress::default())
        .unwrap()
        .tree;
    assert_eq!(tree[Path::new("storage")], None);
    assert!(!tree.contains_key(Path::new("storage/catalog.lock")));
    let mut path = folder.path.clone();
    for _ in 0..129 {
        path.push("d");
        fs::create_dir(&path).unwrap();
    }
    assert!(matches!(
        run_in(&store, Request::Save(folder), &Progress::default()),
        Err(Error::Limit)
    ));
    let rows = storage::inventory(&store, &Progress::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, old.id);
}

#[test]
fn unsafe_store_permissions_or_replaced_lock_abort_publication() {
    let (_temp, store, folder) = fixture();
    let m = scan::read(&folder, &store, &Progress::default()).unwrap();
    fs::set_permissions(&store.directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        storage::publish(&store, m, &Progress::default()),
        Err(Error::Unsafe)
    ));
    fs::set_permissions(&store.directory, fs::Permissions::from_mode(0o700)).unwrap();
    let lock = store.directory.join("catalog.lock");
    fs::rename(&lock, store.directory.join("previous.lock")).unwrap();
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(lock)
        .unwrap();
    assert!(matches!(
        storage::inventory(&store, &Progress::default()),
        Err(Error::Changed)
    ));
    assert_eq!(fs::read_dir(&store.directory).unwrap().count(), 2);
}
