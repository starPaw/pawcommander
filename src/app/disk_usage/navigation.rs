use super::{folder_icon, node_detail, node_name, row_size, Analysis, Display, View};
use crate::{
    i18n::text,
    icons::{self, Icon},
    theme::{self, Palette},
};
use eframe::egui::{self, vec2, Align, Button, FontId, Layout, Rect, Sense, Ui, Vec2};

impl Display {
    pub(super) fn view_selector(&mut self, ui: &mut Ui) {
        segments(
            ui,
            &mut self.view,
            &[
                (View::Columns, Icon::FolderColumns, text!("Колонки")),
                (View::Map, Icon::Grid, text!("Карта")),
                (View::Tree, Icon::Breadcrumbs, text!("Дерево")),
            ],
        );
    }

    pub(super) fn navigation(&mut self, ui: &mut Ui, analysis: &Analysis, wide: bool) {
        let modes = [
            (false, Icon::Folder, text!("Папки")),
            (true, Icon::List, text!("Крупнейшие файлы")),
        ];
        let before = (self.view, self.files);
        if wide {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width() - 262.0, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(ui.available_width());
                        self.path_bar(ui, analysis);
                    },
                );
                segments(ui, &mut self.files, &modes);
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                self.view_selector(ui);
                segments(ui, &mut self.files, &modes);
            });
            ui.horizontal(|ui| self.path_bar(ui, analysis));
        }
        if before != (self.view, self.files) {
            self.hovered = None;
        }
    }

    fn path_bar(&mut self, ui: &mut Ui, analysis: &Analysis) {
        let folder = self.browser.folder;
        let node = &analysis.nodes[folder];
        let p = Palette::from_ctx(ui.ctx());
        let mut target = None;
        ui.spacing_mut().item_spacing.x = 2.0;
        if let Some(parent) = node.parent
            && icons::button(ui, Icon::Up, "", false)
                .on_hover_text(text!("На уровень выше"))
                .clicked()
        {
            target = Some(parent);
        }
        let size = row_size(node);
        let width = |s: &str| {
            ui.painter()
                .layout_no_wrap(s.to_string(), FontId::proportional(14.0), p.ink)
                .size()
                .x
        };
        let size_width = width(&size) + 22.0;
        let show_size = size_width + 145.0 < ui.available_width();
        let budget = ui.available_width() - if show_size { size_width } else { 0.0 };
        // Measure from the current folder backwards. Very deep paths only
        // require laying out the handful of labels visible in the toolbar.
        let trail = &self.browser.trail;
        let mut labels = Vec::new();
        let mut remaining = budget;
        for (i, &id) in trail.iter().enumerate().rev() {
            let name = node_name(analysis, &analysis.nodes[id]);
            let current = id == folder;
            let w = (width(&name) + if current { 37.0 } else { 14.0 }).min(238.0);
            let room = remaining - if i > 0 { 53.0 } else { 2.0 };
            if !current && w + 19.0 > room {
                break;
            }
            labels.push((id, name, w.min(room.max(40.0))));
            remaining -= w + 19.0;
        }
        let hidden = &trail[..trail.len() - labels.len()];
        if !hidden.is_empty() {
            ui.menu_button("…", |ui| {
                ui.set_max_width(320.0);
                egui::ScrollArea::vertical().max_height(280.0).show_rows(
                    ui,
                    30.0,
                    hidden.len(),
                    |ui, rows| {
                        for &id in &hidden[rows] {
                            let name = node_name(analysis, &analysis.nodes[id]);
                            if ui
                                .add_sized(
                                    [ui.available_width(), 30.0],
                                    Button::new((&name, egui::Atom::grow())).truncate(),
                                )
                                .on_hover_ui(|ui| {
                                    ui.label(node_detail(analysis, id));
                                })
                                .clicked()
                            {
                                target = Some(id);
                                ui.close();
                            }
                        }
                    },
                );
            });
        }
        for (id, name, w) in labels.into_iter().rev() {
            let current = id == folder;
            if id != 0 {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                super::chevron(ui, r.center(), false, p.muted);
            }
            let sense = if current {
                Sense::CLICK
            } else {
                Sense::click()
            };
            let (r, resp) = ui.allocate_exact_size(vec2(w, 28.0), sense);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            if resp.hovered() {
                ui.painter().rect_filled(r, 5, p.raised);
            }
            theme::paint_focus(ui, &resp, 5);
            let mut start = r.left() + 6.0;
            if current {
                folder_icon(
                    ui,
                    Rect::from_center_size(r.left_center() + vec2(15.0, 0.0), Vec2::splat(19.0)),
                    p.blue,
                );
                start += 23.0;
            }
            super::views::label_at(
                ui,
                start,
                r.right() - 5.0,
                r.center().y,
                name,
                14.0,
                if current || resp.hovered() {
                    p.ink
                } else {
                    p.muted
                },
            );
            let resp = resp.on_hover_ui(|ui| {
                ui.label(node_detail(analysis, id));
            });
            resp.context_menu(|ui| {
                if ui.button(text!("Копировать путь")).clicked() {
                    ui.ctx()
                        .copy_text(analysis.folder.join(analysis.path(id)).display());
                    ui.close();
                }
            });
            if !current
                && resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                target = Some(id);
            }
        }
        if show_size {
            ui.separator();
            ui.strong(size).on_hover_ui(|ui| {
                ui.label(node_detail(analysis, folder));
            });
        }
        if let Some(id) = target {
            self.browser.open(analysis, id);
            self.hovered = None;
            self.scroll_to = None;
        }
    }
}

fn segments<T: Copy + Eq>(ui: &mut Ui, selected: &mut T, choices: &[(T, Icon, &'static str)]) {
    let p = Palette::from_ctx(ui.ctx());
    let compact = ui.ctx().content_rect().width() < 500.0;
    egui::Frame::new()
        .fill(p.surface.lerp_to_gamma(p.ink, 0.06))
        .corner_radius(8)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().button_padding.y = 4.0;
                ui.spacing_mut().button_padding.x = if compact { 4.0 } else { 9.0 };
                for &(value, icon, name) in choices {
                    let active = *selected == value;
                    let tint = if active { p.blue } else { p.muted };
                    let title = egui::RichText::new(name).size(13.5).color(if active {
                        p.ink
                    } else {
                        p.muted
                    });
                    let mut button = if compact {
                        Button::selectable(active, title)
                    } else {
                        let glyph = egui::Atom::paint(Vec2::splat(17.0), move |ui, args| {
                            segment_icon(ui, args.rect, icon, tint);
                        });
                        Button::selectable(active, (glyph, title))
                    }
                    .min_size(vec2(0.0, 27.0))
                    .corner_radius(6);
                    if active {
                        button = button.fill(p.bg.lerp_to_gamma(p.blue, 0.20));
                    }
                    let response = ui.add(button);
                    theme::paint_focus(ui, &response, 6);
                    if response.clicked() {
                        *selected = value;
                    }
                }
            });
        });
}

fn segment_icon(ui: &Ui, r: Rect, icon: Icon, tint: egui::Color32) {
    let pen = egui::Stroke::new(1.4, tint);
    let at = |x, y| r.center() + vec2(x, y);
    match icon {
        Icon::Folder => folder_icon(ui, r, tint),
        Icon::Grid => {
            ui.painter().circle_stroke(r.center(), 6.8, pen);
            ui.painter().add(egui::Shape::line(
                vec![at(0.0, -6.8), r.center(), at(6.8, 0.0)],
                pen,
            ));
        }
        Icon::List => {
            for (i, len) in [13.0, 9.0, 5.0].into_iter().enumerate() {
                let y = 4.5 * i as f32 - 4.5;
                ui.painter()
                    .line_segment([at(-6.5, y), at(len - 6.5, y)], pen);
            }
        }
        Icon::Breadcrumbs => {
            ui.painter()
                .line_segment([at(-6.0, -6.0), at(-6.0, 5.0)], pen);
            for y in [-4.0, 5.0] {
                ui.painter().line_segment([at(-6.0, y), at(-1.0, y)], pen);
                ui.painter().rect_stroke(
                    Rect::from_center_size(at(3.0, y), vec2(8.0, 5.0)),
                    1,
                    pen,
                    egui::StrokeKind::Inside,
                );
            }
        }
        _ => icons::paint(ui, r, icon, tint),
    }
}
