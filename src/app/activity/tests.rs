use super::*;
use crate::{
    app::PawCommander,
    archive::Format,
    conflict::{Answer, Decision},
    fs_ops::TransferKind,
    operations::Progress,
    shortcuts::Command,
    test_ui::ContextExt as _,
    vfs::{
        self,
        file_templates::{NewFile, Source},
        ArchiveEdit, Endpoint,
    },
};
use eframe::{egui, Storage};
use std::fs;

#[derive(Default)]
struct Store(std::collections::HashMap<String, String>);

impl Storage for Store {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

#[test]
fn finder_tags_only_records_confirmed_changes_without_tag_names() {
    use crate::vfs::collections::finder_tags::{edit, Plan, Snapshot};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("item");
    fs::write(&path, b"sample").unwrap();
    let mut feed = Feed::default();
    feed.toggle();
    let mut progress = Progress::default();
    progress.activity = feed.writer();
    let snapshot = Arc::new(Snapshot::read(path.clone(), None, &mut progress).unwrap());
    let mut tags = snapshot.tags.clone();
    Plan {
        snapshot: snapshot.clone(),
        tags: tags.clone(),
    }
    .apply(&mut progress)
    .unwrap();
    assert!(feed.snapshot().is_empty());
    edit(&mut tags, None, "PrivateTag", 2).unwrap();
    Plan {
        snapshot: snapshot.clone(),
        tags,
    }
    .apply(&mut progress)
    .unwrap();
    assert!(Plan {
        tags: Vec::new(),
        snapshot
    }
    .apply(&mut progress)
    .is_err());
    let mut store = Store::default();
    feed.save(&mut store);
    assert!(!store.0[KEY].contains("PrivateTag"));
    let entries = Feed::load(Some(&store)).snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, Kind::FinderTagsChanged);
    assert_eq!(entries[0].path, path);
    assert!(entries[0].from.is_none());
}

#[test]
fn explicit_opt_in_separates_old_workers_and_clear_removes_saved_paths() {
    let mut store = Store::default();
    let mut feed = Feed::load(Some(&store));
    let before = feed.writer();
    let local = Location::Local("/project/file".into());
    before.record(Kind::Opened, &local);
    feed.save(&mut store);
    assert!(!store.0.contains_key(KEY));
    feed.toggle();
    before.record(Kind::Opened, &local);
    let worker = feed.writer();
    worker.record(Kind::Created, &local);
    feed.projects.push("/project".into());
    feed.toggle();
    worker.record(Kind::Renamed, &local);
    feed.save(&mut store);
    let restored = Feed::load(Some(&store));
    assert!(!restored.enabled);
    assert_eq!(restored.projects, [PathBuf::from("/project")]);
    assert_eq!(restored.snapshot().len(), 1);
    assert_eq!(restored.snapshot()[0].kind, Kind::Created);
    feed.toggle();
    worker.record(Kind::Opened, &local);
    assert_eq!(feed.snapshot().len(), 1);
    let stale = feed.writer();
    feed.clear();
    stale.record(Kind::Opened, &local);
    assert!(feed.enabled && feed.snapshot().is_empty() && feed.projects.is_empty());
    feed.save(&mut store);
    assert!(!store.0[KEY].contains("project/"));
    feed.toggle();
    feed.save(&mut store);
    assert!(!store.0.contains_key(KEY));
}

#[test]
fn bounded_native_paths_skip_remote_addresses_and_invalid_profiles() {
    use std::os::unix::ffi::OsStringExt as _;
    let mut feed = Feed::default();
    feed.toggle();
    let worker = feed.writer();
    let remote = Location::Sftp {
        endpoint: Endpoint {
            host: "SECRET_HOST".into(),
            user: "SECRET_LOGIN".into(),
            port: 2222,
            key: Some("/SECRET_KEY".into()),
            jump: None,
        },
        path: "/SECRET_PATH".into(),
    };
    worker.record(Kind::Opened, &remote);
    worker.change(
        Kind::Copied,
        &remote,
        &Location::Local("/tmp/SECRET_DOWNLOAD".into()),
    );
    worker.record(
        Kind::Opened,
        &Location::Archive {
            archive: PathBuf::from("/SECRET_ARCHIVE").into(),
            path: "entry".into(),
        },
    );
    for invalid in [
        "relative",
        "/a/../b",
        "/a\0b",
        &format!("/{}", "x".repeat(MAX_PATH)),
    ] {
        worker.opened(Path::new(invalid));
    }
    assert!(feed.snapshot().is_empty());
    for i in 0..(LIMIT + 2) {
        worker.opened(&PathBuf::from(format!("/project/{i}")));
    }
    let raw = PathBuf::from(std::ffi::OsString::from_vec(b"/project/\xff".to_vec()));
    worker.opened(&raw);
    let mut store = Store::default();
    feed.save(&mut store);
    assert!(!store.0[KEY].contains("SECRET"));
    let loaded = Feed::load(Some(&store));
    let entries = loaded.snapshot();
    assert!(loaded.enabled);
    assert_eq!(entries.len(), LIMIT);
    assert_eq!(entries[0].path, raw);
    assert_eq!(entries.back().unwrap().path, Path::new("/project/3"));
    let mut profile = eframe::get_value::<Profile>(&store, KEY).unwrap();
    profile.entries[0].path = SavedPath::Utf8("/../x".into());
    profile.entries[1].time = i64::MAX;
    profile.projects = vec![SavedPath::Utf8("relative".into())];
    eframe::set_value(&mut store, KEY, &profile);
    let loaded = Feed::load(Some(&store));
    assert!(loaded.projects.is_empty());
    assert_eq!(loaded.snapshot().len(), LIMIT - 2);
    store.set_string(KEY, "broken".into());
    assert!(!Feed::load(Some(&store)).enabled);
}

#[test]
fn project_grouping_uses_component_boundaries_and_newest_destination() {
    let mut feed = Feed {
        projects: vec!["/src".into(), "/src/one".into()],
        grouped: true,
        ..Default::default()
    };
    feed.toggle();
    feed.writer().opened(Path::new("/src/one/file"));
    feed.writer().opened(Path::new("/src/one-more/file"));
    feed.writer().opened(Path::new("/other/place/test"));
    feed.writer().change(
        Kind::Moved,
        &Location::Local("/old/Before".into()),
        &Location::Local("/src/one/nested/after".into()),
    );
    let entries = feed.snapshot();
    let groups = feed.groups(&entries);
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0].0, Path::new("/src/one"));
    assert_eq!(groups[0].1.len(), 2);
    assert_eq!(groups[0].1[0].kind, Kind::Moved);
    assert_eq!(groups[1].0, Path::new("/other/place"));
    assert_eq!(groups[2].0, Path::new("/src"));
    feed.grouped = false;
    feed.query = "before".into();
    assert_eq!(feed.groups(&entries)[0].1.len(), 1);
}

#[test]
fn real_transfer_receipts_use_the_confirmed_target_and_omit_skips_and_failures() {
    let temp = tempfile::tempdir().unwrap();
    let root = Location::Local(temp.path().canonicalize().unwrap());
    let source = root.join("one.txt");
    let dest = root.join("project");
    fs::create_dir(dest.path()).unwrap();
    fs::write(source.path(), "original").unwrap();
    fs::write(dest.join("one.txt").path(), "existing").unwrap();
    let mut feed = Feed::default();
    feed.toggle();
    let mut progress = Progress::default();
    progress.activity = feed.writer();
    let transfer = |progress: &mut Progress, kind, decision| {
        vfs::transfer_with_conflicts(
            std::slice::from_ref(&source),
            &dest,
            kind,
            progress,
            |_| {
                Ok(Answer {
                    decision,
                    apply_to_group: false,
                })
            },
            |_, _| {},
        )
    };
    transfer(&mut progress, TransferKind::Copy, Decision::Skip).unwrap();
    assert!(feed.snapshot().is_empty());
    transfer(&mut progress, TransferKind::Copy, Decision::Replace).unwrap();
    assert_eq!(feed.snapshot()[0].kind, Kind::Replaced);
    transfer(&mut progress, TransferKind::Move, Decision::KeepBoth).unwrap();
    let moved = feed.snapshot()[0].clone();
    assert_eq!(moved.kind, Kind::Moved);
    assert_eq!(moved.from.as_deref(), Some(source.path()));
    assert_ne!(moved.path, dest.join("one.txt").path());
    assert_eq!(fs::read_to_string(&moved.path).unwrap(), "original");
    assert!(!source.path().exists());
    assert!(transfer(&mut progress, TransferKind::Copy, Decision::Skip).is_err());
    assert_eq!(feed.snapshot().len(), 2);
    let mut undo = std::mem::take(&mut progress.undo);
    undo.restore(&mut progress).unwrap();
    assert_eq!(feed.snapshot()[0].kind, Kind::Restored);
    assert_eq!(feed.snapshot()[0].path, source.path());
    vfs::rename_with_undo(&source, "two.txt", &mut progress).unwrap();
    assert_eq!(feed.snapshot()[0].kind, Kind::Renamed);
    assert_eq!(feed.snapshot()[0].path, root.join("two.txt").path());
}

#[test]
fn local_creation_and_archive_updates_never_store_payloads_or_passwords() {
    let temp = tempfile::tempdir().unwrap();
    let root = Location::Local(temp.path().canonicalize().unwrap());
    let mut feed = Feed::default();
    feed.toggle();
    let mut progress = Progress::default();
    progress.activity = feed.writer();
    let file = || NewFile {
        directory: root.clone(),
        name: "example.txt".into(),
        source: Source::Text {
            value: "SECRET_PAYLOAD".into(),
            encoding: Default::default(),
        },
    };
    let created = file().create(&mut progress).unwrap().target;
    assert!(file().create(&mut progress).is_err());
    assert_eq!(feed.snapshot().len(), 1);
    let archive = vfs::create_archive(
        &[created],
        &root,
        "sample.zip",
        Format::Zip,
        Some("SECRET_PASSWORD"),
        &mut progress,
    )
    .unwrap();
    vfs::edit_archive(
        archive.path(),
        ArchiveEdit::Rename {
            entry: "example.txt".into(),
            name: "updated.txt".into(),
        },
        Some("SECRET_PASSWORD"),
        &mut progress,
    )
    .unwrap();
    let mut store = Store::default();
    feed.save(&mut store);
    assert!(!store.0[KEY].contains("SECRET"));
    let entries = feed.snapshot();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].kind, Kind::ArchiveUpdated);
    assert_eq!(entries[1].kind, Kind::Created);
    assert_eq!(entries[2].kind, Kind::Created);
}

#[test]
fn explicit_browsing_is_recorded_once_and_refresh_or_failed_read_is_not() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let child = root.join("child");
    fs::create_dir(&child).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root));
    app.activity.toggle();
    let poll = |app: &mut PawCommander| {
        crate::app::tests::wait_for_directory(app.tab_mut());
        app.poll(&ctx);
    };
    poll(&mut app);
    assert!(app.activity.snapshot().is_empty());
    app.tab_mut().navigate(child.clone().into(), &ctx);
    poll(&mut app);
    app.refresh(&ctx);
    poll(&mut app);
    app.tab_mut().navigate(child.join("absent").into(), &ctx);
    poll(&mut app);
    let entries = app.activity.snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, child);
    app.run_shortcut(Command::Activity, &ctx);
    assert!(app.activity_open() && app.keyboard_blocked(&ctx));
    let _ = ctx.run_test_ui(egui::RawInput::default(), |ui| app.show_activity(ui.ctx()));
    let mut store = Store::default();
    eframe::App::save(&mut app, &mut store);
    assert_eq!(Feed::load(Some(&store)).snapshot().len(), 1);
}

#[test]
fn folder_rules_activity_is_recorded_only_for_confirmed_moves() {
    use crate::vfs::folder_rules::{self, Profile, Rule};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    fs::write(path.join("one.txt"), b"one").unwrap();
    fs::write(path.join("two.txt"), b"two").unwrap();
    let profile = Profile {
        path: path.clone(),
        rules: vec![Rule {
            folder: "Sorted".into(),
            ..Rule::default()
        }],
    };
    let mut feed = Feed::default();
    feed.toggle();
    let mut progress = Progress::default();
    progress.activity = feed.writer();
    let preview = folder_rules::preview(profile.clone(), None, &progress.cancellation()).unwrap();
    assert_eq!(preview.rows.len(), 2);
    let stale = preview.select(&[0, 1].into()).unwrap();
    fs::write(path.join("two.txt"), b"changed").unwrap();
    assert!(stale.execute(&mut progress, |_| {}).is_err());
    assert!(feed.snapshot().is_empty());
    let preview = folder_rules::preview(profile, None, &progress.cancellation()).unwrap();
    let mut moved = None;
    preview
        .select(&[0].into())
        .unwrap()
        .execute(&mut progress, |source| moved = Some(source))
        .unwrap();
    let moved = moved.unwrap();
    let entries = feed.snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, Kind::Moved);
    assert_eq!(entries[0].from.as_deref(), Some(moved.path()));
    assert_eq!(
        entries[0].path,
        path.join("Sorted").join(moved.path().file_name().unwrap())
    );
}

#[test]
fn macro_activity_excludes_reads_unchanged_files_and_cancelled_steps() {
    use crate::vfs::folder_rules::file_macros::{Plan, Step};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let a = Location::Local(path.join("A"));
    let b = Location::Local(path.join("B"));
    fs::create_dir(a.path()).unwrap();
    fs::create_dir(b.path()).unwrap();
    fs::write(a.join("one file.txt").path(), b"one").unwrap();
    let mut feed = Feed::default();
    feed.toggle();
    let mut progress = Progress::default();
    progress.activity = feed.writer();
    let cancellation = progress.cancellation();
    let plan = Plan::build(
        vec![a.join("one file.txt")],
        [Some(a.clone()), Some(b.clone())],
        &[
            Step::Copy,
            Step::Underscores,
            Step::Digest,
            Step::Underscores,
            Step::Move,
        ],
        &cancellation,
    )
    .unwrap();
    let cancelled = plan.execute(&mut progress, |index, _, _| {
        if index == 3 {
            cancellation.request();
        }
    });
    assert!(matches!(
        cancelled,
        Err(crate::operations::TransferError::Cancelled)
    ));
    let entries = feed.snapshot();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].kind, Kind::Renamed);
    assert_eq!(entries[0].path, b.join("one_file.txt").path());
    assert_eq!(entries[1].kind, Kind::Copied);
    assert_eq!(
        entries[1].from.as_deref(),
        Some(a.join("one file.txt").path())
    );
    assert_eq!(entries[1].path, b.join("one file.txt").path());
}

#[test]
fn menu_bar_recents_require_recording_and_distinguish_documents_from_folder_visits() {
    let mut feed = Feed::default();
    assert!(feed.recent_files(12).is_none());
    feed.toggle();
    let writer = feed.writer();
    writer.record(Kind::Opened, &Location::Local("/tmp/directory".into()));
    writer.opened(Path::new("/tmp/a"));
    writer.opened(Path::new("/tmp/b"));
    writer.opened(Path::new("/tmp/a"));
    writer.record(Kind::Created, &Location::Local("/tmp/created".into()));
    assert_eq!(
        feed.recent_files(12).unwrap(),
        [PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]
    );
    let mut store = Store::default();
    feed.save(&mut store);
    let mut restored = Feed::load(Some(&store));
    assert_eq!(restored.recent_files(1).unwrap(), [PathBuf::from("/tmp/a")]);
    restored.toggle();
    assert!(restored.recent_files(12).is_none());
    restored.toggle();
    restored.clear();
    assert!(restored.recent_files(12).unwrap().is_empty());
}
