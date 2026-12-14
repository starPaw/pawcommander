use super::*;

#[test]
fn search_result_is_selected_after_loading_and_stale_result_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(".hidden файл");
    std::fs::write(&path, "test").unwrap();
    let location: Location = path.clone().into();
    let ctx = egui::Context::default();
    let mut tab = Tab::new(root.path().to_path_buf().into(), &ctx);
    let (tx, load) = DirectoryLoad::channel(DirectoryLoadMode::Reload);
    tab.loading = Some(load);
    tab.reveal_after_load = Some(location.clone());
    tx.send(DirectoryRead::Finished(
        fs_ops::read_directory(&tab.path, &|| false).map(Some),
    ))
    .unwrap();
    tab.poll();
    assert_eq!(*tab.selected, BTreeSet::from([location.clone()]));
    assert_eq!(tab.cursor, Some(location.clone()));
    assert_eq!(tab.scroll_to, Some(location.clone()));
    assert!(tab.reveal_after_load.is_none());
    assert!(visible_rows(&tab, true)
        .iter()
        .any(|i| tab.entries[*i].path == location));

    std::fs::remove_file(path).unwrap();
    let (tx, load) = DirectoryLoad::channel(DirectoryLoadMode::Reload);
    tab.loading = Some(load);
    tab.reveal_after_load = Some(location);
    tx.send(DirectoryRead::Finished(
        fs_ops::read_directory(&tab.path, &|| false).map(Some),
    ))
    .unwrap();
    tab.poll();
    assert!(tab.selected.is_empty());
    assert!(tab
        .error
        .unwrap()
        .contains("search result no longer exists"));
}

#[test]
fn search_results_copy_to_captured_location_and_do_not_reveal_in_a_changed_tab() {
    let root = tempfile::tempdir().unwrap();
    let source_dir = root.path().join("source");
    let destination = root.path().join("destination");
    let other = root.path().join("other");
    for folder in [&source_dir, &destination, &other] {
        std::fs::create_dir(folder).unwrap();
    }
    let path = source_dir.join("found.txt");
    std::fs::write(&path, "search hit").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(source_dir.clone()));
    app.settings.split = true;
    let target = TabTarget {
        pane: app.active,
        tab: app.tab().id,
        location: app.tab().path.clone(),
    };
    app.tab_mut().navigate(other.clone().into(), &ctx);
    app.panes[1 - app.active]
        .tab_mut()
        .navigate(other.clone().into(), &ctx);
    app.dispatch_search_result(
        ReadyAction::Reveal {
            path: path.clone().into(),
            target,
        },
        &ctx,
    );
    assert_eq!(app.tab().path.local(), Some(other.as_path()));
    assert!(app.tab().reveal_after_load.is_none());

    app.dispatch_search_result(
        ReadyAction::Copy {
            paths: vec![path.clone().into()],
            destination: destination.clone().into(),
        },
        &ctx,
    );
    assert!(app.jobs.current.is_some());
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.jobs.current.is_some() && Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.jobs.current.is_none());
    assert_eq!(
        std::fs::read(destination.join("found.txt")).unwrap(),
        b"search hit"
    );
    assert_eq!(std::fs::read(path).unwrap(), b"search hit");
    assert!(!other.join("found.txt").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn flat_files_select_in_the_pane_copy_to_the_peer_and_reveal_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let source = base.join("source");
    let nested = source.join("branch");
    let file = nested.join("report.txt");
    let dest = base.join("destination");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(&dest).unwrap();
    std::fs::write(&file, "fixture").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(source.clone()));
    app.settings.split = true;
    app.panes[1].tab_mut().navigate(dest.clone().into(), &ctx);
    wait_for_directory(app.panes[1].tab_mut());
    wait_for_directory(app.tab_mut());
    app.toggle_link_navigation();
    assert!(app.linked_navigation.is_some());
    app.run_shortcut(Command::FlatFiles, &ctx);
    assert!(app.flat_active());
    assert!(app.linked_navigation.is_none());
    assert!(!app.can_link_navigation());
    // Simulate a hidden row selected by a completed job.
    let hidden = Location::Local(nested.clone());
    app.tab_mut().selected.insert(hidden.clone());
    assert!(app.selected().is_empty());
    app.action(crate::app::actions::Action::Trash, &ctx);
    app.run_shortcut(Command::Rename, &ctx);
    assert!(app.dialog.is_none());
    app.tab_mut().selected.clear();
    let draw = |app: &mut PawCommander, events| {
        app.poll_flat_files(&ctx);
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(860.0, 520.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    assert!(app.show_flat_files(0, ui));
                });
            },
        )
    };
    let click = |app: &mut PawCommander, label: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        let pos = loop {
            let frame = draw(app, vec![]);
            if let Some(pos) = frame.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            }) {
                break pos;
            }
            assert!(
                Instant::now() < deadline,
                "missing {label} in {}",
                operation_footer_text(&frame)
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        for pressed in [true, false] {
            draw(
                app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    click(&mut app, "report.txt");
    click(&mut app, crate::i18n::text!("Папка"));
    let frame = draw(&mut app, vec![]);
    let rendered = operation_footer_text(&frame);
    assert!(rendered.contains(file.to_str().unwrap()), "{rendered}");
    click(&mut app, crate::i18n::text!("Копировать в соседнюю панель"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !dest.join("report.txt").exists() || app.jobs.current.is_some() {
        app.poll_flat_files(&ctx);
        app.poll(&ctx);
        assert!(Instant::now() < deadline, "flat file copy timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(dest.join("report.txt")).unwrap(), b"fixture");
    assert_eq!(std::fs::read(&file).unwrap(), b"fixture");
    click(&mut app, crate::i18n::text!("Показать в папке"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.flat_active() {
        app.poll_flat_files(&ctx);
        assert!(Instant::now() < deadline, "flat file reveal timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_for_directory(app.tab_mut());
    assert_eq!(app.tab().path.local(), Some(nested.as_path()));
    assert!(app.tab().selected.contains(&Location::Local(file)));
    app.run_shortcut(Command::FlatFiles, &ctx);
    app.tab_mut().navigate(source.into(), &ctx);
    app.poll_flat_files(&ctx);
    assert!(!app.flat_active());
}

#[test]
fn search_shortcut_carries_the_active_filter_and_reveals_nested_hit() {
    use egui::{Event, Key, Modifiers};
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("nested");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("report.txt");
    std::fs::write(&file, "fixture").unwrap();
    std::fs::write(root.path().join("other.txt"), "not a match").unwrap();

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut frame = eframe::Frame::_new_kittest();
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    let mut draw = |app: &mut PawCommander, events| {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(960., 600.),
            )),
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, &ctx, &mut input);
        ctx.run_test_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        })
    };
    let keys = |key, modifiers| {
        [true, false]
            .map(|pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            })
            .to_vec()
    };
    draw(&mut app, keys(Key::F, Modifiers::COMMAND));
    draw(&mut app, vec![Event::Text("repor".into())]);
    let mut batch = vec![Event::Text("t".into())];
    batch.extend(keys(Key::F, Modifiers::COMMAND | Modifiers::SHIFT));
    draw(&mut app, batch);
    assert_eq!(app.tab().filter, "report");
    assert!(app.search.visible);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let output = draw(&mut app, vec![]);
        if output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .any(|(_, node)| {
                node.label()
                    .is_some_and(|label| label.ends_with("report.txt"))
            })
        {
            break;
        }
        assert!(Instant::now() < deadline, "missing nested search result");
        std::thread::sleep(Duration::from_millis(5));
    }
    draw(&mut app, keys(Key::ArrowDown, Modifiers::NONE));
    draw(&mut app, keys(Key::Y, Modifiers::COMMAND));
    assert!(app.quick_look.is_some());
    draw(&mut app, vec![]);
    draw(&mut app, keys(Key::Escape, Modifiers::NONE));
    assert!(app.quick_look.is_none());
    assert!(app.search.visible);
    assert_eq!(app.tab().filter, "report");
    draw(&mut app, vec![]);
    draw(&mut app, keys(Key::Enter, Modifiers::NONE));
    assert!(!app.search.visible);
    assert_eq!(app.tab().path.local(), Some(folder.as_path()));
    assert!(app.tab().filter.is_empty());
    wait_for_directory(app.tab_mut());
    assert_eq!(app.selected(), vec![Location::Local(file)]);
}
