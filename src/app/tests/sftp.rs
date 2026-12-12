use super::*;
use std::fs;

#[test]
fn permissions_command_requires_an_sftp_selection_and_preview() {
    let fixture = tempfile::tempdir().unwrap();
    let local = Location::Local(fixture.path().join("local.txt"));
    fs::write(local.path(), b"local fixture").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(fixture.path().into()));
    wait_for_directory(app.tab_mut());
    app.tab_mut().selected.insert(local);
    app.run_shortcut(Command::ChangePermissions, &ctx);
    assert!(app.dialog.is_none());

    let tab = app.tab_mut();
    tab.path = Location::Sftp {
        endpoint: Endpoint {
            host: "127.0.0.1".into(),
            port: 0,
            user: "fixture".into(),
            key: None,
            jump: None,
        },
        path: "/data".into(),
    };
    let selected = tab.path.join("sample.txt");
    tab.entries.replace(vec![FileEntry {
        name: selected.name(),
        path: selected.clone(),
        is_dir: false,
        is_symlink: false,
        size: 1,
        modified: None,
        metadata: Default::default(),
    }]);
    *tab.selected = BTreeSet::from([selected]);
    app.run_shortcut(Command::ChangePermissions, &ctx);
    assert!(matches!(&app.dialog, Some(Dialog::ChangePermissions(editor)) if !editor.can_apply()));

    let mut draw = || {
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(960.0, 680.0),
                )),
                ..Default::default()
            },
            |ui| app.dialogs(ui.ctx()),
        )
    };
    draw();
    let rendered = operation_footer_text(&draw());
    assert!(
        rendered.contains(Command::ChangePermissions.label()),
        "{rendered}"
    );
    assert!(
        rendered.contains(crate::i18n::text!("Предпросмотр")),
        "{rendered}"
    );
    assert!(app.jobs.current.is_none());
}

#[test]
fn ssh_config_form_reviews_the_effective_endpoint_and_selects_an_identity() {
    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().to_owned();
    let ssh = home.join(".ssh");
    fs::create_dir(&ssh).unwrap();
    fs::write(
        ssh.join("config"),
        "Host project\nHostName build.example\nUser deploy\nPort 2202\nIdentityFile \"~/.ssh/default key\"\nIdentityFile ~/.ssh/second\nProxyJump bastion\n",
    )
    .unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(fixture.path().into()));
    let mut form = SftpForm {
        host: "project".into(),
        path: "/work".into(),
        password: "previous password".into(),
        passphrase: "previous passphrase".into(),
        save_key: true,
        ..SftpForm::default()
    };
    form.start_ssh_config(&ctx, move |alias| {
        crate::ssh_config::load_config(&home, alias, "fixture-user")
    });
    app.sftp_form = Some(form);

    let draw = |app: &mut PawCommander, events| {
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(960.0, 680.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.sftp_dialog(ui.ctx()),
        )
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.sftp_form.as_ref().unwrap().ssh_config_job.is_some() && Instant::now() < deadline {
        draw(&mut app, vec![]);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.sftp_form.as_ref().unwrap().error.is_none());
    let form = app.sftp_form.as_ref().unwrap();
    assert_eq!(
        form.endpoint(),
        Endpoint {
            host: "build.example".into(),
            user: "deploy".into(),
            port: 2202,
            key: Some(ssh.join("default key")),
            #[cfg(target_os = "macos")]
            jump: Some(Box::new(crate::vfs::JumpHost {
                host: "bastion".into(),
                port: 22,
                user: "fixture-user".into(),
                key: None,
            })),
            #[cfg(not(target_os = "macos"))]
            jump: None,
        }
    );
    assert_eq!(form.path, "/work");
    assert!(form.password.is_empty() && form.passphrase.is_empty() && !form.save_key);
    assert!(app.connection.is_none());

    draw(&mut app, vec![]);
    let rendered = operation_footer_text(&draw(&mut app, vec![]));
    for label in [
        "Load SSH alias",
        "Loaded SSH alias project",
        #[cfg(target_os = "macos")]
        "ProxyJump · fixture-user@bastion · 22",
        #[cfg(target_os = "macos")]
        "Connect via ProxyJump",
        #[cfg(not(target_os = "macos"))]
        "ProxyJump · line 7",
        #[cfg(not(target_os = "macos"))]
        "Connect directly",
    ] {
        assert!(rendered.contains(label), "missing {label} in {rendered}");
    }

    let click_text = |app: &mut PawCommander, label: &str| {
        draw(app, vec![]);
        let output = draw(app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label} in {}", operation_footer_text(&output)));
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
    click_text(&mut app, "Key files from SSH config");
    let second = ssh.join("second");
    app.sftp_form.as_mut().unwrap().passphrase = "first key only".into();
    click_text(&mut app, second.to_str().unwrap());
    assert_eq!(app.sftp_form.as_ref().unwrap().endpoint().key, Some(second));
    assert!(app.sftp_form.as_ref().unwrap().passphrase.is_empty());
    assert!(app.connection.is_none());

    #[cfg(target_os = "macos")]
    {
        let message = "The SSH host key changed. Saved fingerprint SHA256:previous. Received SHA256:rotated. Verify the fingerprint with the administrator and review the saved key.";
        app.sftp_form.as_mut().unwrap().error = Some(message.repeat(3));
        draw(&mut app, vec![]);
        let rendered = operation_footer_text(&draw(&mut app, vec![]));
        assert!(rendered.contains("SHA256:previous") && rendered.contains("SHA256:rotated"));
        assert!(rendered.contains("Cancel") && rendered.contains("Connect via ProxyJump"));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sftp_environment_menu_labels_the_displayed_route_and_persists_changes() {
    use crate::app::sftp_environments::Environment;

    let fixture = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(fixture.path().into()));
    let remote = Location::Sftp {
        endpoint: Endpoint {
            host: "server.invalid".into(),
            user: "deploy".into(),
            port: 2222,
            key: Some("/SECRET_KEY".into()),
            jump: None,
        },
        path: "/project".into(),
    };
    let mut tab = Tab::new(fixture.path().to_owned().into(), &ctx);
    wait_for_directory(&mut tab);
    tab.path = remote.clone();
    let mut draw = |app: &mut PawCommander, events| {
        let mut actions = Vec::new();
        let output = ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(560.0, 360.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let environment = app.settings.sftp_environments.get(&tab.path);
                address_bar(
                    ui,
                    &mut tab,
                    1,
                    &mut actions,
                    &mut DropTargets::default(),
                    environment,
                    &app.settings.sftp_access,
                );
            },
        );
        for action in actions {
            app.action(action, &ctx);
        }
        output
    };
    let mut click_text = |app: &mut PawCommander, label: &str| {
        draw(app, vec![]);
        let output = draw(app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label} in {}", operation_footer_text(&output)));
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
    let mut previous = "SFTP";
    for environment in [
        Environment::Production,
        Environment::Staging,
        Environment::Development,
    ] {
        click_text(&mut app, previous);
        click_text(&mut app, environment.label());
        assert_eq!(
            app.settings.sftp_environments.get(&remote.join("nested")),
            Some(environment)
        );
        assert_eq!(app.settings.sftp_environments.get(&app.tab().path), None);
        previous = environment.label();
    }
    click_text(&mut app, previous);
    click_text(&mut app, crate::i18n::text!("Включить только чтение"));
    assert!(app.settings.sftp_access.blocks(&remote));
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    assert!(!storage.0[PawCommander::SETTINGS_KEY].contains("SECRET_KEY"));
    cc.storage = Some(&storage);
    let mut reopened = PawCommander::new(&cc, Some(fixture.path().into()));
    assert_eq!(
        reopened.settings.sftp_environments.get(&remote),
        Some(Environment::Development)
    );
    click_text(&mut reopened, previous);
    click_text(&mut reopened, crate::i18n::text!("Снять метку"));
    assert_eq!(reopened.settings.sftp_environments.get(&remote), None);
    assert!(reopened.settings.sftp_access.blocks(&remote));
    let mut cleared = MemoryStorage::default();
    eframe::App::save(&mut reopened, &mut cleared);
    let restored: Settings = eframe::get_value(&cleared, PawCommander::SETTINGS_KEY).unwrap();
    assert_eq!(restored.sftp_environments.get(&remote), None);
}

#[cfg(target_os = "macos")]
#[test]
fn read_only_policy_is_taken_at_dispatch_and_cannot_be_weakened_while_queued() {
    use crate::vfs::sftp_access::Account;
    let fixture = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(fixture.path().into()));
    let endpoint = Endpoint {
        host: "server.invalid".into(),
        port: 2222,
        user: "user".into(),
        key: Some("/SECRET_KEY".into()),
        jump: None,
    };
    let folder = Location::Sftp {
        endpoint: endpoint.clone(),
        path: "/remote".into(),
    };
    let (send, receive) = std::sync::mpsc::channel();
    app.jobs.start_failed = true;
    let request = folder.clone();
    app.start_progress_job(&ctx, "policy", move |progress| {
        let denied = progress
            .authorize([crate::vfs::protection::Change::Delete(request)])
            .is_err();
        send.send(denied).unwrap();
        Ok(String::new())
    });
    let change = |app: &mut PawCommander, value| {
        app.action(
            Action::SetSftpReadOnly(Account::from(&endpoint), value),
            &ctx,
        )
    };
    change(&mut app, true);
    change(&mut app, false);
    assert!(app.settings.sftp_access.blocks(&folder));
    app.jobs.start_failed = false;
    app.start_next_job(&ctx);
    poll_queue_until(&mut app, &ctx, |app| !app.jobs.is_busy());
    assert!(receive.try_recv().unwrap());
    app.action(Action::SetSftpEnvironment((&endpoint).into(), None), &ctx);
    let mut storage = MemoryStorage::default();
    eframe::App::save(&mut app, &mut storage);
    assert!(!storage.0["pawcommander.sftp_access.v1"].contains("SECRET_KEY"));
    cc.storage = Some(&storage);
    let mut reopened = PawCommander::new(&cc, Some(fixture.path().into()));
    assert!(reopened.settings.sftp_access.blocks(&folder));
    assert!(reopened.block_sftp_launch(&folder));
    assert!(reopened.application_job.is_none());
    assert!(reopened.notice.as_ref().is_some_and(|(_, error)| *error));
    change(&mut reopened, false);
    assert!(!reopened.settings.sftp_access.blocks(&folder));
}
