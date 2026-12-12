use super::*;
use crate::app::state::PaneSession;
use crate::app::tab_strip::tab_strip;
use crate::app::tabs::move_tab;
use crate::drag_drop::DropTargets;
use crate::tab_drag::{TabDrop, TabDropTargets};
use crate::test_ui::ContextExt as _;
use std::path::Path;

pub(super) fn sample(root: &Path, ctx: &egui::Context) -> Pane {
    let tabs = ["alpha", "beta", "gamma", "delta"].map(|name| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        Tab::new(path.into(), ctx)
    });
    Pane::new(tabs.into())
}

fn grouped(root: &Path, ctx: &egui::Context, name: &str) -> Pane {
    let mut pane = sample(root, ctx);
    pane.tabs[0].group = Some(7);
    pane.tabs[1].group = Some(7);
    pane.restore_groups(vec![Group {
        id: 7,
        name: name.into(),
        color: Color::Purple,
        collapsed: true,
    }]);
    pane
}

#[test]
fn restored_sessions_include_colors_and_collapse_but_old_and_dangling_data_keep_all_tabs() {
    let ctx = egui::Context::default();
    let root = tempfile::tempdir().unwrap();
    let mut pane = grouped(root.path(), &ctx, "Drafts");
    pane.toggle_pin(1);
    let value = serde_json::to_value(pane.session()).unwrap();
    let session: PaneSession = serde_json::from_value(value.clone()).unwrap();
    let restored = Pane::from_session(session, root.path(), &ctx);
    assert_eq!(restored.groups, pane.groups);
    assert_eq!(restored.pinned_count(), 1);
    assert_eq!(restored.tab().path, pane.tab().path);
    assert_eq!(restored.tab().group, Some(7));
    assert_eq!(restored.tabs[0].group, Some(7));
    let mut legacy = value;
    legacy.as_object_mut().unwrap().remove("groups");
    for tab in legacy["tabs"].as_array_mut().unwrap() {
        tab.as_object_mut().unwrap().remove("group");
    }
    for malformed in [false, true] {
        if malformed {
            legacy["tabs"][0]["group"] = serde_json::json!(42);
        }
        let session = serde_json::from_value(legacy.clone()).unwrap();
        let plain = Pane::from_session(session, root.path(), &ctx);
        assert_eq!(plain.tab().path, pane.tab().path);
        assert_eq!(plain.tabs.len(), 4);
        assert!(plain.groups.is_empty());
        assert!(plain.tabs.iter().all(|t| t.group.is_none()));
    }
}

#[test]
fn pin_and_reopen_keep_membership_without_resurrecting_a_removed_group() {
    let ctx = egui::Context::default();
    let root = tempfile::tempdir().unwrap();
    let mut pane = grouped(root.path(), &ctx, "Sources");
    let active = pane.tab().id;
    pane.toggle_pin(1);
    assert_eq!(pane.pinned_count(), 1);
    assert!(!pane.can_close_tab(0));
    assert_eq!(pane.tab().id, active);
    pane.close_tab(pane.current);
    assert!(pane.reopen_tab(&ctx));
    assert_eq!(pane.tab().group, Some(7));
    assert!(!pane.tab().pinned);
    pane.close_tab(pane.current);
    pane.toggle_pin(0);
    pane.close_tab(0);
    assert!(pane.groups.is_empty());
    assert!(pane.reopen_tab(&ctx));
    assert!(pane.tab().group.is_none());
}

#[test]
fn drag_across_panes_respects_pins_and_requires_a_destination_group() {
    let ctx = egui::Context::default();
    let root = tempfile::tempdir().unwrap();
    let mut panes = [
        grouped(root.path(), &ctx, "Left"),
        grouped(root.path(), &ctx, "Right"),
    ];
    let id = panes[0].tab().id;
    let transfer = |id, slot, group| TabDrop {
        source: 0,
        id,
        destination: 1,
        group,
        slot,
    };
    assert!(!move_tab(&mut panes, transfer(id, 4, Some(999)), &ctx));
    assert!(move_tab(&mut panes, transfer(id, 4, None), &ctx));
    assert_eq!(panes[1].tab().id, id);
    assert!(panes[1].tab().group.is_none());
    let other = panes[0].tabs[1].id;
    assert!(move_tab(&mut panes, transfer(other, 1, None), &ctx));
    assert_eq!(panes[1].tab().group, Some(7));
    panes[0].toggle_pin(0);
    let pin = panes[0].tabs[0].id;
    assert!(move_tab(&mut panes, transfer(pin, 3, Some(7)), &ctx));
    assert_eq!(panes[1].tabs[0].id, pin);
    assert_eq!(panes[1].pinned_count(), 1);
    assert_eq!(panes[1].tab().group, Some(7));
    assert_eq!(panes[1].groups[0].name, "Right");
    assert!(panes[0].groups.is_empty());
    assert_eq!(panes[0].tabs.len() + panes[1].tabs.len(), 8);
}

#[test]
fn collapsed_header_is_accessible_keeps_the_active_tab_and_accepts_a_drop() {
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let root = tempfile::tempdir().unwrap();
    let mut panes = [
        grouped(root.path(), &ctx, "Notes"),
        sample(root.path(), &ctx),
    ];
    let frame = |panes: &mut [Pane; 2], events| {
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(880., 180.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let mut targets = TabDropTargets::default();
                egui::CentralPanel::default().show(ui, |ui| {
                    tab_strip(
                        ui,
                        &mut panes[0],
                        0,
                        &mut vec![],
                        &mut DropTargets::default(),
                        &mut targets,
                        true,
                    );
                });
                if let Some(drop) = targets.finish(&ctx, true) {
                    move_tab(panes, drop, &ctx);
                }
            },
        )
    };
    let output = frame(&mut panes, vec![]);
    let nodes = &output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes;
    let header = nodes
        .iter()
        .find(|(_, n)| {
            n.is_expanded() == Some(false) && n.label().is_some_and(|s| s.contains("Notes"))
        })
        .unwrap();
    assert_eq!(header.1.role(), Role::Button);
    let tabs = nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Tab)
        .filter_map(|(_, n)| n.label())
        .collect::<Vec<_>>();
    assert!(tabs
        .iter()
        .any(|label| label.starts_with("alpha") && label.contains("Notes")));
    assert!(!tabs.iter().any(|label| label.starts_with("beta")));
    let center = |part: &str| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(t) if t.galley.text().contains(part) => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap()
    };
    let origin = center("gamma");
    let target = center("Notes");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let id = panes[0].tabs[2].id;
    frame(
        &mut panes,
        vec![egui::Event::PointerMoved(origin), button(origin, true)],
    );
    frame(&mut panes, vec![egui::Event::PointerMoved(target)]);
    frame(&mut panes, vec![button(target, false)]);
    assert_eq!(panes[0].tab().id, id);
    assert_eq!(panes[0].tab().group, Some(7));
    assert!(panes[0].groups[0].collapsed);
}
