use super::*;

#[test]
fn list_selection_uses_the_entire_row_when_checkboxes_are_hidden() {
    let root = tempfile::tempdir().unwrap();
    let names = ["alpha.txt", "bravo.txt", "charlie.txt", "delta.txt"];
    for name in names {
        std::fs::write(root.path().join(name), b"fixture").unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    wait_for_directory(app.tab_mut());
    let files = names.map(|name| app.tab().path.join(name));
    app.settings.list_columns = serde_json::from_value(serde_json::json!({
        "show_selection_checkboxes": false,
    }))
    .unwrap();

    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |app: &mut PawCommander, events| {
        let _ = ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| eframe::App::ui(app, ui, &mut frame),
        );
    };
    draw(&mut app, vec![]);
    let positions = files.each_ref().map(|file| {
        let row = ctx.read_response(app.tab().entry_id(file)).unwrap().rect;
        egui::pos2(row.left() + 15.0, row.center().y)
    });
    let mut click = |app: &mut PawCommander, row: usize, modifiers| {
        let pos = positions[row];
        for pressed in [true, false] {
            let mut events = vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ];
            if !pressed {
                // The modifier can be released in the same frame as the click.
                events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            }
            draw(app, events);
        }
    };

    click(&mut app, 0, egui::Modifiers::NONE);
    assert_eq!(app.selected(), vec![files[0].clone()]);
    click(&mut app, 2, egui::Modifiers::COMMAND);
    assert_eq!(app.selected(), vec![files[0].clone(), files[2].clone()]);
    click(&mut app, 1, egui::Modifiers::NONE);
    assert_eq!(app.selected(), vec![files[1].clone()]);
    click(&mut app, 3, egui::Modifiers::SHIFT);
    assert_eq!(app.selected(), files[1..].to_vec());
    click(&mut app, 2, egui::Modifiers::COMMAND);
    assert_eq!(app.selected(), vec![files[1].clone(), files[3].clone()]);
}

#[test]
fn selection_rules_use_only_visible_current_folder_rows() {
    let root = tempfile::tempdir().unwrap();
    for name in [
        "report.TXT",
        "report-2.txt",
        "report.csv",
        "other.txt",
        ".report.txt",
    ] {
        std::fs::write(root.path().join(name), b"fixture").unwrap();
    }
    std::fs::create_dir(root.path().join("report-folder.txt")).unwrap();
    let location = Location::from(root.path().to_path_buf());
    let ctx = egui::Context::default();
    let mut tab = Tab::new(location.clone(), &ctx);
    wait_for_directory(&mut tab);
    tab.filter = "report".into();
    let view = FolderView {
        mode: FolderMode::Columns,
        ..FolderView::default()
    };
    let txt = location.join("report.TXT");
    let txt2 = location.join("report-2.txt");
    let csv = location.join("report.csv");
    let folder = location.join("report-folder.txt");
    *tab.selected = BTreeSet::from([csv.clone(), location.join("other.txt")]);
    let extension = RuleKind::Extension.compile(".txt").unwrap();
    let mut scan = SelectionScan::new(extension, tab.visible(view));
    assert!(!scan.step(&tab.entries, Instant::now()));
    assert!(scan.matches.is_empty());
    assert!(scan.step(&tab.entries, Instant::now() + Duration::from_secs(1)));
    tab.change_selection(view, SelectionChange::Matches(scan.matches));
    assert_eq!(*tab.selected, BTreeSet::from([txt.clone(), txt2.clone()]));
    tab.change_selection(view, SelectionChange::Restore);
    assert_eq!(*tab.selected, BTreeSet::from([csv.clone()]));

    let mask = RuleKind::Mask.compile("REPORT*.TXT").unwrap();
    let mut scan = SelectionScan::new(mask, tab.visible(view));
    assert!(scan.step(&tab.entries, Instant::now() + Duration::from_secs(1)));
    tab.change_selection(view, SelectionChange::Matches(scan.matches));
    assert_eq!(*tab.selected, BTreeSet::from([txt, txt2, folder]));
    tab.change_selection(view, SelectionChange::Invert);
    assert_eq!(*tab.selected, BTreeSet::from([csv]));
    tab.filter = "report-2".into();
    tab.change_selection(view, SelectionChange::Restore);
    assert_eq!(
        *tab.selected,
        BTreeSet::from([location.join("report-2.txt")])
    );
    assert!(tab.previous_selection.is_none());
}

#[test]
fn selection_scan_discards_matches_if_the_visible_rows_change() {
    let root = tempfile::tempdir().unwrap();
    for name in ["first.txt", "second.txt"] {
        std::fs::write(root.path().join(name), b"fixture").unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    wait_for_directory(app.tab_mut());
    let first = app.tab().path.join("first.txt");
    let second = app.tab().path.join("second.txt");
    app.tab_mut().selected.insert(second.clone());
    app.run_shortcut(Command::SelectByMask, &ctx);
    let mut scan = SelectionScan::new(
        RuleKind::Mask.compile("*.txt").unwrap(),
        app.tab().visible(app.folder_view(app.active)),
    );
    // Model a completed slice whose matches have yet to be published.
    scan.next = 1;
    scan.matches.insert(first);
    if let Some(Dialog::SelectionRule { scan: pending, .. }) = &mut app.dialog {
        *pending = Some(scan);
    } else {
        panic!("expected a selection rule dialog");
    }
    app.tab_mut().filter = "second".into();
    let _ = ctx.run_test_ui(egui::RawInput::default(), |ui| app.dialogs(ui.ctx()));
    assert!(app.dialog.is_none());
    assert_eq!(app.selected(), vec![second]);
    assert!(app.tab().previous_selection.is_none());
}

#[test]
fn selection_restore_discards_disappeared_and_replaced_entries_and_is_tab_local() {
    let root = tempfile::tempdir().unwrap();
    let location = Location::from(root.path().to_path_buf());
    let stable = location.join("stable");
    let gone = location.join("gone");
    let replaced = location.join("replaced");
    for file in [&stable, &gone, &replaced] {
        std::fs::write(file.path(), b"fixture").unwrap();
    }
    let ctx = egui::Context::default();
    let mut tab = Tab::new(location.clone(), &ctx);
    wait_for_directory(&mut tab);
    let view = FolderView::default();
    tab.change_selection(view, SelectionChange::All);
    tab.change_selection(view, SelectionChange::Invert);
    let mut other = Tab::new(location.clone(), &ctx);
    wait_for_directory(&mut other);
    other.change_selection(view, SelectionChange::Restore);
    assert!(other.selected.is_empty());

    std::fs::remove_file(gone.path()).unwrap();
    std::fs::remove_file(replaced.path()).unwrap();
    std::fs::create_dir(replaced.path()).unwrap();
    tab.reload(&ctx);
    wait_for_directory(&mut tab);
    std::fs::write(gone.path(), b"fixture").unwrap();
    tab.reload(&ctx);
    wait_for_directory(&mut tab);
    tab.change_selection(view, SelectionChange::Restore);
    assert_eq!(*tab.selected, BTreeSet::from([stable]));
    tab.change_selection(view, SelectionChange::Invert);
    tab.navigate(replaced, &ctx);
    tab.history_go(-1, &ctx);
    wait_for_directory(&mut tab);
    assert!(tab.previous_selection.is_none());
}

#[test]
fn selection_commands_retarget_file_focus_and_keep_select_all_cursor() {
    let root = tempfile::tempdir().unwrap();
    let location = Location::from(root.path().to_path_buf());
    let first = location.join("a.txt");
    let second = location.join("b.csv");
    for file in [&first, &second] {
        std::fs::write(file.path(), b"fixture").unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    wait_for_directory(app.tab_mut());
    let first_id = app.tab().entry_id(&first);
    let second_id = app.tab().entry_id(&second);
    app.tab_mut()
        .rendered_rows
        .extend([(first_id, first.clone()), (second_id, second.clone())]);
    *app.tab_mut().selected = BTreeSet::from([first.clone()]);
    app.tab_mut().cursor = Some(first.clone());
    app.tab_mut().anchor = Some(second.clone());
    ctx.memory_mut(|memory| memory.request_focus(first_id));

    app.run_shortcut(Command::SelectAll, &ctx);
    assert_eq!(app.tab().anchor.as_ref(), Some(&second));
    assert_eq!(app.tab().cursor.as_ref(), Some(&first));
    assert!(app.tab().scroll_to.is_none());
    app.run_shortcut(Command::RestoreSelection, &ctx);
    assert_eq!(app.selected(), vec![first.clone()]);
    // A same-input-batch movement can give focus to a row before it renders.
    app.tab_mut().rendered_rows.remove(&first_id);
    app.run_shortcut(Command::InvertSelection, &ctx);
    assert_eq!(app.selected(), vec![second.clone()]);
    assert!(ctx.memory(|memory| memory.has_focus(second_id)));
    app.run_shortcut(Command::RestoreSelection, &ctx);
    assert_eq!(app.selected(), vec![first.clone()]);
    assert!(ctx.memory(|memory| memory.has_focus(first_id)));
    app.run_pane_action(Action::Shortcut(Command::Trash), &ctx);
    assert!(matches!(app.dialog, Some(Dialog::Trash { ref paths }) if paths == &[first]));
}

#[cfg(target_os = "macos")]
#[test]
fn selection_restore_rejects_same_metadata_replacements_and_keeps_edited_files() {
    let root = tempfile::tempdir().unwrap();
    let location = Location::from(root.path().to_path_buf());
    let edited = location.join("edited.txt");
    let replaced = location.join("replaced.txt");
    for path in [&edited, &replaced] {
        std::fs::write(path.path(), b"old data").unwrap();
    }
    let ctx = egui::Context::default();
    let mut tab = Tab::new(location.clone(), &ctx);
    wait_for_directory(&mut tab);
    let original = tab
        .entries
        .iter()
        .find(|entry| entry.path == replaced)
        .unwrap();
    let original_timestamps = (original.metadata.created, original.modified);
    let original_identity = original.metadata.local_file.unwrap().device_and_inode();
    let view = FolderView::default();
    tab.change_selection(view, SelectionChange::All);
    tab.change_selection(view, SelectionChange::Invert);

    std::fs::write(edited.path(), b"edited in place").unwrap();
    let staged = root.path().join("replacement");
    std::fs::write(&staged, b"new data").unwrap();
    std::fs::rename(staged, replaced.path()).unwrap();
    let mut entries = crate::vfs::read_directory(&location, &|| false).unwrap();
    let replacement = entries
        .iter_mut()
        .find(|entry| entry.path == replaced)
        .unwrap();
    assert_ne!(
        original_identity,
        replacement.metadata.local_file.unwrap().device_and_inode()
    );
    // Model a replacement that preserves the original creation and modification times.
    (replacement.metadata.created, replacement.modified) = original_timestamps;
    tab.entries.replace(entries);
    tab.reconcile_previous_selection();
    tab.change_selection(view, SelectionChange::Restore);
    assert_eq!(*tab.selected, BTreeSet::from([edited]));
}

#[test]
fn preview_follows_visible_selection_across_edits_filters_and_reload() {
    let ctx = egui::Context::default();
    let root = tempfile::tempdir().unwrap();
    let mut tab = Tab::new(root.path().to_path_buf().into(), &ctx);
    wait_for_directory(&mut tab);
    let entry = |name: &str, size| FileEntry {
        path: root.path().join(name).into(),
        name: name.into(),
        is_dir: false,
        is_symlink: false,
        size,
        modified: None,
        metadata: Default::default(),
    };
    let a = entry("a.txt", 1);
    let b = entry("b.txt", 2);
    let hidden = entry(".hidden", 3);
    tab.entries.replace(vec![b.clone(), hidden.clone()]);
    let mut view = FolderView::default();
    let check = |tab: &mut Tab, view, expected: Option<(&str, u64)>, count| {
        for _ in 0..2 {
            let (first, actual) = tab.preview_selection(view);
            assert_eq!(first.map(|e| (e.name.as_str(), e.size)), expected);
            assert_eq!(actual, count);
        }
    };
    check(&mut tab, view, None, 0);
    tab.selected
        .extend([a.path.clone(), b.path.clone(), hidden.path.clone()]);
    check(&mut tab, view, Some(("b.txt", 2)), 1);
    tab.entries.extend(vec![a.clone()]);
    check(&mut tab, view, Some(("a.txt", 1)), 2);
    view.hidden = true;
    check(&mut tab, view, Some((".hidden", 3)), 3);
    view.order.descending = true;
    check(&mut tab, view, Some(("b.txt", 2)), 3);
    tab.filter = "txt".into();
    check(&mut tab, view, Some(("b.txt", 2)), 2);
    tab.selected.remove(&b.path);
    check(&mut tab, view, Some(("a.txt", 1)), 1);
    let snapshot = tab.visible(view);
    tab.entries.replace(vec![b, hidden, entry("a.txt", 42)]);
    assert!(!Rc::ptr_eq(&snapshot, &tab.visible(view)));
    check(&mut tab, view, Some(("a.txt", 42)), 1);
    // Equal display names and sort keys need not identify the same path.
    let mut refreshed = tab.entries.to_vec();
    refreshed[2].path = root.path().join("other").into();
    tab.entries.replace(refreshed);
    check(&mut tab, view, None, 0);
    tab.filter.clear();
    check(&mut tab, view, Some((".hidden", 3)), 1);
    tab.selected.clear();
    check(&mut tab, view, None, 0);

    tab.entries
        .replace(vec![entry("a.txt", 1), entry("a.txt", 10)]);
    tab.selected.insert(a.path);
    view.order.key = Sort::Size;
    check(&mut tab, view, Some(("a.txt", 1)), 2);
}

#[test]
fn refresh_reorders_rows_when_the_active_sort_keys_change() {
    let root = tempfile::tempdir().unwrap();
    let mut tab = Tab::new(root.path().to_path_buf().into(), &egui::Context::default());
    wait_for_directory(&mut tab);
    let mut entries: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|name| FileEntry {
            path: root.path().join(name).into(),
            name: name.into(),
            is_dir: false,
            is_symlink: false,
            size: 1,
            modified: None,
            metadata: Default::default(),
        })
        .collect();
    tab.entries.replace(entries.clone());
    tab.sort = Sort::Size;
    assert_eq!(*visible_rows(&tab, false), [0, 1]);
    entries[0].size = 2;
    tab.entries.replace(entries.clone());
    assert_eq!(*visible_rows(&tab, false), [1, 0]);
    tab.sort = Sort::Modified;
    assert_eq!(*visible_rows(&tab, false), [0, 1]);
    entries[0].modified = Some(std::time::UNIX_EPOCH);
    tab.entries.replace(entries.clone());
    assert_eq!(*visible_rows(&tab, false), [1, 0]);
    entries[0].is_dir = true;
    tab.entries.replace(entries);
    assert_eq!(*visible_rows(&tab, false), [0, 1]);
}

#[test]
fn filters_sort_and_range_selection() {
    let ctx = egui::Context::default();
    let root = tempfile::tempdir().unwrap();
    let mut tab = Tab::new(root.path().to_path_buf().into(), &ctx);
    tab.entries.replace(
        [
            ("z.txt", false),
            ("B", true),
            ("a.txt", false),
            (".hidden", false),
        ]
        .into_iter()
        .map(|(name, is_dir)| FileEntry {
            path: root.path().join(name).into(),
            name: name.into(),
            is_dir,
            is_symlink: false,
            size: 1,
            modified: None,
            metadata: Default::default(),
        })
        .collect(),
    );
    let visible = visible_rows(&tab, false);
    assert_eq!(visible.as_slice(), &[1, 2, 0]);
    tab.choose(1, &visible, egui::Modifiers::NONE);
    tab.choose(0, &visible, egui::Modifiers::SHIFT);
    assert_eq!(tab.selected.len(), 3);
    tab.filter = "TXT".into();
    assert_eq!(visible_rows(&tab, false).as_slice(), &[2, 0]);
    tab.descending = true;
    tab.filter.clear();
    assert_eq!(visible_rows(&tab, false).as_slice(), &[1, 0, 2]);
}

#[test]
fn visible_rows_follow_batches_query_changes_and_replacements() {
    let ctx = egui::Context::default();
    let root = tempfile::tempdir().unwrap();
    let mut tab = Tab::new(root.path().to_path_buf().into(), &ctx);
    let entry = |name: &str, size: u64, is_dir: bool| FileEntry {
        path: root.path().join(name).into(),
        name: name.into(),
        is_dir,
        is_symlink: false,
        size,
        modified: Some(std::time::UNIX_EPOCH + Duration::from_secs(size)),
        metadata: Default::default(),
    };
    let (tx, load) = DirectoryLoad::channel(DirectoryLoadMode::Progressive);
    tab.loading = Some(load);
    tx.send(DirectoryRead::Batch(vec![
        entry("z.txt", 20, false),
        entry("Ä.txt", 4, false),
        entry(".hidden", 8, false),
    ]))
    .unwrap();
    assert!(tab.poll());
    let initial = visible_rows(&tab, false);
    assert_eq!(initial.as_slice(), &[0, 1]);
    assert!(Rc::ptr_eq(&initial, &visible_rows(&tab, false)));
    tab.descending = true;
    assert_eq!(visible_rows(&tab, false).as_slice(), &[1, 0]);

    tx.send(DirectoryRead::Batch(vec![
        entry("D", 2, true),
        entry("ä.txt", 4, false),
    ]))
    .unwrap();
    assert!(tab.poll());
    assert_eq!(visible_rows(&tab, false).as_slice(), &[3, 4, 1, 0]);
    assert_eq!(initial.as_slice(), &[0, 1]);
    tab.filter = "Ä.TXT".into();
    assert_eq!(visible_rows(&tab, false).as_slice(), &[4, 1]);
    tab.filter.clear();
    assert_eq!(visible_rows(&tab, true).as_slice(), &[3, 4, 1, 0, 2]);
    tab.sort = Sort::Modified;
    assert_eq!(visible_rows(&tab, true).as_slice(), &[3, 0, 2, 4, 1]);

    tx.send(DirectoryRead::Finished(Ok(None))).unwrap();
    assert!(!tab.poll());
    let (tx, load) = DirectoryLoad::channel(DirectoryLoadMode::Reload);
    tab.loading = Some(load);
    let mut replacement = tab.entries.to_vec();
    replacement[0] = entry("B.txt", 1, false);
    tx.send(DirectoryRead::Finished(Ok(Some(replacement))))
        .unwrap();
    assert!(!tab.poll());
    assert_eq!(visible_rows(&tab, true).as_slice(), &[3, 2, 4, 1, 0]);
    tab.sort = Sort::Name;
    tab.filter = "B.TXT".into();
    assert_eq!(visible_rows(&tab, false).as_slice(), &[0]);

    let next = tempfile::tempdir().unwrap();
    std::fs::write(next.path().join("next"), "").unwrap();
    tab.navigate(next.path().to_path_buf().into(), &ctx);
    assert!(visible_rows(&tab, false).is_empty());
    wait_for_directory(&mut tab);
    assert_eq!(visible_rows(&tab, false).as_slice(), &[0]);
    assert_eq!(tab.entries[0].name, "next");
}
