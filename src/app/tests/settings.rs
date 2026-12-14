use super::*;
use crate::i18n::text;
use egui::{Event, Key, Modifiers};

struct Window {
    ctx: egui::Context,
    size: Vec2,
}

impl Window {
    fn draw(&self, app: &mut PawCommander, events: Vec<Event>) -> egui::FullOutput {
        let mut frame = eframe::Frame::_new_kittest();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(app, &self.ctx, &mut input);
        self.ctx.run_test_ui(input, |ui| {
            eframe::App::logic(app, &self.ctx, &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        })
    }

    fn key(&self, app: &mut PawCommander, key: Key, modifiers: Modifiers) {
        let events = [true, false].map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
        self.draw(app, events.into());
    }

    fn position(&self, app: &mut PawCommander, label: &str) -> Option<egui::Pos2> {
        self.draw(app, vec![])
            .shapes
            .into_iter()
            .rev()
            .find_map(|clipped| match clipped.shape {
                egui::Shape::Text(shape) if shape.galley.job.text == label => {
                    let center = shape.pos + shape.galley.size() * 0.5;
                    clipped.clip_rect.contains(center).then_some(center)
                }
                _ => None,
            })
    }

    fn click(&self, app: &mut PawCommander, label: &str) {
        self.draw(app, vec![]);
        let pos = self
            .position(app, label)
            .unwrap_or_else(|| panic!("Missing control {label}"));
        self.draw(app, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.draw(
                app,
                vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    }
}

fn setup(dir: &Path) -> (Window, PawCommander) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(dir.to_owned()));
    app.panes[1].tab_mut().navigate(dir.to_owned().into(), &ctx);
    app.settings.split = true;
    for pane in &mut app.panes {
        wait_for_directory(pane.tab_mut());
    }
    let window = Window {
        ctx,
        size: Vec2::new(1200.0, 780.0),
    };
    app.focus_toolbar = true;
    window.draw(&mut app, vec![]);
    (window, app)
}

#[test]
fn settings_menu_and_shortcut_keep_pane_commands_out_of_the_modal() {
    let folder = tempfile::tempdir().unwrap();
    let (window, mut app) = setup(folder.path());
    let gear = window.ctx.memory(|m| m.focused()).unwrap();
    window.key(&mut app, Key::Enter, Modifiers::NONE);
    window.draw(&mut app, vec![]);
    for command in [Command::Settings, Command::Palette] {
        assert!(window.position(&mut app, command.label()).is_some());
    }
    for label in [
        Command::CompareFolders.label(),
        text!("Язык"),
        text!("Столбцы списка"),
    ] {
        assert!(window.position(&mut app, label).is_none());
    }
    window.key(&mut app, Key::Enter, Modifiers::NONE);
    assert!(app.settings_window.open);
    assert!(!app.drop_enabled());
    window.key(&mut app, Key::F3, Modifiers::NONE);
    assert!(app.settings.split);
    window.click(&mut app, text!("Оформление"));
    window.click(&mut app, "Mocha");
    assert_eq!(app.settings.theme, Theme::Mocha);
    window.click(&mut app, text!("Панели"));
    window.click(&mut app, Density::Compact.label());
    assert_eq!(app.folder_view(0).density, Density::Compact);
    window.click(&mut app, crate::list_columns::Column::Size.label());
    assert_eq!(app.folder_view(0).order.key, Sort::Size);
    window.click(&mut app, crate::list_columns::Column::Size.label());
    assert!(app.folder_view(0).order.descending);
    assert!(app.settings_window.open);
    window.click(&mut app, text!("Столбцы списка"));
    assert!(app.show_list_columns);
    window.draw(&mut app, vec![]);
    window.key(&mut app, Key::Escape, Modifiers::NONE);
    assert!(!app.show_list_columns);
    assert!(app.settings_window.open);
    window.click(&mut app, text!("Передачи"));
    window.click(&mut app, text!("Проверять копии (SHA-256)"));
    assert!(app.settings.verify_copies);
    window.key(&mut app, Key::Escape, Modifiers::NONE);
    window.draw(&mut app, vec![]);
    assert!(!app.settings_window.open);
    assert!(app.drop_enabled());
    assert_eq!(window.ctx.memory(|m| m.focused()), Some(gear));
    window.key(&mut app, Key::Comma, Modifiers::COMMAND);
    assert!(app.settings_window.open);
    window.draw(&mut app, vec![]);
    assert!(window
        .position(&mut app, text!("Проверять копии (SHA-256)"))
        .is_some());
}

#[test]
fn settings_compact_navigation_and_quick_toggle_work_at_small_sizes() {
    let folder = tempfile::tempdir().unwrap();
    let (mut window, mut app) = setup(folder.path());
    let hidden = app.folder_view(0).hidden;
    window.click(&mut app, text!("Настройки"));
    window.click(&mut app, text!("Скрытые файлы"));
    assert_eq!(app.folder_view(0).hidden, !hidden);
    assert!(!app.settings_window.open);
    window.size = Vec2::new(500.0, 340.0);
    window.key(&mut app, Key::Comma, Modifiers::COMMAND);
    window.click(&mut app, text!("Основные"));
    window.click(&mut app, text!("Оформление"));
    assert!(window
        .position(&mut app, text!("Тема оформления"))
        .is_some());
    window.key(&mut app, Key::Escape, Modifiers::NONE);
    assert!(!app.settings_window.open);
}

#[cfg(target_os = "macos")]
#[test]
fn comparison_via_command_palette_returns_focus_to_the_settings_button() {
    use super::super::comparison::ComparisonBody;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("selection.txt");
    std::fs::write(&file, b"selection").unwrap();
    let (window, mut app) = setup(folder.path());
    for pane in &mut app.panes {
        pane.tab_mut().select_revealed(file.clone().into());
    }
    let gear = window.ctx.memory(|m| m.focused()).unwrap();
    for command in [Command::CompareFolders, Command::CompareFiles] {
        window.click(&mut app, text!("Настройки"));
        window.click(&mut app, Command::Palette.label());
        assert_eq!(
            app.command_palette.as_ref().unwrap().previous_focus,
            Some(gear)
        );
        window.draw(&mut app, vec![]);
        window.draw(&mut app, vec![Event::Text(command.label().into())]);
        assert!(
            window.position(&mut app, command.label()).is_some(),
            "{command:?} missing in palette"
        );
        assert!(
            window
                .position(&mut app, Command::EditPath.label())
                .is_none(),
            "{command:?} query did not filter"
        );
        window.key(&mut app, Key::Enter, Modifiers::NONE);
        assert!(app.command_palette.is_none());
        assert!(
            matches!(
                (command, app.comparison.as_ref().map(|view| &view.body)),
                (Command::CompareFolders, Some(ComparisonBody::Folders(_)))
                    | (Command::CompareFiles, Some(ComparisonBody::Files(_)))
            ),
            "expected {command:?}"
        );
        let deadline = Instant::now() + Duration::from_secs(4);
        while window.position(&mut app, text!("Закрыть")).is_none() {
            assert!(Instant::now() < deadline, "{command:?} did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        window.click(&mut app, text!("Закрыть"));
        assert!(app.comparison.is_none());
        window.draw(&mut app, vec![]);
        assert_eq!(
            window.ctx.memory(|m| m.focused()),
            Some(gear),
            "{command:?}"
        );
    }
}
