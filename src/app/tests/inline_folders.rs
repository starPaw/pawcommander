use super::*;
use crate::app::inline_folders::Status;
use std::fs;

fn finish(tab: &mut Tab, ctx: &egui::Context) {
    wait_for_directory(tab);
    let deadline = Instant::now() + Duration::from_secs(5);
    while tab.inline.busy() {
        assert!(Instant::now() < deadline, "timed out waiting for a branch");
        tab.poll_inline(ctx);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn names(tab: &Tab, view: FolderView) -> Vec<&str> {
    tab.visible(view)
        .iter()
        .map(|&i| tab.entries[i].name.as_str())
        .collect()
}

#[test]
fn branches_sort_and_filter_independently_and_collapse_excludes_hidden_selections() {
    let dir = tempfile::tempdir().unwrap();
    let root = Location::from(dir.path().to_owned());
    let boards = root.join("boards");
    let source = root.join("source");
    let sub = source.join("sub");
    let deep = sub.join("deep");
    fs::create_dir(boards.path()).unwrap();
    fs::create_dir_all(deep.path()).unwrap();
    for file in [
        "boards/z",
        "source/sub/deep/f",
        "source/a",
        "source/b",
        "cinema.jpg",
        "source/.hidden",
    ] {
        fs::write(dir.path().join(file), file).unwrap();
    }
    let ctx = egui::Context::default();
    let mut tab = Tab::new(root.clone(), &ctx);
    let mut view = FolderView::default();
    finish(&mut tab, &ctx);
    expand_inline(&mut tab, &[&source, &boards], 7, view, &ctx);
    expand_inline(&mut tab, &[&sub], 8, view, &ctx);
    expand_inline(&mut tab, &[&deep], 9, view, &ctx);
    assert_eq!(
        names(&tab, view),
        [
            "boards",
            "z",
            "source",
            "sub",
            "deep",
            "f",
            "a",
            "b",
            "cinema.jpg"
        ]
    );
    let rows = tab.visible(view);
    assert_eq!(
        rows.iter()
            .map(|&i| tab.inline_depth(i))
            .collect::<Vec<_>>(),
        [0, 1, 0, 1, 2, 3, 1, 1, 0]
    );
    view.order.descending = true;
    assert_eq!(
        names(&tab, view),
        [
            "source",
            "sub",
            "deep",
            "f",
            "b",
            "a",
            "boards",
            "z",
            "cinema.jpg"
        ]
    );
    tab.filter = "F".into();
    assert_eq!(names(&tab, view), ["source", "sub", "deep", "f"]);
    tab.filter.clear();
    view.order.descending = false;
    assert_eq!(
        names(
            &tab,
            FolderView {
                mode: FolderMode::Grid,
                ..view
            }
        ),
        ["boards", "source", "cinema.jpg"]
    );
    tab.choose(rows[1], &rows, egui::Modifiers::NONE);
    for _ in 0..4 {
        tab.move_selection(1, view, true);
    }
    assert_eq!(tab.selected.len(), 5);
    assert_eq!(
        tab.selected_visible(view),
        [boards.join("z"), source.clone()]
    );
    assert_eq!(tab.cursor, Some(deep.join("f")));
    tab.remember_selection(&rows);
    tab.toggle_inline(&source, view, &ctx);
    assert_eq!(tab.cursor, Some(source.clone()));
    assert_eq!(tab.focused_cursor(&ctx), Some(tab.entry_id(&source)));
    assert_eq!(tab.selected.len(), 2);
    assert_eq!(tab.previous_selection.as_ref().unwrap().len(), 2);
    assert_eq!(names(&tab, view), ["boards", "z", "source", "cinema.jpg"]);
    assert_eq!(tab.path, root);
    assert_eq!(tab.history, [root]);
    expand_inline(&mut tab, &[&source], 7, view, &ctx);
    assert_eq!(tab.selected_visible(view), [boards.join("z"), source]);
}

#[test]
fn stale_reads_cannot_reopen_after_collapse_navigation_tab_change_or_mode_switch() {
    let dir = tempfile::tempdir().unwrap();
    let root = Location::from(dir.path().to_owned());
    let source = root.join("source");
    fs::create_dir(source.path()).unwrap();
    fs::write(source.join("inside").path(), b"x").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(dir.path().into()));
    let view = app.folder_view(0);
    finish(app.tab_mut(), &ctx);
    let peer = app.panes[1].tab().path.clone();
    let id = app.tab().id;
    let toggle = || Action::ToggleFolder(0, id, source.clone());
    app.action(toggle(), &ctx);
    assert!(app.tab().inline.busy());
    app.action(toggle(), &ctx);
    assert!(!app.tab().inline.busy());
    assert_eq!(app.tab().inline_status(0), Some(Status::Closed));
    app.action(toggle(), &ctx);
    app.action(Action::NewTab(0), &ctx);
    finish(app.tab_mut(), &ctx);
    app.action(toggle(), &ctx);
    finish(&mut app.panes[0].tabs[0], &ctx);
    assert_eq!(names(app.tab(), view), ["source"]);
    assert_eq!(names(&app.panes[0].tabs[0], view), ["source", "inside"]);
    assert_eq!(app.panes[1].tab().path, peer);
    app.panes[0].select_tab(0);
    app.tab_mut().select_revealed(source.join("inside"));
    app.change_folder_view(0, FolderViewChange::Mode(FolderMode::Columns));
    assert!(app.selected().is_empty());
    assert!(app.tab().selected.is_empty());
    assert_eq!(names(app.tab(), app.folder_view(0)), ["source"]);
    app.change_folder_view(0, FolderViewChange::Mode(FolderMode::List));
    app.action(toggle(), &ctx);
    app.tab_mut().navigate(source.clone(), &ctx);
    finish(app.tab_mut(), &ctx);
    assert_eq!(names(app.tab(), view), ["inside"]);
    assert_eq!(app.tab().history, [root, source]);
}

#[test]
fn retry_empty_refresh_replacement_and_scroll_anchor_for_delayed_insert() {
    let dir = tempfile::tempdir().unwrap();
    let root = Location::from(dir.path().to_owned());
    let source = root.join("source");
    fs::create_dir(source.path()).unwrap();
    for n in 0..100 {
        fs::write(root.join(format!("row-{n:03}")).path(), []).unwrap();
    }
    let ctx = egui::Context::default();
    let mut tab = Tab::new(root, &ctx);
    let view = FolderView::default();
    finish(&mut tab, &ctx);
    fs::remove_dir(source.path()).unwrap();
    tab.toggle_inline(&source, view, &ctx);
    finish(&mut tab, &ctx);
    assert!(matches!(
        tab.inline_status(tab.visible(view)[0]),
        Some(Status::Error(_))
    ));
    assert!(tab.error.is_none());
    fs::create_dir(source.path()).unwrap();
    tab.toggle_inline(&source, view, &ctx);
    finish(&mut tab, &ctx);
    assert_eq!(tab.inline_status(tab.visible(view)[0]), Some(Status::Empty));
    tab.file_scroll_geometry = Some((1, 25.0));
    tab.scroll_offset = 1003.0;
    let child = source.join("new");
    fs::write(child.path(), "content").unwrap();
    tab.reload(&ctx);
    finish(&mut tab, &ctx);
    let rows = tab.visible(view);
    assert_eq!(tab.entries[rows[1]].path, child);
    tab.restore_inline_scroll(&rows, 25.0);
    assert!((tab.scroll_restore.unwrap() - 1028.0).abs() < 0.01);
    tab.select_revealed(child.clone());
    fs::remove_file(child.path()).unwrap();
    fs::remove_dir(source.path()).unwrap();
    fs::write(source.path(), b"replaced").unwrap();
    tab.start_load(&ctx, true);
    finish(&mut tab, &ctx);
    assert!(tab.selected.is_empty() && tab.cursor.is_none());
    assert!(!tab.entries.iter().any(|entry| entry.path == child));
    assert!(tab.inline_status(tab.visible(view)[0]).is_none());
}

#[test]
fn arrow_keys_walk_visible_rows_and_respect_custom_bindings() {
    use egui::{Key, Modifiers};
    let dir = tempfile::tempdir().unwrap();
    let root = Location::from(dir.path().to_owned());
    let source = root.join("source");
    fs::create_dir(source.path()).unwrap();
    for name in ["a", "b"] {
        fs::write(source.join(name).path(), name).unwrap();
    }
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut frame = eframe::Frame::_new_kittest();
    let mut app = PawCommander::new(&cc, Some(dir.path().into()));
    finish(app.tab_mut(), &ctx);
    app.tab_mut().select_revealed(source.clone());
    let mut key = |app: &mut PawCommander, key, modifiers| {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1200.0, 720.0),
            )),
            events: [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .collect(),
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, &ctx, &mut input);
        let _ = ctx.run_test_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        });
    };
    key(&mut app, Key::ArrowRight, Modifiers::NONE);
    finish(app.tab_mut(), &ctx);
    assert_eq!(app.tab().entries.len(), 3);
    key(&mut app, Key::ArrowRight, Modifiers::NONE);
    assert_eq!(app.selected(), [source.join("a")]);
    key(&mut app, Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(app.selected(), [source.join("a"), source.join("b")]);
    key(&mut app, Key::ArrowLeft, Modifiers::NONE);
    assert_eq!(app.selected(), [source]);
    key(&mut app, Key::ArrowLeft, Modifiers::NONE);
    assert_eq!(app.tab().entries.len(), 1);
    app.settings.shortcuts = serde_json::from_value(serde_json::json!({
        "overrides":{"NewTab":shortcuts::chord(Key::ArrowRight,Modifiers::NONE)}
    }))
    .unwrap();
    key(&mut app, Key::ArrowRight, Modifiers::NONE);
    assert_eq!(app.panes[0].tabs.len(), 2);
    assert!(!app.panes[0].tabs[0].inline.busy());
}

#[test]
fn filtered_bulk_actions_do_not_include_unmatched_parent_or_hidden_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let root = Location::from(dir.path().to_owned());
    let source = root.join("source");
    fs::create_dir(source.path()).unwrap();
    for path in ["source/a.txt", "source/private.bin", "z.txt"] {
        fs::write(dir.path().join(path), []).unwrap();
    }
    let ctx = egui::Context::default();
    let view = FolderView::default();
    let mut tab = Tab::new(root.clone(), &ctx);
    finish(&mut tab, &ctx);
    expand_inline(&mut tab, &[&source], 4, view, &ctx);
    tab.filter = "txt".into();
    let expected = [source.join("a.txt"), root.join("z.txt")];
    let rows = tab.visible(view);
    assert_eq!(names(&tab, view), ["source", "a.txt", "z.txt"]);
    assert!(tab.entries.context_only(rows[0]));
    tab.change_selection(view, SelectionChange::All);
    assert_eq!(tab.selected_visible(view), expected);
    tab.change_selection(view, SelectionChange::Invert);
    assert!(tab.selected.is_empty());
    tab.choose(rows[2], &rows, egui::Modifiers::NONE);
    tab.choose(rows[0], &rows, egui::Modifiers::SHIFT);
    assert_eq!(tab.selected_visible(view), expected);
    tab.filter.clear();
    tab.change_selection(view, SelectionChange::All);
    assert_eq!(tab.selected_visible(view), [source, root.join("z.txt")]);
}

#[test]
fn explicit_disclosure_does_not_wait_for_a_paused_file_operation() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("item"), []).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(dir.path().into()));
    finish(app.tab_mut(), &ctx);
    let _held = hold_queue(&mut app);
    app.action(Action::ToggleFolder(0, app.tab().id, source.into()), &ctx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.tab().inline.busy() {
        assert!(Instant::now() < deadline);
        app.poll(&ctx);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.jobs.current.is_some());
    assert_eq!(names(app.tab(), app.folder_view(0)), ["source", "item"]);
}
