use super::*;
use crate::app::tests::wait_for_directory;
use crate::test_ui::ContextExt as _;
use eframe::egui::{accesskit, Event};

#[test]
fn list_disclosure_checkbox_and_filename_have_separate_actions() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("source")).unwrap();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut tab = Tab::new(root.path().to_path_buf().into(), &ctx);
    wait_for_directory(&mut tab);
    let folder = tab.path.join("source");
    let row = tab.entry_id(&folder);
    let disclosure = row.with("disclosure");
    let draw = |tab: &mut Tab, time, events| {
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(500.0, 100.0),
            )),
            events,
            time: Some(time),
            ..Default::default()
        };
        let output = ctx.run_test_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let columns = ColumnLayout::responsive(ui.available_width());
                entry_widget(
                    ui,
                    tab,
                    0,
                    &[0],
                    EntryOptions {
                        columns: Some(&columns),
                        thumbnails: None,
                        pane: 1,
                        split: true,
                        grid: false,
                        folder_columns: false,
                        compact: true,
                        idle: true,
                        zed_available: false,
                    },
                    &mut actions,
                    &mut DropTargets::default(),
                );
            });
        });
        (actions, output)
    };
    let (_, output) = draw(&mut tab, 0.0, vec![]);
    let tree = output.platform_output.accesskit_update.unwrap();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(id, _)| id.0 == disclosure.value())
        .unwrap();
    assert_eq!(node.role(), egui::Role::DisclosureTriangle);
    assert_eq!(node.is_expanded(), Some(false));
    assert!(node.label().unwrap().contains("source"));
    assert!(node.supports_action(accesskit::Action::Expand));
    let triangle = ctx.read_response(disclosure).unwrap().rect.center();
    let left = ctx.read_response(row).unwrap().rect.left_center();
    let click = |tab: &mut Tab, time, pos| {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(tab, time, vec![Event::PointerMoved(pos), button(true)]);
        draw(tab, time + 0.025, vec![button(false)]).0
    };
    for (time, expanded) in [(1.0, true), (1.1, false)] {
        let actions = click(&mut tab, time, triangle);
        assert!(
            matches!(actions.as_slice(), [Action::ToggleFolder(1, id, path)] if *id == tab.id && path == &folder)
        );
        tab.toggle_inline(&folder, Default::default(), &ctx);
        let (_, output) = draw(&mut tab, time + 0.05, vec![]);
        let tree = output.platform_output.accesskit_update.unwrap();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(id, _)| id.0 == disclosure.value())
            .unwrap();
        assert_eq!(node.is_expanded(), Some(expanded));
        assert!(tab.selected.is_empty());
    }
    for (time, selected) in [(2.0, true), (2.1, false)] {
        let actions = click(&mut tab, time, left + Vec2::new(15.0, 0.0));
        assert!(actions
            .iter()
            .all(|action| matches!(action, Action::Focus(1))));
        assert_eq!(tab.selected.contains(&folder), selected);
    }
    let name = left + Vec2::new(90.0, 0.0);
    click(&mut tab, 3.0, name);
    let actions = click(&mut tab, 3.1, name);
    assert!(actions
        .iter()
        .any(|action| matches!(action, Action::Open(1, path) if path == &folder)));
    assert!(!actions
        .iter()
        .any(|action| matches!(action, Action::ToggleFolder(..))));
}

#[test]
fn list_disclosure_keeps_depth_visible_inside_narrow_name_columns() {
    for name_width in [100.0, 128.0, 220.0] {
        for checkbox in [0.0, 24.0] {
            let mut last = 0.0;
            for depth in [0, 1, 2, 3, 500] {
                let (gutter, icon) = disclosure::spacing(name_width, checkbox, depth);
                assert!(depth > 3 || gutter > last);
                assert!(gutter + icon < name_width);
                last = gutter;
            }
        }
    }
}
