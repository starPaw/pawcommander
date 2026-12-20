use super::*;

#[test]
fn inline_rows_keep_same_named_files_distinct_for_preview_drag_and_mutations() {
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let product = base.join("product");
    let boards = Location::Local(product.join("boards"));
    let source = Location::Local(product.join("source"));
    let destination = Location::Local(base.join("destination"));
    for folder in [&boards, &source, &destination] {
        fs::create_dir_all(folder.path()).unwrap();
    }
    let first = boards.join("same.txt");
    let second = source.join("same.txt");
    fs::write(first.path(), b"first").unwrap();
    fs::write(second.path(), b"second").unwrap();

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(product));
    wait_for_directory(app.tab_mut());
    let view = app.folder_view(app.active);
    let tab = app.tab_mut();
    expand_inline(tab, &[&boards, &source], 4, view, &ctx);
    let rows = tab.visible(view);
    let index = |tab: &Tab, path: &Location| {
        *rows
            .iter()
            .find(|&&i| &tab.entries[i].path == path)
            .unwrap()
    };
    let second_row = index(tab, &second);
    tab.choose(second_row, &rows, egui::Modifiers::NONE);
    assert_eq!(tab.preview_selection(view).0.unwrap().path, second);
    assert_eq!(app.quick_look_entry(None).unwrap().path, second);
    let dragged = app.tab_mut().drag_paths(second_row, &rows);
    assert_eq!(dragged, std::slice::from_ref(&second));

    let tab = app.tab_mut();
    tab.choose(index(tab, &first), &rows, egui::Modifiers::COMMAND);
    let pair = tab.drag_paths(second_row, &rows);
    assert_eq!(pair, [first.clone(), second.clone()]);
    // Two identical targets must fail before either original moves.
    assert!(fs_ops::transfer(&pair, &destination, TransferKind::Move).is_err());
    assert!(!destination.join("same.txt").path().exists());
    tab.choose(index(tab, &source), &rows, egui::Modifiers::COMMAND);
    let roots = tab.drag_paths(second_row, &rows);
    assert_eq!(roots, [first.clone(), source]);
    app.action(Action::Trash, &ctx);
    assert!(matches!(app.dialog.take(), Some(Dialog::Trash { paths }) if paths == roots));

    app.tab_mut()
        .choose(second_row, &rows, egui::Modifiers::NONE);
    app.action(Action::Trash, &ctx);
    let mut draw = || ctx.run_test_ui(Default::default(), |ui| app.dialogs(ui.ctx()));
    draw();
    let text = operation_footer_text(&draw());
    assert!(text.contains(&Path::new("source").join("same.txt").display().to_string()));
    assert!(matches!(app.dialog.take(), Some(Dialog::Trash { paths }) if paths == dragged));

    fs_ops::transfer(&dragged, &destination, TransferKind::Copy).unwrap();
    assert_eq!(
        fs::read(destination.join("same.txt").path()).unwrap(),
        b"second"
    );
    app.action(Action::Rename, &ctx);
    let Some(Dialog::Rename { source, .. }) = app.dialog.take() else {
        panic!("expected a rename of the nested file");
    };
    assert_eq!(source, second);
    let renamed = fs_ops::rename_entry(&source, "renamed.txt").unwrap();
    assert_eq!(renamed, second.parent().unwrap().join("renamed.txt"));
    fs_ops::transfer(&[renamed], &destination, TransferKind::Move).unwrap();
    assert_eq!(
        fs::read(destination.join("renamed.txt").path()).unwrap(),
        b"second"
    );
    assert_eq!(fs::read(first.path()).unwrap(), b"first");
}

#[test]
fn dragging_rows_and_tiles_preserves_visible_group_and_transfers_files() {
    exercise_file_drag(false);
}

#[cfg(target_os = "macos")]
#[test]
fn fast_drag_claims_the_pressed_row_before_crossing_to_another_pane() {
    exercise_file_drag(true);
}

fn exercise_file_drag(coalesced: bool) {
    for grid in [false, true] {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("destination");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir(&destination).unwrap();
        for name in ["a.txt", "b.txt", ".hidden"] {
            std::fs::write(source.join(name), name).unwrap();
        }
        let mut tab = Tab::new(source.into(), &ctx);
        tab.loading = None;
        tab.entries
            .replace(fs_ops::read_directory(&tab.path, &|| false).unwrap());
        *tab.selected = tab.entries.iter().map(|e| e.path.clone()).collect();
        let mut source_pos = egui::Pos2::ZERO;
        let mut target_pos = egui::Pos2::ZERO;
        #[cfg(target_os = "macos")]
        let mut native = crate::native_drag::NativeDrag::default();
        let mut run = |events| {
            let mut drop = None;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(800.0, 500.0),
                )),
                events,
                ..Default::default()
            };
            #[cfg(target_os = "macos")]
            let input = {
                let mut input = input;
                native.prepare_input(&ctx, &mut input);
                input
            };
            let _ = ctx.run_test_ui(input, |ui| {
                let ctx = &ui.ctx().clone();
                let mut targets = DropTargets::default();
                let mut actions = vec![];
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.columns(2, |cols| {
                        let target_rect = cols[0].available_rect_before_wrap();
                        target_pos = target_rect.center();
                        targets.add(&cols[0], target_rect, 0, &destination.clone().into(), true);
                        source_pos = cols[1].available_rect_before_wrap().min + Vec2::splat(10.0);
                        let visible = visible_rows(&tab, false);
                        entry_widget(
                            &mut cols[1],
                            &mut tab,
                            0,
                            &visible,
                            EntryOptions {
                                columns: None,
                                thumbnails: None,
                                pane: 1,
                                split: true,
                                grid,
                                folder_columns: false,
                                compact: false,
                                idle: true,
                                zed_available: true,
                            },
                            &mut actions,
                            &mut targets,
                        );
                    });
                });
                drop = targets.finish(ctx, true);
            });
            (source_pos, target_pos, drop)
        };
        let (start, end, _) = run(vec![]);
        run(vec![egui::Event::PointerMoved(start)]);
        let press = egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        if coalesced {
            run(vec![press, egui::Event::PointerMoved(end)]);
            run(vec![]);
        } else {
            run(vec![press]);
            run(vec![egui::Event::PointerMoved(end)]);
        }
        let (_, _, result) = run(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let request = result.expect("actual entry widget starts a drag").unwrap();
        assert_eq!(
            request.sources.len(),
            2,
            "hidden selection must not be dragged"
        );
        assert_eq!(request.destination, Location::Local(destination.clone()));
        assert_eq!(request.kind, TransferKind::Copy);
        fs_ops::transfer(&request.sources, &request.destination, request.kind).unwrap();
        for name in ["a.txt", "b.txt"] {
            assert_eq!(
                std::fs::read_to_string(destination.join(name)).unwrap(),
                name
            );
            assert!(tab.path.join(name).path().exists());
        }
        assert!(!destination.join(".hidden").exists());
        // Dragging an unselected item replaces the group without interpreting
        // Shift (which controls the drop operation) as range selection.
        tab.selected.clear();
        let visible = visible_rows(&tab, false);
        let paths = tab.drag_paths(visible[0], &visible);
        assert_eq!(paths.len(), 1);
        assert_eq!(tab.selected.len(), 1);
    }
}
