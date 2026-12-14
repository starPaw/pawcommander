//! A temporary recursive view in one pane. The other pane remains a live destination.
use super::{workspace_card, PawCommander};
use crate::i18n::text;
use crate::search::flat::{self, Listing, MAX_COPY};
use crate::search::panel::{ReadyAction, TabTarget};
use crate::shortcuts::{self, Command};
use crate::theme::Palette;
use crate::vfs::Location;
use eframe::egui;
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
    scroll_top: bool,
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
    Copy(Location),
    Close,
    Cancel,
}

impl FlatFiles {
    pub(super) fn is_open(&self) -> bool {
        self.view.is_some()
    }

    fn close(&mut self) {
        if let Some(worker) = &self.worker {
            worker.cancelled.store(true, Ordering::Relaxed);
        }
        // Keep the worker slot until an in-flight filesystem call returns.
        self.view = None;
    }

    fn start(&mut self, request: Request, ctx: &egui::Context) {
        ctx.request_repaint();
        if matches!(request, Request::Close) {
            self.close();
            return;
        }
        if let Some(worker) = &self.worker {
            if matches!(request, Request::Cancel) {
                worker.cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        let Some(view) = self.view.as_mut() else {
            return;
        };
        let target = view.target.clone();
        let paths = match request {
            Request::Refresh => {
                view.files = Listing::default();
                view.selected.clear();
                None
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
            Ok(_) => self.worker = Some(Worker { cancelled, result }),
            Err(error) => {
                view.error = Some(crate::tr_format!(
                    "Could not start operation: {error}",
                    error = error
                ))
            }
        }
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
                view.scroll_top = true;
            }
            Ok(ResultData::Checked(action)) => return Some(action),
            Err(error) => view.error = Some(error),
        }
        None
    }
}

impl PawCommander {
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
        self.flat_files.start(Request::Refresh, ctx);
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
            scroll_top: true,
            error: None,
        });
        self.flat_files.start(Request::Refresh, ctx);
    }

    pub(super) fn flat_keyboard(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.flat_files.close();
            ctx.request_repaint();
            return;
        }
        let mut command = None;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } = *event
                else {
                    return true;
                };
                let candidate = self
                    .settings
                    .shortcuts
                    .command(shortcuts::chord(key, modifiers));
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
        match command {
            Some(Command::Refresh) => self.flat_files.start(Request::Refresh, ctx),
            Some(Command::CopyToPane) => {
                if let Some(destination) = self.flat_destination(self.active) {
                    self.flat_files.start(Request::Copy(destination), ctx);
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
        let mut card = workspace_card(colors).inner_margin(8);
        if self.active == pane {
            card = card.stroke(egui::Stroke::new(1.5, colors.mauve));
        }
        let mut request = None;
        let response = card.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
            ui.add_enabled_ui(enabled, |ui| {
                request = view.show(ui, destination, worker);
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
            self.flat_files.start(request, &ctx);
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

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        destination: Option<Location>,
        worker: Option<&Worker>,
    ) -> Option<Request> {
        let mut request = None;
        let idle = worker.is_none();
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.spacing_mut().interact_size.y = 24.0;
        let compact = ui.available_width() < 460.0 || ui.available_height() < 310.0;
        ui.horizontal(|ui| {
            if ui.button(text!("Закрыть")).clicked() {
                request = Some(Request::Close);
            }
            ui.add(
                egui::Label::new(egui::RichText::new(Command::FlatFiles.label()).strong())
                    .truncate(),
            );
        });
        let root = self.target.location.display();
        ui.add(egui::Label::new(&root).truncate())
            .on_hover_text(&root);
        ui.horizontal_wrapped(|ui| {
            let action_label = |full: &'static str, short: &'static str| {
                if compact {
                    egui::RichText::new(short).monospace()
                } else {
                    egui::RichText::new(full)
                }
            };
            if let Some(worker) = worker {
                ui.spinner();
                if ui
                    .add_enabled(
                        !worker.cancelled.load(Ordering::Relaxed),
                        egui::Button::new(text!("Остановить")),
                    )
                    .clicked()
                {
                    request = Some(Request::Cancel);
                }
            } else if ui.button(text!("Обновить")).clicked() {
                request = Some(Request::Refresh);
            }
            let reveal = ui.add_enabled(
                idle && self.selected.len() == 1,
                egui::Button::new(action_label(text!("Показать в папке"), "↗")),
            );
            ui.ctx().accesskit_node_builder(reveal.id, |node| {
                node.set_label(text!("Показать в папке"));
            });
            if reveal.on_hover_text(text!("Показать в папке")).clicked() {
                request = Some(Request::Reveal);
            }
            let copy = ui.add_enabled(
                idle && destination.is_some()
                    && !self.selected.is_empty()
                    && self.selected.len() <= MAX_COPY,
                egui::Button::new(action_label(
                    text!("Копировать в соседнюю панель"),
                    if self.target.pane == 0 { "→" } else { "←" },
                )),
            );
            ui.ctx().accesskit_node_builder(copy.id, |node| {
                node.set_label(text!("Копировать в соседнюю панель"));
            });
            if let Some(folder) = destination {
                let label = crate::tr_format!("Destination: {}", folder.display());
                if copy
                    .on_hover_text(format!(
                        "{}\n{label}",
                        text!("Копировать в соседнюю панель")
                    ))
                    .clicked()
                {
                    request = Some(Request::Copy(folder));
                }
            }
            if ui
                .add_enabled(
                    idle && !self.selected.is_empty(),
                    egui::Button::new(text!("Очистить")),
                )
                .clicked()
            {
                self.selected.clear();
                self.error = None;
            }
        });
        ui.small(crate::tr_format!(
            "{} items  ·  Selected: {}",
            crate::i18n::display::integer(self.files.paths.len()),
            crate::i18n::display::integer(self.selected.len())
        ));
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
        let name_width = (ui.available_width() * 0.4).clamp(54.0, 320.0);
        ui.horizontal(|ui| {
            for (name, label) in [(true, text!("Имя")), (false, text!("Полный путь"))]
            {
                let title = if self.by_name == name {
                    format!("{label} {}", if self.reverse { "↓" } else { "↑" })
                } else {
                    label.to_owned()
                };
                let width = if name {
                    name_width
                } else {
                    ui.available_width()
                };
                if ui
                    .add_sized(
                        [width, 22.0],
                        egui::Button::new(egui::RichText::new(title).monospace()).truncate(),
                    )
                    .clicked()
                {
                    self.reverse = self.by_name == name && !self.reverse;
                    self.by_name = name;
                    self.scroll_top = true;
                }
            }
        });
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("flat_files", self.target.tab))
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll_top) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        ui.add_enabled_ui(idle, |ui| {
            scroll.show_rows(ui, 28.0, self.files.paths.len(), |ui, rows| {
                for row in rows {
                    let index = self.row_id(row);
                    let location = self
                        .target
                        .location
                        .with_path(self.files.paths[index].clone());
                    let single_line = |value: String| {
                        value
                            .replace('\n', "\\n")
                            .replace('\r', "\\r")
                            .replace('\t', "\\t")
                    };
                    let label = single_line(location.name());
                    let path = single_line(location.display());
                    let selected = self.selected.contains(&index);
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            let name = ui
                                .add_sized(
                                    [name_width, 28.0],
                                    egui::Button::selectable(selected, &label).truncate(),
                                )
                                .on_hover_text(&path);
                            let full = ui
                                .add_sized(
                                    [ui.available_width(), 28.0],
                                    egui::Button::selectable(selected, &path).truncate(),
                                )
                                .on_hover_text(&path);
                            if name.double_clicked() || full.double_clicked() {
                                self.selected.clear();
                                self.selected.insert(index);
                                request = Some(Request::Reveal);
                            } else if name.clicked() || full.clicked() {
                                if !self.selected.remove(&index) {
                                    self.selected.insert(index);
                                }
                                self.error = None;
                            }
                        });
                    });
                }
            });
        });
        request
    }
}
