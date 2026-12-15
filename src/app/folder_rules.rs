mod editor;

use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse},
    monitor::{Mode, Monitor},
    PawCommander,
};
use crate::{
    i18n::{
        display::{integer, macos_path},
        text,
    },
    operations::TransferError,
    vfs::{
        folder_rules::{self, Destination, Plan, Preview, Profile, Root, MAX_PROFILES},
        Location,
    },
};
use eframe::egui;
use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

#[derive(Default, PartialEq, Eq)]
enum Page {
    #[default]
    Edit,
    Preview,
    Journal,
}

struct Receipt {
    moved: Vec<Location>,
    summary: String,
}

pub(super) struct FolderRules {
    pub(super) saved: Vec<Profile>,
    draft: Option<Profile>,
    editor: usize,
    page: Page,
    current: Option<PathBuf>,
    anchor: Option<Root>,
    monitor: Monitor<Preview>,
    preview: Option<Preview>,
    selected: BTreeSet<usize>,
    reviewing: bool,
    pending: Option<mpsc::Receiver<Receipt>>,
    journal: VecDeque<String>,
    message: Option<(String, bool)>,
}

impl FolderRules {
    pub(super) fn working(&self) -> bool {
        self.monitor.busy() || self.pending.is_some()
    }

    pub(super) fn restore(mut saved: Vec<Profile>) -> Self {
        saved.truncate(MAX_PROFILES);
        saved.retain(|p| p.validate().is_ok());
        Self {
            saved,
            draft: None,
            editor: 0,
            page: Page::Edit,
            current: None,
            anchor: None,
            monitor: Monitor::new(Duration::from_secs(5)),
            preview: None,
            selected: BTreeSet::new(),
            reviewing: false,
            pending: None,
            journal: VecDeque::new(),
            message: None,
        }
    }

    pub(super) fn caption(&self) -> String {
        let title = text!("Правила папок");
        match self.monitor.mode() {
            Mode::Off => title.into(),
            Mode::Watching => format!("{title} · {}", integer(self.selected.len())),
            Mode::Paused => format!("{title} · II"),
        }
    }

    fn note(&mut self, what: impl Into<String>, error: bool) {
        let what = what.into();
        let path = self
            .draft
            .as_ref()
            .map(|d| macos_path(&d.path))
            .unwrap_or_default();
        self.journal.push_front(format!(
            "{} · {what} · {path}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        ));
        self.journal.truncate(100);
        self.message = Some((what, error));
    }

    fn reset_preview(&mut self) {
        self.preview = None;
        self.selected.clear();
        self.reviewing = false;
        self.message = None;
    }

    fn choose(&mut self, path: PathBuf) {
        self.reset_preview();
        self.anchor = None;
        self.editor = 0;
        self.page = Page::Edit;
        self.draft = Some(
            self.saved
                .iter()
                .find(|p| p.path == path)
                .cloned()
                .unwrap_or(Profile {
                    path,
                    rules: Vec::new(),
                }),
        );
    }

    fn save(&mut self) {
        let Some(profile) = self.draft.clone() else {
            return;
        };
        if let Err(error) = profile.validate() {
            return self.note(crate::i18n::file_error(&error), true);
        }
        self.saved.retain(|other| other.path != profile.path);
        if self.saved.len() >= MAX_PROFILES {
            return self.note(
                text!("Уже сохранены правила для 32 папок. Удалите один набор."),
                true,
            );
        }
        self.saved.push(profile);
        self.note(text!("Правила сохранены для этой папки."), false);
    }

    fn failed(&mut self, error: TransferError) {
        if self.monitor.mode() == Mode::Watching {
            self.monitor.set(Mode::Paused)
        }
        self.reset_preview();
        self.note(crate::i18n::file_error(&error), true);
    }

    fn launch(&mut self, ctx: &egui::Context) {
        let Some(profile) = self.draft.clone() else {
            return;
        };
        let expected = self.anchor;
        if let Err(error) = self.monitor.launch(ctx, move |cancel| {
            folder_rules::preview(profile, expected, cancel)
        }) {
            self.failed(error)
        }
    }

    fn observe(&mut self, mode: Mode) {
        self.monitor.set(mode);
        match mode {
            Mode::Off => self.note(text!("Наблюдение выключено."), false),
            Mode::Paused => self.note(text!("Наблюдение на паузе."), false),
            Mode::Watching => {
                self.page = Page::Preview;
                self.note(
                    text!("Наблюдение включено. Перемещения требуют подтверждения."),
                    false,
                );
            }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) -> Vec<Location> {
        if let Some(result) = self.monitor.poll() {
            match result {
                Err(error) => self.failed(error),
                Ok(plan) => {
                    self.anchor = Some(plan.root);
                    if self.preview.as_ref() != Some(&plan) {
                        self.selected = plan
                            .rows
                            .iter()
                            .enumerate()
                            .filter_map(|(i, row)| row.allowed().then_some(i))
                            .collect();
                        self.note(counts(&plan), false);
                        self.preview = Some(plan);
                    }
                }
            }
        }
        if self.monitor.busy() {
            ctx.request_repaint_after(Duration::from_millis(330));
        }
        if self.monitor.due(ctx) {
            self.launch(ctx)
        }
        let Some(rx) = &self.pending else {
            return Vec::new();
        };
        match rx.try_recv() {
            Ok(receipt) => {
                self.pending = None;
                self.note(receipt.summary, false);
                receipt.moved
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                self.note(
                    text!("Задание снято с очереди или прервано. Проверьте историю."),
                    true,
                );
                Vec::new()
            }
            Err(mpsc::TryRecvError::Empty) => Vec::new(),
        }
    }

    fn root_controls(&mut self, ui: &mut egui::Ui, free: bool) {
        let path = self.current.clone();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    free && path.is_some(),
                    egui::Button::new(text!("Выбрать текущую папку")),
                )
                .clicked()
                && let Some(path) = &path
            {
                self.choose(path.clone())
            }
            if let Some(path) = path {
                path_label(ui, &path);
            } else {
                ui.label(text!("Выберите локальную папку в активной панели."));
            }
        });
        if let Some(profile) = &self.draft {
            ui.horizontal_wrapped(|ui| {
                ui.strong(text!("Папка разбора"));
                path_label(ui, &profile.path);
            });
        }
    }

    fn editing(&mut self, ui: &mut egui::Ui, free: bool) {
        ui.label(text!("Только файлы в выбранной папке. Ссылки, скрытые файлы, незавершённые загрузки и вложенные папки пропускаются."));
        if let Some(draft) = &mut self.draft {
            let before = draft.rules.clone();
            ui.add_enabled_ui(free, |ui| {
                editor::edit(ui, &mut draft.rules, &mut self.editor)
            });
            if before != draft.rules {
                self.reset_preview();
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(free, egui::Button::new(text!("Сохранить правила")))
                    .clicked()
                {
                    self.save();
                }
                ui.label(text!(
                    "Сохраняются путь и условия. Наблюдение запускается вручную."
                ));
            });
        }
        if !self.saved.is_empty() {
            ui.separator();
            ui.strong(text!("Сохранённые наборы"));
            let mut forget = None;
            for (i, p) in self.saved.iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(free, egui::Button::new(text!("Забыть правила")))
                            .clicked()
                        {
                            forget = Some(i)
                        }
                        path_label(ui, &p.path);
                    });
                });
            }
            if let Some(i) = forget {
                self.saved.remove(i);
                self.note(text!("Сохранённый набор удалён. Файлы не изменены."), false);
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, free: bool) {
        let mode = self.monitor.mode();
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.page, Page::Edit, text!("Условия"));
            ui.selectable_value(&mut self.page, Page::Preview, text!("План разбора"));
            ui.selectable_value(&mut self.page, Page::Journal, text!("Журнал сеанса"));
        });
        ui.horizontal_wrapped(|ui| {
            let configured = self.draft.as_ref().is_some_and(|p| !p.rules.is_empty());
            if ui
                .add_enabled(free && configured, egui::Button::new(text!("Предпросмотр")))
                .clicked()
            {
                self.reset_preview();
                self.page = Page::Preview;
                self.launch(ui.ctx());
            }
            match mode {
                Mode::Off => {
                    if self.monitor.busy() {
                        if ui.button(text!("Остановить")).clicked() {
                            self.monitor.set(Mode::Off)
                        }
                    } else if ui
                        .add_enabled(
                            free && configured,
                            egui::Button::new(text!("Начать наблюдение")),
                        )
                        .clicked()
                    {
                        self.observe(Mode::Watching);
                    }
                }
                Mode::Watching => {
                    if ui.button(text!("Пауза")).clicked() {
                        self.observe(Mode::Paused)
                    }
                    ui.label(text!("Проверка каждые 5 секунд, пока приложение открыто."));
                }
                Mode::Paused => {
                    if ui
                        .add_enabled(
                            !self.monitor.busy() && self.pending.is_none(),
                            egui::Button::new(text!("Продолжить наблюдение")),
                        )
                        .clicked()
                    {
                        self.observe(Mode::Watching);
                    }
                    ui.strong(text!("Наблюдение на паузе."));
                }
            }
            if mode != Mode::Off && ui.button(text!("Остановить наблюдение")).clicked()
            {
                self.observe(Mode::Off)
            }
            if self.monitor.busy() {
                ui.spinner();
            }
        });
    }

    fn preview_rows(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(plan) = &self.preview else {
            if !self.monitor.busy() {
                ui.label(text!("Задайте условия и запустите предпросмотр."));
            }
            return;
        };
        let editable =
            !self.reviewing && self.monitor.mode() != Mode::Watching && !self.monitor.busy();
        ui.label(format!(
            "{} · {} {}",
            counts(plan),
            text!("Выбрано"),
            integer(self.selected.len())
        ));
        if !self.reviewing {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(editable, egui::Button::new(text!("Выбрать доступные")))
                    .clicked()
                {
                    self.selected = plan
                        .rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, row)| row.allowed().then_some(i))
                        .collect();
                }
                if ui
                    .add_enabled(editable, egui::Button::new(text!("Снять выделение")))
                    .clicked()
                {
                    self.selected.clear()
                }
                if self.monitor.mode() == Mode::Watching {
                    ui.label(text!("Для выбора файлов поставьте наблюдение на паузу."));
                }
            });
        }
        let visible: Vec<_> = plan
            .rows
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.reviewing || self.selected.contains(index))
            .collect();
        let row_height = 2.0
            * ui.text_style_height(&egui::TextStyle::Body)
                .max(ui.spacing().interact_size.y)
            + 6.0;
        egui::ScrollArea::vertical()
            .id_salt(("rules-preview", self.reviewing))
            .max_height(height)
            .show_rows(ui, row_height, visible.len(), |ui, range| {
                for &(i, row) in &visible[range] {
                    ui.push_id(i, |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        let name = macos_path(Path::new(&row.name));
                        let target = macos_path(&Path::new(&row.folder).join(&row.name));
                        let route = format!("{name} -> {target}");
                        let mut selected = self.selected.contains(&i);
                        let response = if self.reviewing {
                            ui.add(egui::Label::new(&route).truncate().selectable(true))
                        } else {
                            ui.add_enabled(
                                editable && row.allowed(),
                                egui::Checkbox::new(&mut selected, egui::RichText::new(&route)),
                            )
                        };
                        if editable && row.allowed() && response.changed() {
                            if selected {
                                self.selected.insert(i);
                            } else {
                                self.selected.remove(&i);
                            }
                        }
                        response.on_disabled_hover_text(&route).on_hover_text(route);
                        let state = match row.destination {
                            Destination::Create => text!("Создать подпапку"),
                            Destination::Existing => text!("Переместить"),
                            Destination::Conflict => text!("Пропуск, имя занято или недоступно"),
                            Destination::Blocked => {
                                text!("Пропуск, недоступная подпапка или ссылка")
                            }
                        };
                        let modified = chrono::DateTime::from_timestamp(row.modified(), 0)
                            .map(|d| {
                                d.with_timezone(&chrono::Local)
                                    .format("%Y-%m-%d %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        ui.small(format!(
                            "#{} · {} B · {modified} · {state}",
                            row.rule + 1,
                            integer(row.bytes())
                        ));
                    });
                }
            });
    }

    fn content(&mut self, ui: &mut egui::Ui) -> (bool, Option<Plan>) {
        let ctx = ui.ctx().clone();
        let mut apply = None;
        ui.set_width((ctx.content_rect().width() - 54.0).clamp(280.0, 790.0));
        let height = (ctx.content_rect().height() - 372.0).clamp(95.0, 435.0);
        let free =
            self.monitor.mode() == Mode::Off && !self.monitor.busy() && self.pending.is_none();
        ui.heading(text!("Правила папок"));
        if self.reviewing {
            ui.strong(text!("Проверьте выбранные перемещения. Недостающие подпапки будут созданы. Замена отключена."));
            if let Some(draft) = &self.draft {
                path_label(ui, &draft.path);
            }
            self.preview_rows(ui, height);
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Назад")).clicked() {
                    self.reviewing = false
                }
                if ui
                    .button(text!("Поставить перемещения в очередь"))
                    .clicked()
                {
                    apply = self.preview.as_ref().and_then(|p| p.select(&self.selected));
                }
            });
            return (false, apply);
        }
        self.root_controls(ui, free);
        let mode = self.monitor.mode();
        self.controls(ui, free);
        if mode != self.monitor.mode() {
            ctx.request_repaint();
        }
        ui.separator();
        match self.page {
            Page::Edit => {
                egui::ScrollArea::vertical()
                    .id_salt("rules-edit")
                    .max_height(height)
                    .show(ui, |ui| self.editing(ui, free));
            }
            Page::Preview => {
                self.preview_rows(ui, height);
                let ready = !self.selected.is_empty()
                    && !self.monitor.busy()
                    && self.monitor.mode() != Mode::Watching
                    && self.pending.is_none();
                if ui
                    .add_enabled(ready, egui::Button::new(text!("Проверить перемещения…")))
                    .clicked()
                {
                    self.reviewing = true
                }
            }
            Page::Journal => {
                ui.label(text!("Последние 100 событий сеанса. Результаты отдельных файлов сохраняются в истории операций."));
                egui::ScrollArea::vertical()
                    .id_salt("rules-journal")
                    .max_height(height)
                    .show(ui, |ui| {
                        for row in &self.journal {
                            ui.label(row);
                        }
                    });
            }
        }
        ui.separator();
        if let Some((message, error)) = &self.message {
            let color = if *error {
                ui.visuals().error_fg_color
            } else {
                ui.visuals().text_color()
            };
            ui.colored_label(color, message);
        }

        (ui.button(text!("Закрыть")).clicked(), None)
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let modal =
            egui::Modal::new(egui::Id::unique("folder-rules")).show(ctx, |ui| self.content(ui));
        let dismissed = modal.should_close();
        let (close, apply) = modal.inner;
        if close || dismissed {
            if self.reviewing {
                self.reviewing = false
            } else {
                return ComparisonResponse::Close;
            }
        } else if let Some(plan) = apply {
            self.reset_preview();
            return ComparisonResponse::ApplyFolderRules(Box::new(plan));
        }
        ComparisonResponse::Open
    }
}

fn counts(plan: &Preview) -> String {
    let ready = plan.rows.iter().filter(|row| row.allowed()).count();
    format!(
        "{} {} · {} {} · {} {}",
        text!("Проверено"),
        integer(plan.inspected),
        text!("К переносу"),
        integer(ready),
        text!("Пропусков"),
        integer(plan.rows.len() - ready)
    )
}

fn path_label(ui: &mut egui::Ui, path: &Path) {
    let label = macos_path(path);
    ui.add(egui::Label::new(&label).truncate().selectable(true))
        .on_hover_text(label);
}

impl PawCommander {
    pub(super) fn open_folder_rules(&mut self, ctx: &egui::Context) {
        if self.volumes.ejecting() || self.conflict_open() || self.comparison.is_some() {
            return;
        }
        self.folder_rules.current = self.tab().path.local().map(Path::to_owned);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::FolderRules,
            None,
            ctx,
        ));
    }

    pub(super) fn poll_folder_rules(&mut self, ctx: &egui::Context) {
        if self.volumes.ejecting() && self.folder_rules.monitor.mode() == Mode::Watching {
            self.folder_rules.observe(Mode::Paused);
        }
        for moved in self.folder_rules.poll(ctx) {
            self.file_shelf.record_moved(moved, Vec::new());
        }
    }

    pub(super) fn enqueue_folder_rules(&mut self, plan: Plan, ctx: &egui::Context) {
        let (send, reply) = mpsc::channel();
        let label = text!("Правила папок");
        let description = format!(
            "{label} · {} · {}",
            integer(plan.len()),
            macos_path(plan.path())
        );
        self.folder_rules.pending = Some(reply);
        self.folder_rules
            .note(text!("План передан в очередь."), false);
        self.start_typed_stoppable_job(ctx, label, description, move |progress| {
            let mut moved = Vec::new();
            let result = plan.execute(progress, |location| moved.push(location));
            let count = format!(
                "{} {} / {}",
                text!("Перемещено по правилам"),
                integer(moved.len()),
                integer(plan.len())
            );
            let summary = match &result {
                Ok(()) => count.clone(),
                Err(error) => format!("{count} · {}", crate::i18n::file_error(error)),
            };
            let _ = send.send(Receipt { moved, summary });
            result.map(|()| count)
        });
    }
}
