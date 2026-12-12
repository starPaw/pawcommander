use super::*;

#[test]
fn properties_shortcut_opens_selected_group_without_navigating() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("folder")).unwrap();
    std::fs::write(root.path().join("file"), b"data").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    wait_for_directory(app.tab_mut());
    *app.tab_mut().selected = BTreeSet::from([
        root.path().join("folder").into(),
        root.path().join("file").into(),
    ]);
    let before = app.tab().path.clone();
    let _ = ctx.run_test_ui(
        egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::ALT,
                },
            ],
            ..Default::default()
        },
        |ui| {
            app.keyboard(ui.ctx());
        },
    );
    assert!(app.properties.is_some());
    assert_eq!(app.tab().path, before);
    assert_eq!(app.selected().len(), 2);
}

#[test]
fn pane_shortcuts_leave_text_and_modal_input_alone() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    let focus = egui::Id::unique("test_filter");
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let run = |app: &mut PawCommander, events, focused| {
        let _ = ctx.run_test_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                let ctx = &ui.ctx().clone();
                egui::CentralPanel::default().show(ui, |ui| {
                    let response =
                        ui.add(egui::TextEdit::singleline(&mut app.tab_mut().filter).id(focus));
                    if focused {
                        response.request_focus();
                    } else {
                        response.surrender_focus();
                    }
                });
                app.keyboard(ctx);
            },
        );
    };
    run(
        &mut app,
        vec![key(egui::Key::F3, egui::Modifiers::NONE)],
        true,
    );
    assert!(
        app.settings.split,
        "a focused text field blocks pane commands"
    );
    run(
        &mut app,
        vec![key(egui::Key::L, egui::Modifiers::COMMAND)],
        true,
    );
    assert!(
        app.tab().edit_address,
        "the original text navigation chord still works"
    );

    app.shortcut_editor = Some(ShortcutEditor::new(&app.settings.shortcuts));
    run(
        &mut app,
        vec![key(egui::Key::F3, egui::Modifiers::NONE)],
        false,
    );
    assert!(
        app.settings.split,
        "the shortcut editor blocks pane commands"
    );
    app.shortcut_editor = None;
    run(
        &mut app,
        vec![key(egui::Key::F3, egui::Modifiers::SHIFT)],
        false,
    );
    assert!(app.settings.split, "extra modifiers do not match a binding");
    run(
        &mut app,
        vec![
            egui::Event::Key {
                key: egui::Key::F3,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            key(egui::Key::F3, egui::Modifiers::NONE),
        ],
        false,
    );
    assert!(!app.settings.split);
}

#[test]
fn custom_toolbar_shortcut_does_not_consume_text_editing_keys() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    let enter = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Enter);
    app.settings.shortcuts = serde_json::from_value(serde_json::json!({
        "overrides": {"Open": null, "FocusToolbar": enter}
    }))
    .unwrap();
    let _ = ctx.run_test_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            let ctx = &ui.ctx().clone();
            egui::CentralPanel::default().show(ui, |ui| {
                ui.text_edit_singleline(&mut app.tab_mut().address)
                    .request_focus();
            });
            app.keyboard(ctx);
            assert!(ctx.input(|input| input.key_pressed(egui::Key::Enter)));
        },
    );
    assert!(!app.focus_toolbar);
}

#[test]
fn command_palette_filters_navigates_runs_and_restores_focus() {
    use egui::{Event, Key, Modifiers};

    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut frame = eframe::Frame::_new_kittest();
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.action(Action::NewTab(0), &ctx);
    app.settings.shortcuts = serde_json::from_value(serde_json::json!({
        "overrides": {"NewTab": shortcuts::chord(Key::F9, Modifiers::NONE)}
    }))
    .unwrap();
    app.tab_mut().focus_filter = true;

    let mut run = |app: &mut PawCommander, events| {
        let mut input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1440.0, 860.0),
            )),
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, &ctx, &mut input);
        ctx.run_test_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        })
    };
    let key = |key, pressed, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let open = || {
        let modifiers = Modifiers::COMMAND | Modifiers::SHIFT;
        vec![key(Key::P, true, modifiers), key(Key::P, false, modifiers)]
    };

    run(&mut app, vec![]);
    let previous = ctx.memory(|memory| memory.focused()).unwrap();
    let mut opening = vec![Event::Text("draft-".into())];
    opening.extend(open());
    opening.push(Event::Text("not-a-command".into()));
    run(&mut app, opening);
    assert!(app.command_palette.is_some());
    run(
        &mut app,
        vec![
            key(Key::Enter, true, Modifiers::NONE),
            key(Key::Enter, false, Modifiers::NONE),
        ],
    );
    assert!(
        app.command_palette.is_some(),
        "opening input should leave a query with no matches"
    );
    run(&mut app, vec![key(Key::Escape, true, Modifiers::NONE)]);
    assert!(app.command_palette.is_none());
    assert!(ctx.memory(|memory| memory.has_focus(previous)));
    assert_eq!(app.tab().filter, "draft-");
    run(
        &mut app,
        vec![
            key(Key::Escape, true, Modifiers::NONE),
            key(Key::Escape, false, Modifiers::NONE),
            Event::Text("after-dismissal".into()),
        ],
    );
    assert!(ctx.memory(|memory| memory.has_focus(previous)));
    assert_eq!(app.tab().filter, "draft-after-dismissal");

    run(&mut app, open());
    run(&mut app, vec![]);
    let output = run(
        &mut app,
        vec![Event::Text(Command::CreateArchive.label().into())],
    );
    let tree = output.platform_output.accesskit_update.unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some(Command::CreateArchive.label()) && node.is_disabled()
    }));
    run(&mut app, vec![key(Key::Escape, true, Modifiers::NONE)]);

    run(&mut app, open());
    run(&mut app, vec![]);
    let output = run(&mut app, vec![Event::Text("TAB".into())]);
    let tree = output.platform_output.accesskit_update.unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some(Command::NewTab.label()) && node.keyboard_shortcut() == Some("F9")
    }));
    assert!(!tree.nodes.iter().any(|(_, node)| {
        node.label() == Some(Command::NewFolder.label()) && node.keyboard_shortcut().is_some()
    }));
    run(&mut app, vec![key(Key::ArrowDown, true, Modifiers::NONE)]);
    run(&mut app, vec![key(Key::Enter, true, Modifiers::NONE)]);
    assert!(app.command_palette.is_none());
    assert_eq!(app.panes[0].tabs.len(), 1);

    run(&mut app, vec![key(Key::Enter, false, Modifiers::NONE)]);
    app.action(Action::NewTab(0), &ctx);
    let mut opening = open();
    opening.extend([
        Event::Text("TAB".into()),
        key(Key::Tab, true, Modifiers::NONE),
        key(Key::Tab, false, Modifiers::NONE),
        key(Key::Enter, true, Modifiers::NONE),
        key(Key::Enter, false, Modifiers::NONE),
    ]);
    run(&mut app, opening);
    assert!(app.command_palette.is_none(), "Return should run the match");
    assert_eq!(app.active, 0, "Tab should stay within the palette");
    assert_eq!(app.panes[0].tabs.len(), 1, "Tab should choose Close tab");

    let mut opening = open();
    opening.extend([
        Event::Text(Command::NewFolder.label().into()),
        key(Key::Enter, true, Modifiers::NONE),
        key(Key::Enter, false, Modifiers::NONE),
    ]);
    run(&mut app, opening);
    assert!(matches!(&app.dialog, Some(Dialog::NewFolder { name, .. }) if name.is_empty()));
    assert!(root.path().read_dir().unwrap().next().is_none());
}

#[test]
fn pane_tab_keeps_event_order_without_traversing_widget_focus() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    let key = |key, modifiers, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let tab = |pressed| key(egui::Key::Tab, egui::Modifiers::NONE, pressed);
    let run = |app: &mut PawCommander, events| {
        let mut input = egui::RawInput {
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, &ctx, &mut input);
        let _ = ctx.run_test_ui(input, |ui| {
            let ctx = &ui.ctx().clone();
            app.keyboard(ctx);
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = ui.button("Widget focus target");
            });
        });
    };
    run(
        &mut app,
        vec![tab(true), key(egui::Key::T, egui::Modifiers::COMMAND, true)],
    );
    assert_eq!(app.active, 1);
    assert_eq!(app.panes[1].tabs.len(), 2, "Tab dispatched before New tab");
    assert!(!ctx.egui_wants_keyboard_input());
    run(&mut app, vec![tab(true)]);
    assert_eq!(app.active, 1, "held Tab does not switch panes again");
    run(&mut app, vec![tab(false), tab(true)]);
    assert_eq!(app.active, 0);

    app.settings.shortcuts = serde_json::from_value(serde_json::json!({
        "overrides": { "OtherPane": null }
    }))
    .unwrap();
    run(&mut app, vec![tab(false), tab(true)]);
    assert_eq!(app.active, 0);
    assert!(
        ctx.egui_wants_keyboard_input(),
        "unbound Tab traverses widgets"
    );
}

#[test]
fn starting_filter_input_blocks_a_later_file_shortcut_in_the_same_frame() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("keep.txt");
    std::fs::write(&path, b"data").unwrap();
    std::fs::write(root.path().join("other.txt"), b"data").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    wait_for_directory(app.tab_mut());
    app.tab_mut().selected.insert(path.into());
    assert_eq!(app.selected().len(), 1);

    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let _ = ctx.run_test_ui(
        egui::RawInput {
            events: vec![
                key(egui::Key::F, egui::Modifiers::COMMAND),
                egui::Event::Text("other".into()),
                key(egui::Key::Delete, egui::Modifiers::NONE),
            ],
            ..Default::default()
        },
        |ui| {
            app.keyboard(ui.ctx());
            assert!(ui.input(|input| input.events.contains(&egui::Event::Text("other".into()))));
        },
    );
    assert!(app.tab().focus_filter);
    assert_eq!(
        app.selected(),
        vec![Location::Local(root.path().join("keep.txt"))]
    );
    assert!(app.dialog.is_none());
}

#[cfg(target_os = "macos")]
mod typed_name {
    use super::*;
    use egui::{Event, Key, Modifiers};

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn option_shortcut_and_its_repeat_leave_the_next_unbound_glyph_available() {
        let root = tempfile::tempdir().unwrap();
        for name in ["∫-shortcut", "ß-input"] {
            std::fs::write(root.path().join(name), []).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        app.settings.shortcuts = serde_json::from_value(serde_json::json!({
            "overrides": { "OtherPane": shortcuts::chord(Key::B, Modifiers::ALT) }
        }))
        .unwrap();
        for pane in &mut app.panes {
            wait_for_directory(pane.tab_mut());
        }
        frame(&mut app, &ctx, vec![]);
        // A held key emits another press and Text before key-up; egui sets repeat.
        for _ in 0..2 {
            frame(
                &mut app,
                &ctx,
                vec![key(Key::B, true, Modifiers::ALT), Event::Text("∫".into())],
            );
            assert_eq!(app.active, 1);
            assert!(app.selected().is_empty());
        }
        frame(
            &mut app,
            &ctx,
            vec![
                key(Key::B, false, Modifiers::ALT),
                key(Key::S, true, Modifiers::ALT),
                Event::Text("ß".into()),
                key(Key::S, false, Modifiers::ALT),
            ],
        );
        assert_eq!(app.active, 1);
        assert_eq!(app.selected(), vec![app.tab().path.join("ß-input")]);
        assert!(app.panes[0].tab().selected.is_empty());
    }

    fn frame(app: &mut PawCommander, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(960.0, 440.0),
            )),
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, ctx, &mut input);
        let mut frame = eframe::Frame::_new_kittest();
        ctx.run_test_ui(input, |ui| eframe::App::ui(app, ui, &mut frame))
    }

    #[test]
    fn text_and_tab_target_each_pane_in_order_and_reveal_an_offscreen_unicode_name() {
        let root = tempfile::tempdir().unwrap();
        let left = root.path().join("left");
        let right = root.path().join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        std::fs::write(left.join("left.txt"), []).unwrap();
        for index in 0..80 {
            std::fs::write(right.join(format!("item-{index:02}")), []).unwrap();
        }
        std::fs::write(right.join("Zulu-Café.txt"), []).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(left.clone()));
        app.action(Action::Navigate(1, right.clone().into()), &ctx);
        for pane in &mut app.panes {
            wait_for_directory(pane.tab_mut());
        }
        app.active = 0;
        // Use the spelling returned by the filesystem for the path identity.
        let right_file = app.panes[1]
            .tab()
            .entries
            .iter()
            .find(|entry| entry.name.starts_with("Zulu-"))
            .unwrap()
            .path
            .clone();
        let left_file = Location::Local(left.join("left.txt"));
        frame(&mut app, &ctx, vec![]);
        let row = app.panes[1].tab().entry_id(&right_file);
        assert!(!app.panes[1].tab().rendered_rows.contains_key(&row));
        frame(
            &mut app,
            &ctx,
            vec![
                Event::Text("LEFT".into()),
                key(Key::Tab, true, Modifiers::NONE),
                key(Key::Tab, false, Modifiers::NONE),
                Event::Text("zulu-CAFE\u{301}".into()),
            ],
        );
        assert_eq!(app.active, 1);
        assert_eq!(*app.panes[0].tab().selected, BTreeSet::from([left_file]));
        assert_eq!(app.selected(), vec![right_file.clone()]);
        assert_eq!(app.tab().cursor.as_ref(), Some(&right_file));
        assert!(ctx
            .read_response(row)
            .is_some_and(|row| row.interact_rect.is_positive()));
        frame(&mut app, &ctx, vec![Event::Text("nosuchfile".into())]);
        assert_eq!(app.selected(), vec![right_file]);
        assert_eq!(app.tab().path, Location::Local(right));
    }

    #[test]
    fn focused_filter_and_newly_opened_palette_keep_their_text() {
        let root = tempfile::tempdir().unwrap();
        for name in ["alpha-beta", "beta"] {
            std::fs::write(root.path().join(name), []).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        wait_for_directory(app.tab_mut());
        let selected = app.tab().path.join("alpha-beta");
        app.tab_mut().selected.insert(selected.clone());
        app.tab_mut().focus_filter = true;
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![Event::Text("beta".into())]);
        assert_eq!(app.tab().filter, "beta");
        assert_eq!(app.selected(), vec![selected.clone()]);

        // Release the filter and give the opening batch a file-row context.
        let row = app.tab().entry_id(&selected);
        ctx.memory_mut(|memory| memory.request_focus(row));
        let open = Modifiers::COMMAND | Modifiers::SHIFT;
        frame(
            &mut app,
            &ctx,
            vec![
                key(Key::P, true, open),
                key(Key::P, false, open),
                Event::Text("beta".into()),
            ],
        );
        assert!(app.command_palette.is_some());
        // No command matches "beta"; Return must keep the palette open.
        frame(&mut app, &ctx, vec![key(Key::Enter, true, Modifiers::NONE)]);
        assert!(app.command_palette.is_some());
        assert_eq!(app.selected(), vec![selected]);
        assert_eq!(app.tab().filter, "beta");
    }
}
