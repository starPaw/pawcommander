use super::super::folder_icon;
use super::{accent, bar, label_at, map, node_detail, node_name, row_size, Action, NodeId, Panel};
use crate::{i18n::text, icons, theme};
use eframe::egui::{self, pos2, vec2, Align2, FontId, Rect, Sense, Ui, Vec2};

impl Panel<'_> {
    pub(super) fn file_row(&mut self, ui: &mut Ui, rect: Rect, files: &[NodeId], index: usize) {
        let id = files[index];
        let node = &self.analysis.nodes[id];
        let p = self.palette;
        let color = accent(
            &p,
            self.browser
                .color_index(self.analysis, id)
                .unwrap_or_default(),
        );
        let name = node_name(self.analysis, node);
        let size = row_size(node);
        let selected = self.browser.selected == Some(id);
        let mid = rect.center().y;
        let area = rect.shrink2(vec2(4.0, 0.0));
        let reveal = area.with_min_x(area.right() - 35.0);
        let body = area.with_max_x(reveal.left());
        let resp = ui.interact(body, ui.scope_id().with("file"), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                true,
                selected,
                format!("{name} · {size}"),
            )
        });
        let jump = ui.interact(reveal, ui.scope_id().with("reveal"), Sense::click());
        let caption = text!("Показать в папке");
        jump.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{caption} · {name}"))
        });
        if jump.clicked() || resp.double_clicked() {
            self.action = Some(Action::Reveal(id));
        } else if resp.clicked() {
            self.action = Some(Action::Open(id));
        }
        let hover = resp.hovered() || jump.hovered();
        if hover {
            self.hovered = Some(id);
        }
        let painter = ui.painter();
        if selected || hover || self.active == Some(id) {
            painter.rect_filled(
                area,
                6.0,
                p.bg.lerp_to_gamma(color, if selected { 0.22 } else { 0.12 }),
            );
        }
        theme::paint_focus(ui, &resp, 5);
        theme::paint_focus(ui, &jump, 5);
        let mut start = body.left() + 6.0;
        let end = body.right() - 9.0;
        if area.width() > 380.0 {
            let digits = (files.len().ilog10() + 1).max(3);
            let rank_width = 8.0 * digits as f32;
            painter.text(
                pos2(start + rank_width, mid),
                Align2::RIGHT_CENTER,
                index + 1,
                FontId::proportional(12.0),
                p.muted,
            );
            start += rank_width + 12.0;
        }
        if area.width() > 265.0 {
            let tile = Rect::from_center_size(pos2(start + 16.0, mid), Vec2::splat(33.0));
            painter.rect_filled(tile, 8.0, p.bg.lerp_to_gamma(color, 0.15));
            icons::paint(ui, tile.shrink(5.5), icons::file_icon(&name, false), color);
            start += 43.0;
        }
        let total = self.analysis.nodes[self.browser.folder].allocated;
        let amount = painter.text(
            pos2(end, mid - 11.0),
            Align2::RIGHT_CENTER,
            size,
            FontId::proportional(14.0),
            p.ink,
        );
        let share = painter.text(
            pos2(end, mid + 8.0),
            Align2::RIGHT_CENTER,
            map::percent(node.allocated, total),
            FontId::proportional(12.0),
            p.muted,
        );
        let name_end = amount.left().min(share.left()) - 10.0;
        label_at(ui, start, name_end, mid - 11.0, name, 14.5, p.ink);
        label_at(
            ui,
            start,
            name_end,
            mid + 8.0,
            self.file_parent(ui, id, name_end - start),
            12.5,
            p.muted,
        );
        bar(
            ui,
            Rect::from_min_max(pos2(start, mid + 22.0), pos2(end, mid + 25.0)),
            node.allocated,
            total,
            color,
            p.raised,
        );

        let button = Rect::from_center_size(reveal.center(), Vec2::splat(29.0));
        if jump.hovered() {
            painter.rect_filled(button, 6.0, p.raised);
        }
        folder_icon(
            ui,
            button.shrink(5.5),
            if hover {
                p.blue
            } else {
                p.muted.lerp_to_gamma(p.bg, 0.2)
            },
        );
        jump.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(caption);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_ui(|ui| {
                ui.label(node_detail(self.analysis, id));
            });
    }

    // Keep the containing folder visible. The exact full path stays in the tooltip.
    fn file_parent(&self, ui: &Ui, id: NodeId, width: f32) -> String {
        let mut path = String::new();
        let mut parent = self.analysis.nodes[id].parent;
        while let Some(folder) = parent {
            let node = &self.analysis.nodes[folder];
            let mut candidate = node_name(self.analysis, node);
            if !path.is_empty() {
                candidate.push_str(" / ");
                candidate.push_str(&path);
                let label = ui.painter().layout_no_wrap(
                    candidate.clone(),
                    FontId::proportional(12.5),
                    self.palette.muted,
                );
                let reserve = if folder == self.browser.folder {
                    0.0
                } else {
                    24.0
                };
                if label.size().x + reserve > width {
                    return format!("… / {path}");
                }
            }
            path = candidate;
            if folder == self.browser.folder {
                break;
            }
            parent = node.parent;
        }
        path
    }
}
