use crate::{
    i18n::{display, key, text, MessageKey},
    volumes::catalog::{self, Error, Progress, Report, Request, Row, Target, MAX_RESULTS},
};
use eframe::egui;
use std::{
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

pub(super) enum Response {
    Open,
    Mounted,
    Close,
}

enum Confirm {
    Index(Target),
    Update(Row),
    Delete(Row),
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) visible: bool,
    report: Report,
    query: String,
    searched: bool,
    focus_query: bool,
    confirmation: Option<Confirm>,
    worker: Option<Worker>,
    notice: Option<(String, bool)>,
}

struct Worker {
    progress: Arc<Progress>,
    reply: mpsc::Receiver<Result<Report, Error>>,
    label: MessageKey,
    success: Option<MessageKey>,
    search: bool,
}

impl Browser {
    pub(super) fn open(&mut self, ctx: &egui::Context, target: Option<Target>) {
        if self.worker.is_some() {
            return;
        }
        *self = Self {
            visible: true,
            confirmation: target.map(Confirm::Index),
            ..Self::default()
        };
        self.start(ctx, Request::List);
    }

    fn start(&mut self, ctx: &egui::Context, request: Request) {
        let (label, success) = match &request {
            Request::List => (key!("Чтение каталога дисков…"), None),
            Request::Search(_) => (key!("Поиск по индексам…"), None),
            Request::Index(..) | Request::Update(_) => {
                (key!("Индексирование тома…"), Some(key!("Индекс сохранён.")))
            }
            Request::Delete(_) => (key!("Удаление индекса…"), Some(key!("Индекс удалён."))),
        };
        self.notice = None;
        self.clear_hits();
        let search = matches!(request, Request::Search(_));
        let progress = Arc::new(Progress::default());
        let observer = progress.clone();
        let (sender, reply) = mpsc::channel();
        let ctx = ctx.clone();
        match thread::Builder::new()
            .name("pawcommander-volume-catalog".into())
            .spawn(move || {
                let _ = sender.send(catalog::run(request, &observer));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }) {
            Ok(_) => {
                self.worker = Some(Worker {
                    progress,
                    reply,
                    label,
                    success,
                    search,
                })
            }
            Err(error) => self.failed(Error::Io(error)),
        }
    }

    fn clear_hits(&mut self) {
        self.searched = false;
        self.report.hits.clear();
        self.report.matches = 0;
    }

    pub(super) fn working(&self) -> bool {
        self.worker.is_some()
    }

    pub(super) fn stop(&self) -> bool {
        if let Some(worker) = &self.worker {
            worker.progress.cancel();
            return true;
        }
        false
    }

    pub(super) fn poll(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        match worker.reply.try_recv() {
            Ok(Ok(report)) => {
                self.report = report;
                self.searched = worker.search;
                self.focus_query = !worker.search;
                self.notice = worker.success.map(|label| (text(label).to_owned(), false));
            }
            Ok(Err(error)) => self.failed(error),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.confirmation = None;
                self.notice = Some((
                    text!("Задача носителей завершилась без результата.").to_owned(),
                    true,
                ));
            }
            Err(mpsc::TryRecvError::Empty) => self.worker = Some(worker),
        }
    }

    fn failed(&mut self, error: Error) {
        self.confirmation = None;
        let message = match &error {
            Error::Stopped => text!("Работа с индексом остановлена."),
            Error::Unavailable => text!("Подключите исходный том и повторите обновление."),
            Error::Ambiguous => {
                text!("Несколько томов имеют один UUID. Отключите лишние тома и повторите попытку.")
            }
            Error::Changed => {
                text!("Том или индекс изменился. Обновите список и повторите попытку.")
            }
            Error::Busy => text!("Каталог дисков занят другим окном."),
            Error::Unsafe => text!("Проверьте тип и права доступа к локальному каталогу индексов."),
            Error::Invalid => text!("Индекс повреждён или имеет неизвестный формат."),
            Error::Limit => text!("Предел индекса превышен. Предыдущий индекс сохранён."),
            Error::Full => text!("Сохранено 128 индексов. Удалите ненужный индекс."),
            Error::Io(source) => {
                self.notice = Some((
                    format!(
                        "{} · {source}",
                        text!("Не удалось прочитать том или записать индекс.")
                    ),
                    true,
                ));
                return;
            }
        };
        self.notice = Some((message.to_owned(), !matches!(error, Error::Stopped)));
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> Response {
        let mut response = Response::Open;
        let modal = egui::Modal::new(egui::Id::unique("volume-catalog")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 44.0).clamp(260., 760.));
            ui.heading(text!("Каталог дисков"));
            if let Some((notice, failed)) = &self.notice {
                if *failed {
                    ui.colored_label(ui.visuals().error_fg_color, notice);
                } else {
                    ui.label(notice);
                }
            }
            if let Some(worker) = &self.worker {
                ctx.request_repaint_after(Duration::from_millis(180));
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    let progress = &worker.progress;
                    let label = if progress.stopped() {
                        text!("Остановка…")
                    } else {
                        text(worker.label)
                    };
                    ui.label(format!("{label}  {}", display::integer(progress.count())));
                    if ui
                        .add_enabled(!progress.stopped(), egui::Button::new(text!("Остановить")))
                        .clicked()
                    {
                        progress.cancel();
                    }
                });
                return;
            }
            if self.confirmation.is_some() {
                self.confirm(ui);
                return;
            }
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(text!("Имя или часть пути"));
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.query)
                            .char_limit(1024)
                            .desired_width((ui.available_width() - 100.0).max(130.0)),
                    )
                    .labelled_by(label.id);
                ctx.accesskit_node_builder(field.id, |node| {
                    node.set_label(text!("Имя или часть пути"))
                });
                if self.focus_query {
                    field.request_focus();
                    self.focus_query = ui.is_sizing_pass();
                }
                if field.changed() {
                    self.clear_hits();
                }
                let ready = !self.query.trim().is_empty() && !self.report.rows.is_empty();
                let enter =
                    field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(ready, egui::Button::new(text!("Найти")))
                    .clicked()
                    || (ready && enter)
                {
                    self.start(ctx, Request::Search(self.query.clone()));
                }
            });
            if self.worker.is_some() {
                return;
            }
            if self.report.rows.is_empty() {
                ui.label(text!(
                    "Откройте подключённые тома и выберите «Индексировать…»."
                ));
            }
            let height = ctx.content_rect().height();
            egui::ScrollArea::vertical()
                .id_salt("saved-volumes")
                .max_height((height * if self.searched { 0.19 } else { 0.46 }).max(72.0))
                .show(ui, |ui| {
                    for row in &self.report.rows {
                        ui.push_id(row.uuid, |ui| {
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(title(row));
                                if ui.button(text!("Обновить индекс…")).clicked() {
                                    self.confirmation = Some(Confirm::Update(row.clone()));
                                }
                                if ui.button(text!("Удалить индекс…")).clicked() {
                                    self.confirmation = Some(Confirm::Delete(row.clone()));
                                }
                            });
                            if let Some(summary) = &row.summary {
                                ui.label(format!(
                                    "{}  ·  {} {}  ·  {} {}",
                                    timestamp(row),
                                    text!("Объектов"),
                                    display::integer(summary.entries),
                                    text!("Пропущено"),
                                    display::integer(summary.skipped)
                                ));
                            } else {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    text!("Индекс повреждён или имеет неизвестный формат."),
                                );
                            }
                        });
                    }
                });
            if self.searched {
                self.results(ui, height);
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Подключённые тома…")).clicked() {
                    response = Response::Mounted;
                }
                if ui.button(text!("Обновить")).clicked() {
                    self.start(ctx, Request::List);
                }
                if ui.button(text!("Закрыть")).clicked() {
                    response = Response::Close;
                }
            });
        });
        if modal.should_close() && !self.stop() && self.confirmation.take().is_none() {
            response = Response::Close;
        }
        if !matches!(response, Response::Open) && self.worker.is_none() {
            *self = Self::default();
        }
        response
    }

    fn confirm(&mut self, ui: &mut egui::Ui) {
        let Some(action) = &self.confirmation else {
            return;
        };
        let (label, remove) = match action {
            Confirm::Index(target) => {
                ui.strong(target.name.escape_debug().to_string());
                ui.label(display::macos_path(&target.path));
                let previous = self.report.rows.iter().find(|row| row.uuid == target.uuid);
                if let Some(row) = previous {
                    ui.label(format!("{}  ·  {}", title(row), timestamp(row)));
                    (text!("Обновить индекс"), false)
                } else {
                    (text!("Индексировать"), false)
                }
            }
            Confirm::Update(row) => {
                ui.strong(title(row));
                (text!("Обновить индекс"), false)
            }
            Confirm::Delete(row) => {
                ui.strong(title(row));
                (text!("Удалить индекс"), true)
            }
        };
        if remove {
            ui.label(text!(
                "Удалить локальный список имён и путей? Файлы на диске останутся на месте."
            ));
        } else {
            ui.label(text!("PawCommander сохранит имена и пути, включая скрытые, в локальном профиле без шифрования. Содержимое файлов не читается."));
            ui.small(text!("Обновление заменит старый индекс. Защищённые папки, ссылки и другие тома пропускаются."));
            ui.small(text!(
                "До 2 000 000 объектов, 256 МиБ, 128 уровней и 4096 байт на путь."
            ));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Отмена")).clicked() {
                self.confirmation = None;
            }
            if ui.button(label).clicked()
                && let Some(action) = self.confirmation.take()
            {
                let request = match action {
                    Confirm::Index(target) => {
                        let previous = self
                            .report
                            .rows
                            .iter()
                            .find(|row| row.uuid == target.uuid)
                            .map(|row| row.revision);
                        Request::Index(target, previous)
                    }
                    Confirm::Update(row) => Request::Update(row),
                    Confirm::Delete(row) => Request::Delete(row),
                };
                self.start(ui.ctx(), request);
            }
        });
    }

    fn results(&self, ui: &mut egui::Ui, height: f32) {
        let report = &self.report;
        ui.separator();
        ui.strong(format!(
            "{} ({})",
            text!("Результаты поиска"),
            display::integer(report.matches)
        ));
        if report.matches > MAX_RESULTS {
            ui.weak(text!("Показаны первые 1000 совпадений."));
        }
        if report.rows.iter().any(|row| row.summary.is_none()) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Повреждённые индексы исключены из поиска."),
            );
        }
        let line = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical()
            .id_salt("volume-results")
            .max_height((height * 0.28).max(80.0))
            .show_rows(ui, line, report.hits.len(), |ui, range| {
                for hit in &report.hits[range] {
                    let row = &report.rows[hit.row];
                    let path = display::macos_path(&hit.path);
                    let suffix = if hit.folder { "/" } else { "" };
                    let value = format!("{} · {} · {path}{suffix}", title(row), timestamp(row));
                    ui.add(egui::Label::new(&value).truncate().selectable(true))
                        .on_hover_text(value);
                }
            });
    }
}

fn title(row: &Row) -> String {
    let name = row
        .summary
        .as_ref()
        .map_or_else(String::new, |s| s.name.escape_debug().to_string());
    format!("{name} · {:08X}", u128::from_be_bytes(row.uuid) >> 96)
}

fn timestamp(row: &Row) -> String {
    row.summary
        .as_ref()
        .and_then(|summary| chrono::DateTime::from_timestamp(summary.indexed, 0))
        .map_or_else(
            || "—".into(),
            |stamp| display::date(stamp.into(), display::DateStyle::Minutes),
        )
}
