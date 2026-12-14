//! The dialog and the dock use the same filename-first presentation. No
//! metadata lookups here: paths can belong to a remote or stale index.
use super::{FolderTarget, Mode, Results, Search, SearchMatch};
use crate::{
    i18n::text,
    icons::{self, Icon},
    theme::{paint_focus, Palette},
    vfs::Location,
};
use eframe::egui::{self, pos2, vec2, Align2, FontId, Rect, Response, Ui};

fn one_line(value: &str) -> String {
    value
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

impl Results {
    pub(super) fn count_label(&self, lines: bool) -> String {
        let count = crate::i18n::display::integer(self.matches.len());
        let limit = if self.limited {
            text!("+ · Уточните запрос, показаны первые 1000")
        } else {
            ""
        };
        if lines {
            crate::tr_format!(
                "Matching lines: {count}{limit}",
                count = count,
                limit = limit
            )
        } else {
            crate::tr_format!("Found: {count}{limit}", count = count, limit = limit)
        }
    }
}

impl SearchMatch {
    pub(super) fn row(&self, ui: &mut Ui, rect: Rect, selected: bool) -> Response {
        let line = self.context.as_ref().map(|c| c.line);
        let id = ui.scope_id().with(("hit", &self.path, line));
        let response = ui.interact(rect, id, egui::Sense::click());
        let (label, tooltip) = self.labels();
        if let Some(context) = &self.context {
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_description(context.excerpt.clone())
            });
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &label)
        });
        let p = Palette::from_ctx(ui.ctx());
        let painter = ui.painter().with_clip_rect(rect);
        let fill = if selected {
            p.selection
        } else if response.hovered() {
            p.raised
        } else {
            p.bg
        };
        painter.rect_filled(rect, 7, fill);
        if selected {
            painter.rect_filled(
                Rect::from_min_size(rect.min + vec2(0.0, 4.0), vec2(3.0, rect.height() - 8.0)),
                2,
                p.blue,
            );
        }
        let name = one_line(&self.path.name());
        let mut icon = icons::file_icon(&name, false);
        if !name.contains('.') {
            icon = Icon::Breadcrumbs;
        }
        let y = if line.is_some() {
            rect.top() + 14.0
        } else {
            rect.center().y
        };
        icons::paint_on(
            &painter,
            Rect::from_center_size(pos2(rect.left() + 18.0, y), vec2(18.0, 18.0)),
            icon,
            icons::tint(icon, p),
            ui.visuals().dark_mode,
        );
        let left = rect.left() + 35.0;
        let right = rect.right() - 10.0;
        let width = (right - left).max(0.0);
        let mut job = egui::text::LayoutJob::simple(
            name,
            FontId::proportional(14.0),
            if selected { p.blue } else { p.ink },
            width * 0.62,
        );
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        let parent_x = left + galley.size().x + 18.0;
        painter.galley(pos2(left, y - galley.size().y * 0.5), galley, p.ink);
        if parent_x < right
            && let Some(parent) = self.path.path().parent()
        {
            let path_rect = Rect::from_min_max(pos2(parent_x, rect.top()), rect.max);
            painter.with_clip_rect(path_rect).text(
                pos2(right, y),
                Align2::RIGHT_CENTER,
                one_line(&parent.to_string_lossy()),
                FontId::proportional(12.0),
                p.muted,
            );
        }
        if let Some(context) = &self.context {
            let bottom = pos2(left, rect.bottom() - 5.0);
            let number = painter.text(
                bottom,
                Align2::LEFT_BOTTOM,
                context.line.to_string(),
                FontId::monospace(12.0),
                p.teal,
            );
            let mut job = egui::text::LayoutJob::default();
            let font = FontId::monospace(12.0);
            let normal = egui::TextFormat::simple(font, p.ink);
            let highlight = egui::TextFormat {
                color: p.surface,
                background: p.yellow,
                ..normal.clone()
            };
            // Use the scanner's UTF-8 byte offsets before escaping tabs. Regex
            // evaluation stays on the worker, even while scrolling or resizing.
            let span = context.highlight.clone();
            job.append(
                &one_line(&context.excerpt[..span.start]),
                0.0,
                normal.clone(),
            );
            job.append(&one_line(&context.excerpt[span.clone()]), 0.0, highlight);
            job.append(&one_line(&context.excerpt[span.end..]), 0.0, normal);
            let galley = painter.layout_job(job);
            painter.galley(
                pos2(number.right() + 10.0, bottom.y - galley.size().y),
                galley,
                p.ink,
            );
        }
        paint_focus(ui, &response, 6);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        response.on_hover_ui(|ui| {
            ui.label(tooltip);
            if let Some(context) = &self.context {
                ui.label(&context.excerpt);
            }
        })
    }
}

impl Search {
    pub(super) fn show_hits(
        &mut self,
        ui: &mut Ui,
        fresh: bool,
        moved: bool,
        mut reveal: bool,
    ) -> (Option<Location>, bool) {
        let Some(results) = &self.results else {
            return (None, false);
        };
        let lines = self.mode == Mode::Folder && self.target() != FolderTarget::Name;
        let count = results.matches.len();
        let can_reveal = !self.checking_index_reveal();
        let mut dock = false;
        ui.separator();
        let heading = ui.horizontal_wrapped(|ui| {
            ui.strong(results.count_label(lines));
            if count > 0 {
                let preview = ui.add_enabled(
                    self.selected.is_some() && can_reveal,
                    egui::Button::new(text!("Быстрый просмотр"))
                        .shortcut_text(ui.ctx().format_shortcut(&super::preview_shortcut())),
                );
                if preview.enabled()
                    && (preview.clicked()
                        || (!egui::Popup::is_any_open(ui.ctx())
                            && self.saved_edit.is_none()
                            && ui.input_mut(|i| i.consume_shortcut(&super::preview_shortcut()))))
                    && let Some(hit) = self.selected.and_then(|index| results.matches.get(index))
                {
                    self.preview_requested = results.preview_list(&hit.path);
                    self.focus = false;
                }
                let show = ui.add_enabled(
                    self.selected.is_some() && can_reveal,
                    egui::Button::new(text!("Показать в панели")),
                );
                reveal |= show.clicked();
                let button = ui.add_enabled(
                    can_reveal,
                    egui::Button::new(text!("Показать результаты отдельной панелью")),
                );
                if button.clicked() {
                    button.surrender_focus();
                    dock = true;
                }
            }
        });
        if fresh {
            let mut first_hits = heading.response.rect;
            first_hits.max.y += 130.0;
            ui.scroll_to_rect(first_hits, None);
        }
        let warning = results.warning();
        if !warning.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, warning.as_ref());
        }
        if count == 0 && self.error.is_none() {
            ui.label(match self.mode {
                Mode::Folder if lines => text!("В просмотренных файлах совпадений нет."),
                Mode::Folder => text!("В просмотренных папках совпадений нет."),
                Mode::Index => {
                    text!("Совпадений в индексе нет. Проверьте запрос и актуальность базы locate.")
                }
            });
        }
        if !can_reveal {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(text!("Проверка пути из индекса…"));
            });
        } else if count > 0 {
            ui.label(
                egui::RichText::new(text!("Стрелки для выбора · Enter для перехода к файлу"))
                    .size(12.0)
                    .color(Palette::from_ctx(ui.ctx()).muted),
            );
        }

        // One scroll area for options and hits. Compute the requested row even
        // when it is offscreen, but lay out only the visible subset.
        let pitch = if lines { 53.0 } else { 37.0 };
        let (_, list) = ui.allocate_space(vec2(ui.available_width(), pitch * count as f32));
        let row_rect = |index: usize| {
            Rect::from_min_size(
                list.min + vec2(0.0, index as f32 * pitch),
                vec2(list.width(), pitch - 3.0),
            )
        };
        if moved && let Some(index) = self.selected {
            ui.scroll_to_rect(row_rect(index), None);
        }
        let first = ((ui.clip_rect().top() - list.top()) / pitch).floor() as usize;
        let end = ((ui.clip_rect().bottom() - list.top()) / pitch).ceil() as usize;
        for (index, hit) in results.matches.iter().enumerate().take(end).skip(first) {
            let response = hit.row(ui, row_rect(index), self.selected == Some(index));
            if response.clicked() {
                self.selected = Some(index);
                self.focus = true;
                ui.ctx().request_repaint();
            }
            if response.double_clicked() && can_reveal {
                self.selected = Some(index);
                reveal = true;
            }
        }
        let path = self
            .selected
            .filter(|_| reveal && can_reveal)
            .and_then(|index| results.matches.get(index))
            .map(|hit| hit.path.clone());
        (path, dock)
    }
}
