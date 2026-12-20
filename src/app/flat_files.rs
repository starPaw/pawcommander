//! A temporary recursive view in one pane. The other pane remains a live destination.
use super::{pane_view::workspace_border, workspace_card, PawCommander};
use crate::i18n::text;
use crate::icons::{self, Icon};
use crate::search::flat::{self, Listing, MAX_COPY};
use crate::search::panel::{ReadyAction, TabTarget};
use crate::shortcuts::{self, Command};
use crate::theme::{paint_focus, Palette};
use crate::vfs::Location;
use eframe::egui::{self, pos2, vec2, Align2, FontId, Key, Modifiers, Rect, Response, Ui};
use std::collections::BTreeSet;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use std::time::Duration;

#[derive(Default)]
pub(super) struct FlatFiles {
    view: Option<View>,
    worker: Option<Worker>,
}

struct View {
    target: TabTarget,
    files: Listing,
    selected: BTreeSet<usize>,
    by_name: bool,
    reverse: bool,
    // The selection stores file IDs. Navigation and ranges use visible rows.
    cursor: Option<usize>,
    anchor: Option<usize>,
    scroll_to: Option<usize>,
    error: Option<String>,
}

enum ResultData {
    Listing(Listing),
    Checked(ReadyAction),
}

struct Worker {
    cancelled: Arc<AtomicBool>,
    result: Receiver<Result<ResultData, String>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

enum Request {
    Refresh,
    Reveal,
    Preview,
    Copy(Location),
    Close,
    Cancel,
}

impl FlatFiles {
    pub(super) fn is_open(&self) -> bool {
        self.view.is_some()
    }

    pub(super) fn preview_position(&self, file: &Location) -> Option<usize> {
        let view = self.view.as_ref()?;
        if self.worker.is_some() || !view.target.location.same_backend(file) {
            return None;
        }
        let index = view
            .files
            .paths
            .binary_search_by(|path| path.as_path().cmp(file.path()))
            .ok()?;
        Some(view.position(index))
    }

    pub(super) fn preview_cursor(&self) -> Option<Location> {
        self.preview_file(self.view.as_ref()?.cursor?)
    }

    pub(super) fn preview_file(&self, position: usize) -> Option<Location> {
        let view = self.view.as_ref()?;
        (self.worker.is_none() && position < view.files.paths.len())
            .then(|| view.location(view.row_id(position)))
    }

    fn close(&mut self) {
        if let Some(worker) = &self.worker {
            worker.cancelled.store(true, Ordering::Relaxed);
        }
        // Keep the worker slot until an in-flight filesystem call returns.
        self.view = None;
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<ReadyAction> {
        let worker = self.worker.as_ref()?;
        let result = match worker.result.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(250));
                return None;
            }
            Err(TryRecvError::Disconnected) => {
                Err(text!("Чтение списка файлов прервалось.").into())
            }
            Ok(result) => result,
        };
        let cancelled = worker.cancelled.load(Ordering::Relaxed);
        self.worker = None;
        ctx.request_repaint();
        let view = self.view.as_mut()?;
        if cancelled {
            view.error = Some(text!("Отменено").into());
            return None;
        }
        match result {
            Ok(ResultData::Listing(files)) => {
                view.files = files;
                view.scroll_to = Some(0);
            }
            Ok(ResultData::Checked(action)) => return Some(action),
            Err(error) => view.error = Some(error),
        }
        None
    }
}

impl PawCommander {
    fn request_flat_files(&mut self, request: Request, ctx: &egui::Context) {
        ctx.request_repaint();
        if matches!(request, Request::Close) {
            self.flat_files.close();
            return;
        }
        if let Some(worker) = &self.flat_files.worker {
            if matches!(request, Request::Cancel) {
                worker.cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        let Some(view) = self.flat_files.view.as_mut() else {
            return;
        };
        let target = view.target.clone();
        let paths = match request {
            Request::Refresh => {
                view.files = Listing::default();
                view.clear_selection();
                None
            }
            Request::Preview => {
                if let Some(location) = view.single_location() {
                    self.open_result_preview(location, ctx);
                }
                return;
            }
            Request::Reveal | Request::Copy(_) => {
                if view.selected.is_empty() || view.selected.len() > MAX_COPY {
                    view.error =
                        Some(text!("Выберите от 1 до 1000 файлов для копирования.").into());
                    return;
                }
                Some(
                    view.selected
                        .iter()
                        .map(|&i| target.location.with_path(view.files.paths[i].clone()))
                        .collect(),
                )
            }
            Request::Close | Request::Cancel => return,
        };
        let destination = if let Request::Copy(folder) = request {
            Some(folder)
        } else {
            None
        };
        view.error = None;
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let (sender, result) = mpsc::channel();
        let wake = ctx.clone();
        let spawn = std::thread::Builder::new()
            .name("paw-flat-files".into())
            .spawn(move || {
                let stopped = || stop.load(Ordering::Relaxed);
                let result = if let Some(paths) = paths {
                    flat::check(target, paths, destination, &stopped).map(ResultData::Checked)
                } else {
                    flat::scan(&target.location, &stopped).map(ResultData::Listing)
                };
                let _ = sender.send(result);
                wake.request_repaint();
            });
        match spawn {
            Ok(_) => self.flat_files.worker = Some(Worker { cancelled, result }),
            Err(error) => {
                view.error = Some(crate::tr_format!(
                    "Could not start operation: {error}",
                    error = error
                ))
            }
        }
    }

    pub(super) fn flat_active(&self) -> bool {
        self.flat_files
            .view
            .as_ref()
            .is_some_and(|view| view.target.pane == self.active)
    }

    pub(super) fn flat_counts(&self) -> Option<(usize, usize)> {
        let view = self.flat_files.view.as_ref()?;
        (view.target.pane == self.active).then_some((view.files.paths.len(), view.selected.len()))
    }

    pub(super) fn refresh_flat_files(&mut self, ctx: &egui::Context) {
        self.request_flat_files(Request::Refresh, ctx);
    }

    pub(super) fn toggle_flat_files(&mut self, ctx: &egui::Context) {
        if self.flat_files.view.is_some() {
            self.flat_files.close();
            ctx.request_repaint();
            return;
        }
        if self.tab().path.is_archive() || self.conflict_open() {
            return;
        }
        if self.flat_files.worker.is_some() {
            self.notice = Some((text!("Дождитесь остановки чтения файлов.").into(), false));
            return;
        }
        let target = TabTarget {
            pane: self.active,
            tab: self.tab().id,
            location: self.tab().path.clone(),
        };
        if self.linked_navigation.is_some() {
            self.toggle_link_navigation();
        }
        // Ordinary file commands must never target a selection hidden behind this view.
        Self::restore_focus(ctx, None);
        let tab = self.tab_mut();
        tab.selected.clear();
        tab.cursor = None;
        tab.anchor = None;
        tab.rendered_rows.clear();
        self.flat_files.view = Some(View {
            target,
            files: Listing::default(),
            selected: BTreeSet::new(),
            by_name: true,
            reverse: false,
            cursor: None,
            anchor: None,
            scroll_to: None,
            error: None,
        });
        self.request_flat_files(Request::Refresh, ctx);
    }

    pub(super) fn flat_keyboard(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.flat_files.close();
            ctx.request_repaint();
            return;
        }
        let Some(view) = self.flat_files.view.as_mut() else {
            return;
        };
        let idle = self.flat_files.worker.is_none();
        let list_focused = ctx.memory(|m| m.focused()).is_none_or(|id| {
            view.cursor
                .is_some_and(|row| id == view.row_widget_id(view.row_id(row)))
        });
        let mut moved = false;
        let mut command = None;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } = *event
                else {
                    return true;
                };
                let chord = shortcuts::chord(key, modifiers);
                if list_focused
                    && matches!(chord.modifiers, Modifiers::NONE | Modifiers::SHIFT)
                    && matches!(key, Key::ArrowUp | Key::ArrowDown)
                {
                    if idle && command.is_none() {
                        view.move_cursor(key == Key::ArrowDown, modifiers.shift);
                        moved = true;
                    }
                    return false;
                }
                let candidate = self.settings.shortcuts.command(chord);
                if list_focused && matches!(candidate, Some(Command::Open | Command::QuickLook)) {
                    if idle && !repeat && view.selected.len() == 1 {
                        command = candidate;
                    }
                    return false;
                }
                if repeat {
                    return true;
                }
                if matches!(
                    candidate,
                    Some(
                        Command::FlatFiles
                            | Command::Palette
                            | Command::Settings
                            | Command::OtherPane
                            | Command::Refresh
                            | Command::CopyToPane
                    )
                ) {
                    command = candidate;
                    return false;
                }
                true
            });
        });
        if moved {
            Self::restore_focus(ctx, None);
            ctx.request_repaint();
        }
        match command {
            Some(Command::Refresh) => self.request_flat_files(Request::Refresh, ctx),
            Some(Command::Open) => self.request_flat_files(Request::Reveal, ctx),
            Some(Command::QuickLook) => self.request_flat_files(Request::Preview, ctx),
            Some(Command::CopyToPane) => {
                if let Some(destination) = self.flat_destination(self.active) {
                    self.request_flat_files(Request::Copy(destination), ctx);
                }
            }
            Some(command) => self.run_shortcut(command, ctx),
            None => {}
        }
    }

    fn flat_destination(&self, source: usize) -> Option<Location> {
        self.settings
            .split
            .then(|| self.panes[1 - source].tab().path.clone())
            .filter(|path| !path.is_archive())
    }

    pub(super) fn show_flat_files(&mut self, pane: usize, ui: &mut egui::Ui) -> bool {
        if self
            .flat_files
            .view
            .as_ref()
            .is_none_or(|view| view.target.pane != pane)
        {
            return false;
        }
        let ctx = ui.ctx().clone();
        let enabled = !self.keyboard_blocked(&ctx);
        let destination = self.flat_destination(pane);
        let worker = self.flat_files.worker.as_ref();
        let view = self.flat_files.view.as_mut().expect("visible view");
        let colors = Palette::from_ctx(&ctx);
        let mut card = workspace_card(colors).inner_margin(egui::Margin::symmetric(10, 7));
        if self.active == pane {
            card = card.stroke(egui::Stroke::new(
                1.5,
                workspace_border(colors).lerp_to_gamma(colors.blue, 0.82),
            ));
        }
        let mut request = None;
        let response = card.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
            ui.add_enabled_ui(enabled, |ui| {
                request = view.show(ui, destination, worker, &self.settings.shortcuts);
            });
        });
        if request.is_some()
            || (enabled
                && ctx.input(|i| i.pointer.any_pressed())
                && ui.rect_contains_pointer(response.response.rect))
        {
            self.active = pane;
        }
        if let Some(request) = request {
            self.request_flat_files(request, &ctx);
        }
        true
    }

    pub(super) fn poll_flat_files(&mut self, ctx: &egui::Context) {
        if let Some(view) = &self.flat_files.view {
            let target = &view.target;
            let tab = self.panes[target.pane].tab();
            if tab.id != target.tab
                || tab.path != target.location
                || (!self.settings.split && target.pane != 0)
            {
                self.flat_files.close();
                ctx.request_repaint();
            }
        }
        let Some(action) = self.flat_files.poll(ctx) else {
            return;
        };
        if self.keyboard_blocked(ctx) {
            if let Some(view) = self.flat_files.view.as_mut() {
                view.error =
                    Some(text!("Закройте открытое окно или меню и повторите действие.").into());
            }
            return;
        }
        if let ReadyAction::Reveal { target, .. } = &action {
            self.active = target.pane;
            self.flat_files.close();
        }
        self.dispatch_search_result(action, ctx);
    }
}

impl View {
    fn row_id(&self, row: usize) -> usize {
        let index = if self.reverse {
            self.files.paths.len() - 1 - row
        } else {
            row
        };
        if self.by_name {
            self.files.by_name[index]
        } else {
            index
        }
    }

    fn position(&self, index: usize) -> usize {
        let row = if self.by_name {
            // The worker sorts by filename with the path index as the tie-breaker.
            let key = |id: usize| (self.files.paths[id].file_name(), id);
            self.files
                .by_name
                .binary_search_by_key(&key(index), |&id| key(id))
                .expect("every flat file has a name index")
        } else {
            index
        };
        if self.reverse {
            self.files.paths.len() - 1 - row
        } else {
            row
        }
    }

    fn location(&self, index: usize) -> Location {
        self.target
            .location
            .with_path(self.files.paths[index].clone())
    }

    fn single_location(&self) -> Option<Location> {
        (self.selected.len() == 1).then(|| self.location(*self.selected.first().unwrap()))
    }

    fn row_widget_id(&self, index: usize) -> egui::Id {
        egui::Id::unique(("flat_file_row", self.target.tab, index))
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
        self.scroll_to = None;
        self.error = None;
    }

    fn select(&mut self, row: usize, extend: bool, toggle: bool) {
        let index = self.row_id(row);
        if extend {
            let anchor = *self.anchor.get_or_insert(row);
            self.selected.clear();
            for position in anchor.min(row)..=anchor.max(row) {
                let id = self.row_id(position);
                self.selected.insert(id);
            }
        } else {
            self.anchor = Some(row);
            if !toggle {
                self.selected.clear();
            }
            if !self.selected.insert(index) {
                self.selected.remove(&index);
            }
        }
        self.cursor = Some(row);
        self.error = None;
    }

    fn move_cursor(&mut self, down: bool, extend: bool) {
        let Some(last) = self.files.paths.len().checked_sub(1) else {
            return;
        };
        let row = match (self.cursor, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(current), true) => (current + 1).min(last),
            (Some(current), false) => current.saturating_sub(1),
        };
        self.select(row, extend, false);
        self.scroll_to = Some(row);
    }

    fn sort(&mut self, by_name: bool) {
        let index = self.cursor.map(|row| self.row_id(row));
        self.reverse = self.by_name == by_name && !self.reverse;
        self.by_name = by_name;
        self.cursor = index.map(|id| self.position(id));
        self.anchor = self.cursor;
        self.scroll_to = Some(self.cursor.unwrap_or(0));
    }

    fn header(&self, ui: &mut Ui, worker: Option<&Worker>) -> Option<Request> {
        let mut request = None;
        let colors = Palette::from_ctx(ui.ctx());
        let root = one_line(&self.target.location.display());
        let title = Command::FlatFiles.label();
        let count = crate::i18n::display::integer(self.files.paths.len());
        let selected = crate::i18n::display::integer(self.selected.len());
        let summary = crate::tr_format!("{} items  ·  Selected: {}", count, selected);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), icons::COMPACT_SIZE),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if icons::compact_button(ui, Icon::Close, text!("Закрыть"), false).clicked()
                {
                    request = Some(Request::Close);
                }
                if let Some(worker) = worker {
                    let running = !worker.cancelled.load(Ordering::Relaxed);
                    if ui
                        .add_enabled(running, egui::Button::new(text!("Остановить")).small())
                        .clicked()
                    {
                        request = Some(Request::Cancel);
                    }
                    ui.spinner();
                } else if icons::compact_button(ui, Icon::Refresh, text!("Обновить"), false)
                    .clicked()
                {
                    request = Some(Request::Refresh);
                }
                if ui.available_width() > 350.0 {
                    ui.label(egui::RichText::new(&summary).size(12.).color(colors.muted));
                } else if ui.available_width() > 95.0 {
                    ui.small(format!("{selected} / {count}"))
                        .on_hover_text(&summary);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.available_width() > 130.0 {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(18., 18.), egui::Sense::hover());
                        icons::paint(ui, rect, Icon::List, colors.teal);
                    }
                    ui.add(egui::Label::new(egui::RichText::new(title).strong()).truncate())
                        .on_hover_text(format!("{title}\n{root}\n{summary}"));
                });
            },
        );
        if ui.available_height() >= 130. {
            let address = self
                .single_location()
                .map(|file| one_line(&file.display()))
                .unwrap_or(root);
            ui.add(
                egui::Label::new(egui::RichText::new(&address).size(12.).color(colors.muted))
                    .truncate(),
            )
            .on_hover_text(address);
        }
        request
    }

    fn actions(
        &mut self,
        ui: &mut Ui,
        destination: Option<Location>,
        idle: bool,
        shortcuts: &shortcuts::Shortcuts,
    ) -> Option<Request> {
        let mut request = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.spacing_mut().button_padding = vec2(7., 4.);
            ui.spacing_mut().interact_size.x = 28.;
            let width = ui.available_width();
            let single = idle && self.selected.len() == 1;
            let reveal = text!("Показать в папке");
            if action_button(ui, Icon::Folder, reveal, single, width >= 440.)
                .on_hover_text(shortcuts.hint(ui.ctx(), Command::Open, reveal))
                .clicked()
            {
                request = Some(Request::Reveal);
            }
            let preview = text!("Быстрый просмотр");
            if action_button(ui, Icon::Info, preview, single, width >= 440.)
                .on_hover_text(shortcuts.hint(ui.ctx(), Command::QuickLook, preview))
                .clicked()
            {
                request = Some(Request::Preview);
            }
            let copy = text!("Копировать в соседнюю панель");
            let can_copy =
                idle && destination.is_some() && (1..=MAX_COPY).contains(&self.selected.len());
            let response = action_button(ui, Icon::Copy, copy, can_copy, width >= 685.);
            if let Some(folder) = destination {
                let hint = crate::tr_format!("Destination: {}", folder.display());
                if response.on_hover_text(format!("{copy}\n{hint}")).clicked() {
                    request = Some(Request::Copy(folder));
                }
            }
            let clear = text!("Снять выделение");
            if action_button(
                ui,
                Icon::Close,
                clear,
                idle && !self.selected.is_empty(),
                width >= 780.,
            )
            .on_hover_text(clear)
            .clicked()
            {
                self.clear_selection();
            }
        });
        request
    }

    fn sort_header(&mut self, ui: &mut Ui) {
        let colors = Palette::from_ctx(ui.ctx());
        let (header, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 25.), egui::Sense::hover());
        let band = header.expand2(vec2(10., 0.));
        ui.painter()
            .rect_filled(band, 0, colors.bg.lerp_to_gamma(colors.surface, 0.75));
        for y in [band.top(), band.bottom()] {
            ui.painter().hline(
                band.x_range(),
                y,
                egui::Stroke::new(1., workspace_border(colors)),
            );
        }
        let split = header.left() + header.width() * 0.53;
        for (name, label) in [(true, text!("Имя")), (false, text!("Полный путь"))] {
            let mut cell = header;
            if name {
                cell.max.x = split;
            } else {
                cell.min.x = split;
            }
            let response = ui.interact(
                cell,
                ui.scope_id().with(("flat_sort", name)),
                egui::Sense::click(),
            );
            let active = name == self.by_name;
            let hint = crate::tr_format!("Sort: {label}", label = label);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &hint)
            });
            let color = if active {
                colors.blue
            } else if response.hovered() {
                colors.ink
            } else {
                colors.muted
            };
            let painter = ui.painter().with_clip_rect(cell);
            let start = if name && header.width() >= 310. {
                35.
            } else {
                6.
            };
            let title = painter.text(
                cell.left_center() + vec2(start, 0.),
                Align2::LEFT_CENTER,
                if name { label } else { text!("Папка") },
                FontId::proportional(13.),
                color,
            );
            if active {
                let icon = if self.reverse {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronUp
                };
                icons::paint_on(
                    &painter,
                    Rect::from_center_size(title.right_center() + vec2(11., 0.), vec2(13., 13.)),
                    icon,
                    color,
                    ui.visuals().dark_mode,
                );
                ui.ctx().accesskit_node_builder(response.id, |node| {
                    node.set_sort_direction(if self.reverse {
                        egui::accesskit::SortDirection::Descending
                    } else {
                        egui::accesskit::SortDirection::Ascending
                    });
                });
            }
            paint_focus(ui, &response, 4);
            if response.on_hover_text(hint).clicked() {
                self.sort(name);
            }
        }
    }

    fn row(&self, ui: &mut Ui, rect: Rect, index: usize, stacked: bool) -> Response {
        let location = self.location(index);
        let full = one_line(&location.display());
        let name = one_line(&location.name());
        let folder = relative_folder(location.path(), self.target.location.path());
        let selected = self.selected.contains(&index);
        let response = ui.interact(rect, self.row_widget_id(index), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &full)
        });
        let colors = Palette::from_ctx(ui.ctx());
        let painter = ui.painter().with_clip_rect(rect);
        if selected {
            painter.rect_filled(rect, 7, colors.selection);
            painter.rect_filled(
                Rect::from_min_size(rect.min + vec2(0., 4.), vec2(3., rect.height() - 8.)),
                2,
                colors.blue,
            );
        } else if response.hovered() {
            painter.rect_filled(rect, 7, colors.raised);
        }
        let icon = icons::file_icon(&name, false);
        icons::paint_on(
            &painter,
            Rect::from_center_size(rect.left_center() + vec2(18., 0.), vec2(18., 18.)),
            icon,
            icons::tint(icon, colors),
            ui.visuals().dark_mode,
        );
        let left = rect.left() + 35.;
        let right = rect.right() - 8.;
        let folder_x = if stacked {
            left
        } else {
            rect.left() + rect.width() * 0.53 + 6.
        };
        let name_end = if stacked { right } else { folder_x - 12. };
        let y = if stacked {
            rect.top() + 13.
        } else {
            rect.center().y
        };
        let mut job = egui::text::LayoutJob::simple(
            name,
            FontId::proportional(14.),
            if selected { colors.blue } else { colors.ink },
            (name_end - left).max(0.),
        );
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        painter.galley(pos2(left, y - galley.size().y * 0.5), galley, colors.ink);
        if right > folder_x {
            let font = FontId::proportional(12.);
            let galley = painter.layout_no_wrap(folder, font, colors.muted);
            let y = if stacked { rect.bottom() - 11. } else { y };
            let clip = Rect::from_min_max(pos2(folder_x, rect.top()), rect.max);
            painter.with_clip_rect(clip).galley(
                pos2(
                    folder_x.min(right - galley.size().x),
                    y - galley.size().y * 0.5,
                ),
                galley,
                colors.muted,
            );
        }
        paint_focus(ui, &response, 6);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        response.on_hover_text(full)
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        destination: Option<Location>,
        worker: Option<&Worker>,
        shortcuts: &shortcuts::Shortcuts,
    ) -> Option<Request> {
        let idle = worker.is_none();
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.spacing_mut().interact_size.y = 24.0;
        let mut request = self.header(ui, worker);
        request = request.or(self.actions(ui, destination, idle, shortcuts));
        if !self.files.warning.is_empty() {
            let label = format!("{} · {}", text!("Неполный список"), self.files.warning);
            ui.add(
                egui::Label::new(egui::RichText::new(&label).color(ui.visuals().warn_fg_color))
                    .truncate(),
            )
            .on_hover_text(label);
        }
        let error = if self.selected.len() > MAX_COPY {
            Some(text!("Выберите от 1 до 1000 файлов для копирования."))
        } else {
            self.error.as_deref()
        };
        if let Some(error) = error {
            ui.add(
                egui::Label::new(egui::RichText::new(error).color(ui.visuals().error_fg_color))
                    .truncate(),
            )
            .on_hover_text(error);
        }
        self.sort_header(ui);
        if self.files.paths.is_empty() {
            if !idle {
                ui.weak(text!("Чтение вложенных папок…"));
            } else if self.error.is_none() && self.files.warning.is_empty() {
                ui.weak(text!("Ничего не найдено"));
            }
            return request;
        }
        let stacked = ui.available_width() < 310.;
        let height = if stacked { 43. } else { 30. };
        ui.add_enabled_ui(idle, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("flat_files", self.target.tab))
                .auto_shrink([false, false])
                .min_scrolled_height(0.)
                .show_rows(ui, height, self.files.paths.len(), |ui, rows| {
                    if let Some(row) = self.scroll_to.take() {
                        // Only visible rows are laid out. Scroll to the requested virtual row
                        // even if it is well outside the previous viewport.
                        let pitch = height + ui.spacing().item_spacing.y;
                        let offset = (row as f32 - rows.start as f32) * pitch;
                        let target = Rect::from_min_size(
                            ui.max_rect().min + vec2(0., offset),
                            vec2(ui.available_width(), height),
                        );
                        ui.scroll_to_rect(target, None);
                    }
                    for row in rows {
                        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
                        let response = self.row(ui, rect, self.row_id(row), stacked);
                        if response.double_clicked() {
                            self.select(row, false, false);
                            request = Some(Request::Reveal);
                        } else if response.clicked() {
                            self.select(row, ui.input(|input| input.modifiers.shift), true);
                            ui.ctx().request_repaint();
                        }
                    }
                });
        });
        request
    }
}

fn one_line(value: &str) -> String {
    value
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn relative_folder(path: &std::path::Path, root: &std::path::Path) -> String {
    let parent = path.parent().unwrap_or(root);
    let relative = parent.strip_prefix(root).unwrap_or(parent);
    if relative.as_os_str().is_empty() {
        "./".into()
    } else {
        one_line(&relative.to_string_lossy())
    }
}

fn action_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, with_text: bool) -> Response {
    let colors = Palette::from_ctx(ui.ctx());
    let icon = egui::Atom::paint(vec2(17., 17.), move |ui, args| {
        icons::paint(ui, args.rect, icon, icons::tint(icon, colors));
    });
    let button = if with_text {
        egui::Button::new((icon, label))
    } else {
        egui::Button::new(icon)
    };
    let response = ui.add_enabled(enabled, button.truncate().min_size(vec2(28., 28.)));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    paint_focus(ui, &response, 6);
    response.on_disabled_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt;
    use std::path::Path;

    fn view(root: &Path) -> View {
        View {
            target: TabTarget {
                pane: 0,
                tab: 1,
                location: root.to_owned().into(),
            },
            files: Listing {
                paths: ["a/c.txt", "b/a.txt", "c/a.txt"]
                    .map(|p| root.join(p))
                    .into(),
                by_name: vec![1, 2, 0],
                warning: String::new(),
            },
            selected: BTreeSet::new(),
            by_name: true,
            reverse: false,
            cursor: None,
            anchor: None,
            scroll_to: None,
            error: None,
        }
    }

    #[test]
    fn flat_files_keep_ranges_and_preview_order_through_both_sorts() {
        let root = Path::new("/files");
        let mut view = view(root);
        assert_eq!(relative_folder(&view.files.paths[1], root), "b");
        assert_eq!(relative_folder(&root.join("top.txt"), root), "./");
        view.move_cursor(true, false);
        view.move_cursor(true, true);
        assert_eq!(view.selected, BTreeSet::from([1, 2]));
        assert!(view.single_location().is_none());
        let mut flat = FlatFiles {
            view: Some(view),
            worker: None,
        };
        for by_name in [true, false, false, true] {
            let view = flat.view.as_mut().unwrap();
            view.sort(by_name);
            assert_eq!(view.row_id(view.cursor.unwrap()), 2);
            assert_eq!(view.selected, BTreeSet::from([1, 2]));
            for row in 0..3 {
                let file = flat.preview_file(row).unwrap();
                assert_eq!(flat.preview_position(&file), Some(row));
            }
            assert!(flat.preview_file(3).is_none());
            assert!(flat
                .preview_position(&root.join("missing").into())
                .is_none());
        }
    }

    #[test]
    fn flat_files_keyboard_scrolls_and_previews_only_one_idle_selection() {
        let root = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
        let mut view = view(root.path());
        view.files.paths = (0..80)
            .map(|id| root.path().join(format!("f-{id:03}.txt")))
            .collect();
        view.files.by_name = (0..80).collect();
        app.flat_files.view = Some(view);
        let mut time = 0.;
        let mut frame = |app: &mut PawCommander, key: Option<(Key, Modifiers)>| {
            time += 1.;
            let events = key
                .map(|(key, modifiers)| {
                    [true, false]
                        .map(|pressed| egui::Event::Key {
                            key,
                            modifiers,
                            pressed,
                            physical_key: None,
                            repeat: false,
                        })
                        .to_vec()
                })
                .unwrap_or_default();
            ctx.run_test_ui(egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(258., 305.))),
                events,
                ..Default::default()
            }, |ui| {
                let _ = app.keyboard(&ctx);
                egui::CentralPanel::default().show(ui, |ui| {
                    assert!(app.show_flat_files(0, ui));
                });
            }).shapes.into_iter().any(|s| {
                matches!(s.shape, egui::Shape::Text(t) if t.galley.text() == "f-079.txt" && s.clip_rect.contains(t.pos))
            })
        };
        assert!(!frame(&mut app, None));
        frame(&mut app, Some((Key::ArrowUp, Modifiers::NONE)));
        frame(&mut app, None);
        assert!(frame(&mut app, None));
        assert_eq!(app.flat_counts(), Some((80, 1)));
        frame(&mut app, Some((Key::ArrowUp, Modifiers::SHIFT)));
        frame(&mut app, Some((Key::Space, Modifiers::NONE)));
        assert_eq!(app.flat_counts(), Some((80, 2)));
        assert!(app.quick_look.is_none());
        frame(&mut app, Some((Key::ArrowDown, Modifiers::NONE)));
        let (_tx, result) = mpsc::channel();
        app.flat_files.worker = Some(Worker {
            cancelled: Arc::new(AtomicBool::new(false)),
            result,
        });
        frame(&mut app, Some((Key::Space, Modifiers::NONE)));
        assert!(app.quick_look.is_none());
        app.flat_files.worker = None;
        frame(&mut app, Some((Key::Space, Modifiers::NONE)));
        assert!(app.quick_look.is_some());
        assert_eq!(app.flat_counts(), Some((80, 1)));
    }
}
