use super::*;
use crate::app::{find_saved_workspace, WorkspaceError};

fn layout(app: &mut PawCommander, root: &Path, ctx: &egui::Context) {
    for name in ["first", "second", "other"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let mut left = Pane::new(
        ["first", "second", "first"]
            .map(|name| Tab::new(root.join(name).into(), ctx))
            .into(),
    );
    left.tabs[0].pinned = true;
    left.tabs[0].group = Some(7);
    left.tabs[1].group = Some(7);
    left.tabs[0].filter = "α".into();
    left.tabs[1].filter = "*.txt".into();
    left.tabs[1].scroll_restore = Some(31.5);
    left.tabs[2].filter = "other".into();
    left.tabs[2].workspace_view = Some(FolderView {
        mode: FolderMode::Grid,
        ..Default::default()
    });
    left.restore_groups(vec![ron::from_str(
        r#"(id:7,name:"Docs",color:Purple,collapsed:true)"#,
    )
    .unwrap()]);
    left.select_tab(1);
    app.panes[0] = left;
    app.panes[1] = Pane::new(vec![Tab::new(root.join("other").into(), ctx)]);
    app.active = 1;
    app.settings.preview = false;
    app.settings.pane_layout = PaneLayout {
        orientation: PaneOrientation::Stacked,
        fractions: [0.35, 0.6],
        sidebar_visible: false,
    };
    app.last_linked_folder = Some(root.join("terminal folder"));
    app.change_folder_view(0, FolderViewChange::Mode(FolderMode::Columns));
    app.change_folder_view(0, FolderViewChange::Hidden(true));
    app.change_folder_view(0, FolderViewChange::Density(Density::Compact));
    app.change_folder_view(0, FolderViewChange::Sort(Sort::Modified));
}

#[test]
fn sidebar_cli_and_next_session_restore_the_same_tabs_and_load_visible_folders_only() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
    layout(&mut app, root.path(), &ctx);
    let groups = app.panes[0].groups.clone();
    let saved_layout = app.settings.pane_layout.clone();
    let saved_view = app.folder_view(0);
    app.save_layout("  Desktop  ".into(), true);
    app.save_layout("Desktop".into(), false);
    assert_eq!(app.workspaces.len(), 1);
    app.settings.split = false;
    app.settings.preview = true;
    app.settings.pane_layout = Default::default();
    app.last_linked_folder = None;
    app.active = 0;
    app.folder_views.clear();
    app.panes[0] = Pane::new(vec![Tab::new(root.path().to_owned().into(), &ctx)]);
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let profile = ron::to_string(&storage.0).unwrap();
    cc.storage = Some(&storage);
    let mut opened = PawCommander::new(&cc, None);
    opened.action(Action::OpenWorkspace(0), &ctx);
    assert!(matches!(opened.dialog, Some(Dialog::RestoreWorkspace(0))));
    assert_eq!(opened.panes[0].tabs.len(), 1);
    opened.dialog = None;
    opened.open_workspace(0, &ctx);
    let startup = find_saved_workspace(Some(profile.as_bytes()), "Desktop").unwrap();
    let cli = PawCommander::start(&cc, startup);
    let mut saved_again = MemoryStorage::default();
    eframe::App::save(&mut opened, &mut saved_again);
    let mut reopened_cc = eframe::CreationContext::_new_kittest(ctx.clone());
    reopened_cc.storage = Some(&saved_again);
    let restored = PawCommander::new(&reopened_cc, None);
    for mut app in [opened, cli, restored] {
        assert_eq!(app.active, 1);
        assert!(app.settings.split);
        assert!(!app.settings.preview);
        assert_eq!(app.settings.pane_layout, saved_layout);
        assert_eq!(
            app.last_linked_folder,
            Some(root.path().join("terminal folder"))
        );
        assert!(app.embedded_terminal.is_none());
        let left = &app.panes[0];
        assert_eq!(left.groups, groups);
        assert_eq!(left.current, 1);
        assert_eq!(left.pinned_count(), 1);
        assert_eq!(left.tabs.len(), 3);
        assert_eq!(left.tabs[0].filter, "α");
        assert_eq!(left.tabs[1].filter, "*.txt");
        assert_eq!(left.tabs[2].filter, "other");
        assert_eq!(left.tabs[1].scroll_restore, Some(31.5));
        assert_eq!(app.folder_view(0), saved_view);
        assert!(left
            .tabs
            .iter()
            .all(|t| t.workspace_pending && t.loading.is_none()));
        app.poll(&ctx);
        assert!(!app.panes[0].tabs[1].workspace_pending);
        assert!(!app.panes[1].tabs[0].workspace_pending);
        assert!(app.panes[0].tabs[2].workspace_pending);
        app.panes[0].select_tab(2);
        app.poll(&ctx);
        assert_eq!(app.folder_view(0).mode, FolderMode::Grid);
        assert!(!app.panes[0].tabs[2].workspace_pending);
        app.change_folder_view(0, FolderViewChange::Mode(FolderMode::Columns));
        assert_eq!(app.folder_view(0).mode, FolderMode::Columns);
        app.panes[0].select_tab(0);
        assert_eq!(app.folder_view(0).mode, FolderMode::List);
        app.action(Action::Navigate(0, root.path().to_owned().into()), &ctx);
        assert!(app.panes[0].tab().workspace_view.is_none());
        assert!(app.panes[0].tab().filter.is_empty());
    }
}

#[test]
fn snapshot_omits_pending_input_credentials_history_and_optional_terminal_path() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
    let mut hidden = Tab::new(root.path().to_owned().into(), &ctx);
    let key = root.path().join("test-key");
    std::fs::write(&key, "SYNTHETIC_KEY_BYTES").unwrap();
    hidden.path = Location::Sftp {
        endpoint: Endpoint {
            user: "test".into(),
            host: "invalid.test".into(),
            port: 2222,
            key: Some(key),
            jump: Some(Box::new(crate::vfs::JumpHost {
                user: "hop".into(),
                host: "hop.invalid".into(),
                port: 22,
                key: None,
            })),
        },
        path: "/remote".into(),
    };
    hidden.history.push(root.path().join("OLD_PROJECT").into());
    hidden.address = "SECRET_ADDRESS_DRAFT".into();
    app.panes[0].tabs.push(hidden);
    app.settings.diff_tool = "SECRET_COMMAND".into();
    app.sftp_form = Some(SftpForm {
        password: "SECRET_PASSWORD".into(),
        passphrase: "SECRET_KEY_PASSWORD".into(),
        jump_passphrase: "SECRET_RELAY_PASSWORD".into(),
        ..Default::default()
    });
    app.last_linked_folder = Some(root.path().join("EXCLUDED_TERMINAL"));
    app.save_layout("Remote".into(), false);
    let data = ron::to_string(&app.workspaces).unwrap();
    for omitted in [
        "SYNTHETIC_KEY_BYTES",
        "OLD_PROJECT",
        "SECRET_",
        "EXCLUDED_TERMINAL",
    ] {
        assert!(!data.contains(omitted));
    }
    assert!(data.contains("hop.invalid"));
    app.open_workspace(0, &ctx);
    assert!(app.last_linked_folder.is_none());
    assert!(app.panes[0].tabs[1].path.remote());
    assert!(app.panes[0].tabs[1].workspace_pending);
    assert!(app.panes[0].tabs[1].loading.is_none());
}

#[test]
fn incompatible_snapshot_never_partially_replaces_tabs_or_falls_back_to_the_pair() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
    app.save_layout("Broken".into(), false);
    let tabs = [app.panes[0].tab().id, app.panes[1].tab().id];
    let mut serialized = serde_json::to_value(&app.workspaces).unwrap();
    serialized[0]["layout"]["panes"]["panes"][1]["tabs"] = serde_json::json!([]);
    app.workspaces = serde_json::from_value(serialized).unwrap();
    app.open_workspace(0, &ctx);
    assert!(matches!(app.notice, Some((_, true))));
    assert_eq!([app.panes[0].tab().id, app.panes[1].tab().id], tabs);
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let profile = ron::to_string(&storage.0).unwrap();
    assert!(matches!(
        find_saved_workspace(Some(profile.as_bytes()), "Broken"),
        Err(WorkspaceError::Incompatible)
    ));
}

#[test]
fn live_shell_cannot_overwrite_a_restored_folder_and_none_clears_the_old_profile_key() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let running = base.join("shell-before-restore");
    let recorded = base.join("saved-terminal-folder");
    let hidden = base.join("hidden-pane");
    for folder in [&running, &recorded, &hidden] {
        std::fs::create_dir(folder).unwrap();
    }
    let ctx = egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(base.clone()));
    app.settings.split = false;
    app.panes[1] = Pane::new(vec![Tab::new(hidden.into(), &ctx)]);
    app.last_linked_folder = Some(recorded.clone());
    app.save_layout("With folder".into(), true);
    app.save_layout("Without folder".into(), false);

    // Keep an actual zsh running in a third folder throughout both switches.
    let mut terminal = crate::terminal::embedded::Panel::linked(&running, &ctx).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while terminal.current_folder() != Some(running.as_path()) {
        assert!(!terminal.poll() && !terminal.finished() && Instant::now() < deadline);
        terminal.sync_folder(&ctx, app.tab().id, Some(&running), true);
        std::thread::sleep(Duration::from_millis(15));
    }
    app.embedded_terminal = Some(terminal);
    app.last_linked_folder = Some(running.clone());
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    let read = |storage: &MemoryStorage| {
        eframe::get_value::<crate::app::SavedPath>(storage, PawCommander::LINKED_FOLDER_KEY)
            .and_then(crate::app::SavedPath::into_path)
    };
    assert_eq!(read(&storage), Some(running));
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |app: &mut PawCommander| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1440.0, 860.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_test_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        });
    };
    app.open_workspace(0, &ctx);
    assert!(app.panes.iter().all(|pane| pane.tab().workspace_pending));
    draw(&mut app);
    assert_eq!(app.last_linked_folder.as_ref(), Some(&recorded));
    assert!(!app.panes[0].tab().workspace_pending);
    assert!(app.panes[1].tab().workspace_pending);
    app.refresh(&ctx);
    assert!(app.panes[1].tab().loading.is_none());
    assert!(app
        .embedded_terminal
        .as_ref()
        .unwrap()
        .current_folder()
        .is_none());
    eframe::App::save(&mut app, &mut storage);
    let file = base.join("app.ron");
    let persist = |storage: &MemoryStorage| {
        std::fs::write(&file, ron::to_string(&storage.0).unwrap()).unwrap();
        MemoryStorage(ron::de::from_bytes(&std::fs::read(&file).unwrap()).unwrap())
    };
    assert_eq!(read(&persist(&storage)), Some(recorded));

    app.open_workspace(1, &ctx);
    draw(&mut app);
    assert!(app.last_linked_folder.is_none());
    assert!(!app.embedded_terminal.as_ref().unwrap().finished());
    // Reuse storage containing the previous path. Merely skipping set_value
    // would silently restore the stale directory on the next launch.
    eframe::App::save(&mut app, &mut storage);
    let on_disk = persist(&storage);
    assert!(!on_disk.0.contains_key(PawCommander::LINKED_FOLDER_KEY));
    cc.storage = Some(&on_disk);
    let mut restarted = PawCommander::new(&cc, None);
    assert!(restarted.last_linked_folder.is_none());
    assert!(restarted.embedded_terminal.is_none());
    restarted.poll(&ctx);
    assert!(restarted.panes[1].tab().workspace_pending);
    restarted.toggle_split();
    restarted.poll(&ctx);
    assert!(!restarted.panes[1].tab().workspace_pending);
    app.embedded_terminal.as_mut().unwrap().shutdown();
}
