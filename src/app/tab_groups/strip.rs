use super::{Group, Operation};
use crate::app::actions::Action;
use crate::app::tabs::{Pane, Tab};
use crate::i18n::text;
use crate::shortcuts::Command;
use crate::tab_drag::TabDropTargets;
use crate::theme::{paint_focus, Palette};
use eframe::egui;

impl Group {
    pub(in crate::app) fn label(&self, tab: String) -> String {
        format!("{tab} · {} · {}", self.name, self.color.label())
    }

    pub(in crate::app) fn stripe(&self, ui: &egui::Ui, rect: egui::Rect, colors: Palette) {
        let start = rect.left_top() + egui::vec2(8.0, 3.0);
        ui.painter().hline(
            start.x..=rect.right() - 8.0,
            start.y,
            egui::Stroke::new(2.5, self.color.tint(colors)),
        );
    }
}

pub(in crate::app) struct Strip<'a> {
    pub(in crate::app) pane: usize,
    pub(in crate::app) actions: &'a mut Vec<Action>,
    pub(in crate::app) targets: &'a mut TabDropTargets,
    pub(in crate::app) menu: &'a mut Option<egui::Id>,
    pub(in crate::app) dragging: bool,
}

impl Strip<'_> {
    /// Each pin partition has its own header. Both control the same group.
    pub(in crate::app) fn visible(&mut self, ui: &mut egui::Ui, pane: &Pane, index: usize) -> bool {
        let tab = &pane.tabs[index];
        let Some(group) = pane.group(tab) else {
            return true;
        };
        let same = |other: &Tab| other.group == tab.group && other.pinned == tab.pinned;
        if index == 0 || !same(&pane.tabs[index - 1]) {
            let count = pane.tabs[index..].iter().take_while(|t| same(t)).count();
            let title = format!("{} · {count}", group.name);
            let name = if tab.pinned {
                crate::tr_format!("{name} (pinned)", name = title)
            } else {
                title
            };
            let command = if group.collapsed {
                text!("Развернуть группу")
            } else {
                text!("Свернуть группу")
            };
            let description = format!("{command} · {name} · {}", group.color.label());
            let mark = if group.collapsed { "▸" } else { "▾" };
            let palette = Palette::from_ctx(ui.ctx());
            let tint = group.color.tint(palette);
            let short: String = group.name.chars().take(17).collect();
            let dots = if short == group.name { "" } else { "…" };
            // The default proportional font lacks both disclosure triangles.
            let button = egui::Button::new((
                egui::RichText::new(mark).monospace(),
                format!("{short}{dots} · {count}"),
            ))
            .fill(palette.surface.lerp_to_gamma(tint, 0.18))
            .stroke(egui::Stroke::new(1.0, tint))
            .min_size(egui::vec2(0.0, 27.0));
            let response = ui
                .push_id(("tab-group", group.id, tab.pinned), |ui| ui.add(button))
                .inner;
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_label(description.clone());
                node.set_expanded(!group.collapsed);
            });
            paint_focus(ui, &response, 5);
            if response.gained_focus() {
                response.scroll_to_me(Some(egui::Align::Center));
            }
            let rect = response.rect.intersect(ui.clip_rect());
            if rect.is_positive() {
                self.targets
                    .add_group(self.pane, rect, index + count, group.id);
            }
            if !self.dragging {
                if response.clicked() {
                    self.actions
                        .push(Action::TabGroup(self.pane, Operation::Toggle(group.id)));
                }
                response.context_menu(|ui| {
                    *self.menu = Some(response.id);
                    for (label, action) in [
                        (Command::TabGroups.label(), Operation::Edit(tab.id)),
                        (text!("Разгруппировать"), Operation::Ungroup(group.id)),
                    ] {
                        if ui.button(label).clicked() {
                            self.actions.push(Action::TabGroup(self.pane, action));
                            ui.close();
                        }
                    }
                });
                response.on_hover_text(description);
            }
        }
        !group.collapsed || pane.current == index
    }
}
