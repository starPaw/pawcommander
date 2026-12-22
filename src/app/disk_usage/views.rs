mod files;

use super::{
    accent,
    browser::{Browser, Entry, Group, Row},
    human_size, map, node_detail, node_name, row_size, Analysis, Coverage, Display, Kind, NodeId,
    View,
};
use crate::{
    i18n::text,
    icons::{self, Icon},
    theme::{self, Palette},
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Ui, Vec2};

#[derive(Clone, Copy)]
enum Action {
    Open(NodeId),
    Reveal(NodeId),
    Toggle(Entry),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum List {
    Column(NodeId),
    Ranking,
    Tree,
    Files,
    TopFiles,
}

struct Panel<'a> {
    analysis: &'a Analysis,
    browser: &'a Browser,
    palette: Palette,
    active: Option<NodeId>,
    hovered: Option<NodeId>,
    action: Option<Action>,
    scroll_to: Option<NodeId>,
}

impl Display {
    pub(super) fn show(&mut self, ui: &mut Ui, analysis: &Analysis, run: u64, height: f32) {
        let (body, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let mut panel = Panel {
            analysis,
            browser: &self.browser,
            palette: Palette::from_ctx(ui.ctx()),
            active: self.hovered.or(self.browser.selected),
            hovered: None,
            action: None,
            scroll_to: self.scroll_to.take(),
        };
        let mut content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("usage", run, self.view, self.files))
                .max_rect(body),
        );
        content.shrink_clip_rect(body);
        let p = panel.palette;
        content.painter().rect_filled(body, 8.0, p.bg);
        content.painter().rect_stroke(
            body,
            8.0,
            egui::Stroke::new(1.0, p.line),
            egui::StrokeKind::Inside,
        );
        if self.files && self.view == View::Columns {
            panel.list(&mut content, body, List::Files, None);
        } else {
            let (list, map_area) = layout(body, self.view);
            let stroke = egui::Stroke::new(1.0, p.line);
            if list.top() > map_area.top() {
                content
                    .painter()
                    .hline(body.x_range(), list.top() - 2.0, stroke);
            } else {
                content.painter().vline(
                    list.left().max(map_area.left()) - 2.0,
                    body.y_range(),
                    stroke,
                );
            }
            let mode = if self.files {
                List::Files
            } else if self.view == View::Tree {
                List::Tree
            } else {
                List::Ranking
            };
            if self.view == View::Columns {
                panel.columns(&mut content, list);
            } else {
                panel.list(&mut content, list, mode, None);
            }
            let mut plot = map_area;
            if self.view == View::Tree
                && !self.files
                && !analysis.largest_three(self.browser.folder).is_empty()
                && map_area.height() >= 315.0
            {
                let top = map_area.bottom() - 144.0;
                panel.list(&mut content, map_area.with_min_y(top), List::TopFiles, None);
                plot.set_bottom(top - 4.0);
            }
            let mut chart =
                content.new_child(egui::UiBuilder::new().id_salt("plot").max_rect(plot));
            chart.shrink_clip_rect(plot);
            let (clicked, hovered) = map::show(
                &mut chart,
                analysis,
                &self.browser,
                panel.hovered.or(self.browser.selected),
                plot.height(),
                self.view == View::Map,
            );
            if let Some(id) = clicked {
                panel.action = Some(if analysis.nodes[id].kind == Kind::File {
                    Action::Reveal(id)
                } else {
                    Action::Open(id)
                });
            }
            panel.hovered = hovered.or(panel.hovered);
        }
        let hovered = panel.hovered;
        let action = panel.action;
        if hovered != self.hovered {
            ui.ctx().request_repaint();
        }
        self.hovered = hovered;
        if let Some(action) = action {
            self.hovered = None;
            match action {
                Action::Open(id) => self.browser.open(analysis, id),
                Action::Reveal(id) => {
                    self.browser.reveal(analysis, id);
                    self.files = false;
                    self.scroll_to = Some(id);
                }
                Action::Toggle(entry) => self.browser.toggle(entry),
            }
            ui.ctx().request_repaint();
        }
        if let Some(id) = self.hovered.or(self.browser.selected) {
            let node = &analysis.nodes[id];
            let path = analysis
                .folder
                .join(analysis.path(id))
                .display()
                .escape_debug()
                .to_string();
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("{}   ·   {path}", row_size(node))).size(12.0),
                )
                .truncate()
                .selectable(true),
            )
            .on_hover_ui(|ui| {
                ui.label(node_detail(analysis, id));
            });
        } else {
            let note =
                text!("Размеры по выделенным блокам. Клоны APFS могут использовать общие блоки.");
            ui.add(
                egui::Label::new(egui::RichText::new(note).size(12.0).color(p.muted)).truncate(),
            )
            .on_hover_text(note);
        }
    }
}

fn layout(body: Rect, view: View) -> (Rect, Rect) {
    if body.width() < 475.0 && body.height() >= 260.0 {
        let y = body.top() + body.height() * 0.43;
        return (body.with_min_y(y + 2.0), body.with_max_y(y - 2.0));
    }
    let fraction = match view {
        View::Columns => 0.58,
        View::Map => 0.54,
        View::Tree => 0.64,
    };
    let x = body.left() + body.width() * fraction;
    let left = body.with_max_x(x - 2.0);
    let right = body.with_min_x(x + 2.0);
    if view == View::Map {
        (right, left)
    } else {
        (left, right)
    }
}

impl Panel<'_> {
    fn columns(&mut self, ui: &mut Ui, area: Rect) {
        let columns = &self.browser.columns;
        let count = columns
            .len()
            .min((area.width() / 180.0).floor().max(1.0) as usize);
        let visible = &columns[columns.len() - count..];
        let width = area.width() / count as f32;
        for (i, column) in visible.iter().enumerate() {
            let x = area.left() + width * i as f32;
            let col = area.with_min_x(x).with_max_x(x + width);
            if i > 0 {
                ui.painter()
                    .vline(x, col.y_range(), egui::Stroke::new(1.0, self.palette.line));
            }
            self.list(
                ui,
                col,
                List::Column(column.folder),
                visible.get(i + 1).map(|c| c.folder),
            );
        }
    }

    fn list(&mut self, ui: &mut Ui, area: Rect, list: List, path_child: Option<NodeId>) {
        let folder = self.browser.folder;
        // A column keeps its scroll position as it shifts left to make room for a child.
        let owner = if let List::Column(id) = list {
            id
        } else {
            folder
        };
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((list, owner))
                .max_rect(area.shrink(3.0)),
        );
        body.shrink_clip_rect(area);
        body.spacing_mut().item_spacing.y = 2.0;
        let column = match list {
            List::Column(id) => self.browser.columns.iter().find(|c| c.folder == id),
            _ => self.browser.columns.last(),
        }
        .expect("a scanned folder always has a column");
        let files = match list {
            List::TopFiles => Some(self.analysis.largest_three(folder)),
            List::Files => Some(self.browser.files(self.analysis)),
            _ => None,
        };
        let browser = self.browser;
        let analysis = self.analysis;
        let rows = || browser.rows(analysis, column, list == List::Tree);
        let count = files.map_or_else(|| rows().len(), <[NodeId]>::len);
        self.header(&mut body, list, count, path_child.is_some());
        if count == 0 {
            let empty = match (files.is_some(), self.analysis.nodes[folder].coverage) {
                (true, Coverage::Complete) => text!("Обычные файлы не найдены"),
                (true, _) => text!("Обычные файлы пока не учтены"),
                (false, Coverage::Complete) => text!("Папка пуста"),
                (false, _) => text!("Нет данных"),
            };
            body.weak(empty);
            return;
        }
        let height = match list {
            List::Files => 59.0,
            List::Ranking => 49.0,
            List::TopFiles => 32.0,
            List::Column(_) => 34.0,
            _ => 30.0,
        };
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("entries")
            .max_height(body.available_height())
            .min_scrolled_height(0.0)
            .auto_shrink([false, false]);
        let mut target = self
            .scroll_to
            .filter(|_| owner == folder && files.is_none());
        if matches!(list, List::Column(_)) {
            let key = body.make_persistent_id("path-child");
            let changed = body.data_mut(|data| {
                let last = data.get_temp::<Option<NodeId>>(key).flatten();
                if last != path_child {
                    data.insert_temp(key, path_child);
                }
                last != path_child
            });
            if changed && path_child.is_some() {
                target = path_child;
            }
        }
        if let Some(id) = target
            && let Some(index) = rows().position(self.analysis, id)
        {
            let offset = (height + body.spacing().item_spacing.y) * index as f32;
            scroll = scroll.vertical_scroll_offset(
                (offset - (body.available_height() - height) * 0.5).max(0.0),
            );
        }
        scroll.show_rows(&mut body, height, count, |ui, range| {
            for index in range {
                let row = if let Some(files) = files {
                    Row {
                        entry: Entry::Node(files[index]),
                        depth: 0,
                    }
                } else {
                    rows().get(self.analysis, index)
                };
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
                let id = ui.make_persistent_id((list, row.entry));
                let mut line = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect));
                line.shrink_clip_rect(rect);
                if list == List::Files
                    && let Some(files) = files
                {
                    self.file_row(&mut line, rect, files, index);
                } else {
                    self.row(&mut line, rect, row, list, path_child);
                }
            }
        });
    }

    fn header(&mut self, ui: &mut Ui, list: List, count: usize, clickable: bool) {
        let p = self.palette;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
        let title = match list {
            List::Column(id) => node_name(self.analysis, &self.analysis.nodes[id]),
            List::Tree => text!("Имя").to_owned(),
            List::Ranking => text!("Содержимое папки").to_owned(),
            List::TopFiles => text!("Крупнейшие файлы").to_owned(),
            List::Files => format!(
                "{}  ·  {}",
                text!("Крупнейшие файлы"),
                crate::i18n::display::integer(count as u64)
            ),
        };
        let painter = ui.painter();
        painter.rect_filled(r, 4.0, p.bg.lerp_to_gamma(p.raised, 0.40));
        painter.hline(r.x_range(), r.bottom(), egui::Stroke::new(1.0, p.line));
        if clickable && let List::Column(id) = list {
            let resp = ui.interact(r, ui.scope_id().with("header"), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &title));
            if resp.hovered() {
                painter.rect_filled(r, 4.0, p.raised);
            }
            theme::paint_focus(ui, &resp, 4);
            if resp.on_hover_text(&title).clicked() {
                self.action = Some(Action::Open(id));
            }
        }
        let mut end = r.right() - if list == List::Files { 48.0 } else { 9.0 };
        if r.width() > 152.0 && list != List::TopFiles {
            let arrow = Rect::from_center_size(pos2(end - 6.0, r.center().y), Vec2::splat(14.0));
            icons::paint(ui, arrow, Icon::ChevronDown, p.muted);
            let size = painter.text(
                pos2(end - 16.0, r.center().y),
                Align2::RIGHT_CENTER,
                text!("Размер"),
                FontId::proportional(12.5),
                p.muted,
            );
            end = size.left() - 8.0;
            if list == List::Tree && r.width() > 310.0 {
                let x = r.right() - 129.0 - (r.width() - 10.0) * 0.26;
                painter.text(
                    pos2(x, r.center().y),
                    Align2::LEFT_CENTER,
                    text!("Доля"),
                    FontId::proportional(12.5),
                    p.muted,
                );
                end = x - 8.0;
            }
        }
        label_at(
            ui,
            r.left() + 9.0,
            end,
            r.center().y,
            title,
            13.0,
            if list == List::TopFiles {
                p.ink
            } else {
                p.muted
            },
        );
    }

    fn row(&mut self, ui: &mut Ui, rect: Rect, row: Row, list: List, path_child: Option<NodeId>) {
        let p = self.palette;
        let folder = self.browser.folder;
        let total = self.analysis.nodes[folder].allocated;
        let mut area = rect.shrink2(vec2(5.0, 0.0));
        // All expanded branches use the same origin and scale, regardless of indentation.
        let show_bar = list == List::Tree && area.width() > 300.0;
        let track_width = area.width() * 0.26;
        let reserve = if show_bar { track_width + 210.0 } else { 145.0 };
        let offset = (row.depth as f32 * 16.0).min((area.width() - reserve).max(0.0));
        area.set_left(area.left() + offset);
        let Entry::Node(id) = row.entry else {
            self.group_row(ui, area, row.entry);
            return;
        };
        let node = &self.analysis.nodes[id];
        let label = node_name(self.analysis, node);
        let size = row_size(node);
        let color = self
            .browser
            .color_index(self.analysis, id)
            .map_or(p.blue, |i| accent(&p, i));
        let selected = path_child == Some(id) || self.browser.selected == Some(id);
        if list == List::Tree {
            if !node.children.is_empty() {
                let open = self.browser.expanded.contains(&id);
                let caption = if open {
                    text!("Свернуть папку")
                } else {
                    text!("Развернуть папку")
                };
                let toggle = area.with_max_x(area.left() + 22.0);
                let resp = ui.interact(toggle, ui.scope_id().with("toggle"), Sense::click());
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        true,
                        format!("{caption} · {label}"),
                    )
                });
                theme::paint_focus(ui, &resp, 4);
                super::chevron(
                    ui,
                    toggle.center(),
                    open,
                    if resp.hovered() { p.ink } else { p.muted },
                );
                if resp.on_hover_text(caption).clicked() {
                    self.action = Some(Action::Toggle(row.entry));
                }
            }
            area.set_left(area.left() + 22.0);
        }
        let resp = ui
            .interact(area, ui.scope_id().with("item"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                true,
                selected,
                format!("{label} · {size}"),
            )
        });
        if resp.clicked() {
            self.action = Some(if list == List::TopFiles {
                Action::Reveal(id)
            } else {
                Action::Open(id)
            });
        }
        if resp.hovered() {
            self.hovered = Some(id);
        }
        let linked = self.active.is_some_and(|active| {
            active == id || self.browser.branch(self.analysis, active) == Some(id)
        });
        if selected || resp.hovered() || linked {
            ui.painter().rect_filled(
                area,
                5.0,
                if selected {
                    p.selection
                } else {
                    p.bg.lerp_to_gamma(color, 0.17)
                },
            );
        }
        theme::paint_focus(ui, &resp, 5);
        let mid = area.center().y;
        let name_y = if list == List::Ranking {
            mid - 6.0
        } else {
            mid
        };
        let file_icon = icons::file_icon(&label, node.kind == Kind::Folder);
        let mut start = area.left() + 3.0;
        if area.width() > 118.0 {
            let icon = Rect::from_center_size(pos2(start + 11.0, mid), Vec2::splat(21.0));
            if node.kind == Kind::Folder {
                super::folder_icon(ui, icon, color);
            } else {
                icons::paint(ui, icon, file_icon, color);
            }
            start += 28.0;
        }
        let mut end = area.right() - 3.0;
        if list == List::Column(folder) && node.kind == Kind::Folder && area.width() > 190.0 {
            super::chevron(ui, pos2(end - 6.0, mid), false, p.muted);
            end -= 17.0;
        }
        if list == List::Ranking && area.width() > 260.0 && node.coverage != Coverage::Unavailable {
            ui.painter().text(
                pos2(end, name_y),
                Align2::RIGHT_CENTER,
                map::percent(node.allocated, total),
                FontId::proportional(12.0),
                p.muted,
            );
            end -= 55.0;
        }
        let available = (end - start).max(0.0);
        let size_color = if node.issue.is_some() { p.peach } else { p.ink };
        let max_size_width = if show_bar { 115.0 } else { available * 0.52 };
        let mut job =
            egui::text::LayoutJob::simple_singleline(size, FontId::proportional(13.5), size_color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_size_width);
        let amount = ui.painter().layout_job(job);
        let size_width = amount.size().x;
        ui.painter().galley(
            pos2(end - size_width, name_y - amount.size().y * 0.5),
            amount,
            size_color,
        );
        let mut name_end = end - size_width - 6.0;
        if show_bar {
            let right = end - 121.0;
            name_end = right - track_width - 10.0;
            bar(
                ui,
                Rect::from_min_max(pos2(name_end + 10.0, mid - 3.0), pos2(right, mid + 3.0)),
                node.allocated,
                total,
                color,
                p.raised,
            );
        }
        label_at(
            ui,
            start,
            name_end,
            name_y,
            label,
            13.5,
            if selected { p.blue } else { p.ink },
        );
        if list == List::Ranking {
            bar(
                ui,
                Rect::from_min_max(pos2(start, mid + 8.0), pos2(end, mid + 12.0)),
                node.allocated,
                total,
                color,
                p.raised,
            );
        }
        resp.on_hover_ui(|ui| {
            ui.label(node_detail(self.analysis, id));
        });
    }

    fn group_row(&mut self, ui: &mut Ui, area: Rect, entry: Entry) {
        let Entry::Group {
            kind,
            parent,
            bytes,
            count,
        } = entry
        else {
            return;
        };
        let title = match kind {
            Group::Hidden => text!("Скрытые объекты"),
            Group::Small => text!("Мелкие объекты"),
        };
        let label = format!(
            "{title} ({}) · {}",
            crate::i18n::display::integer(count),
            human_size(bytes)
        );
        let open = self.browser.groups.contains(&(parent, kind));
        let resp = ui.interact(area, ui.scope_id().with("group"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, &label));
        if resp.hovered() {
            ui.painter().rect_filled(area, 5.0, self.palette.raised);
        }
        theme::paint_focus(ui, &resp, 4);
        super::chevron(
            ui,
            area.left_center() + vec2(10.0, 0.0),
            open,
            self.palette.muted,
        );
        label_at(
            ui,
            area.left() + 22.0,
            area.right(),
            area.center().y,
            label.clone(),
            12.5,
            self.palette.muted,
        );
        if resp.on_hover_text(label).clicked() {
            self.action = Some(Action::Toggle(entry))
        }
    }
}

pub(super) fn label_at(
    ui: &Ui,
    left: f32,
    right: f32,
    y: f32,
    text: String,
    size: f32,
    color: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text, FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
    let label = ui.painter().layout_job(job);
    ui.painter()
        .galley(pos2(left, y - label.size().y * 0.5), label, color);
}

fn bar(ui: &Ui, rect: Rect, bytes: u64, total: u64, fill: Color32, bg: Color32) {
    if !rect.is_positive() {
        return;
    }
    ui.painter().rect_filled(rect, 3.0, bg);
    if bytes > 0 {
        let width = rect.width() * (bytes as f32 / total.max(1) as f32).min(1.0);
        ui.painter()
            .rect_filled(rect.with_max_x(rect.left() + width.max(1.0)), 3.0, fill);
    }
}
