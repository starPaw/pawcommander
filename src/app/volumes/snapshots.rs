mod usage;

use crate::{
    i18n::{display, key, text, MessageKey},
    volumes::catalog::{
        snapshots::{self, Changes, Difference, Group, Item, Kind, Report, Request, Row},
        Error, Progress,
    },
};
use eframe::egui;
use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

struct Worker {
    progress: Arc<Progress>,
    reply: mpsc::Receiver<Result<Report, Error>>,
    label: MessageKey,
    success: Option<MessageKey>,
    preserve_current: bool,
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) visible: bool,
    path: Option<PathBuf>,
    report: Report,
    confirmation: Option<Request>,
    worker: Option<Worker>,
    notice: Option<(String, bool)>,
    selected: usize,
    usage: usage::View,
}

impl Browser {
    pub(super) fn open(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
        if self.worker.is_some() {
            return;
        }
        *self = Self {
            visible: true,
            path: path.clone(),
            ..Self::default()
        };
        self.start(ctx, Request::List(path));
    }

    fn start(&mut self, ctx: &egui::Context, request: Request) {
        if self.worker.is_some() {
            return;
        }
        let (label, success) = match &request {
            Request::Usage(..) => (key!("Сравнение замеров…"), None),
            Request::List(_) => (key!("Чтение снимков папок…"), None),
            Request::Save(_) => (
                key!("Сохранение снимка…"),
                Some(key!("Снимок папки сохранён.")),
            ),
            Request::Compare(_, _) => (key!("Сравнение со снимком…"), None),
            Request::Delete(_) => (key!("Удаление снимка…"), Some(key!("Снимок папки удалён."))),
        };
        let preserve_current = matches!(request, Request::Delete(_) | Request::Usage(..));
        self.notice = None;
        let progress = Arc::new(Progress::default());
        let observer = progress.clone();
        let (sender, reply) = mpsc::channel();
        let ctx = ctx.clone();
        match thread::Builder::new()
            .name("pawcommander-folder-snapshots".into())
            .spawn(move || {
                let _ = sender.send(snapshots::run(request, &observer));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }) {
            Ok(_) => {
                self.worker = Some(Worker {
                    progress,
                    reply,
                    label,
                    success,
                    preserve_current,
                })
            }
            Err(err) => self.failed(Error::Io(err)),
        }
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
            Ok(Ok(mut report)) => {
                if worker.preserve_current {
                    report.current = self.report.current.take();
                }
                self.selected = report
                    .changes
                    .as_ref()
                    .and_then(|result| result.groups.iter().position(|v| !v.is_empty()))
                    .unwrap_or(0);
                self.report = report;
                self.notice = worker.success.map(|label| (text(label).to_owned(), false));
            }
            Ok(Err(err)) => self.failed(err),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.notice = Some((
                    text!("Задача носителей завершилась без результата.").into(),
                    true,
                ))
            }
            Err(mpsc::TryRecvError::Empty) => self.worker = Some(worker),
        }
    }

    fn failed(&mut self, error: Error) {
        let message = match &error {
            Error::Stopped => text!("Работа со снимком остановлена."),
            Error::Changed | Error::Ambiguous => {
                text!("Папка или снимок изменились. Обновите список.")
            }
            Error::Busy => text!("Хранилище снимков занято другим окном."),
            Error::Unsafe => text!("Проверьте владельца и права доступа к хранилищу снимков."),
            Error::Invalid => text!("Снимок повреждён или имеет неизвестный формат."),
            Error::Limit => text!("Слишком большое дерево. Снимки не изменены."),
            Error::Full => text!("Сохранено 128 снимков. Удалите ненужный снимок."),
            Error::Io(_) | Error::Unavailable => {
                text!("Не удалось прочитать папку или хранилище снимков.")
            }
        };
        self.notice = Some((message.to_owned(), !matches!(error, Error::Stopped)));
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, file_work: bool) -> bool {
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("folder-snapshots")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(280., 800.));
            ui.heading(text!("Снимки папок"));
            if let Some((notice, failed)) = &self.notice {
                if *failed {
                    ui.colored_label(ui.visuals().error_fg_color, notice);
                } else {
                    ui.label(notice);
                }
            }
            if let Some(worker) = &self.worker {
                ctx.request_repaint_after(Duration::from_millis(120));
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
                self.confirm(ui, file_work);
                return;
            }
            if let Some(trend) = &self.report.trend {
                match self.usage.show(ui, trend) {
                    usage::Action::Open => (),
                    usage::Action::Choose(period) => {
                        self.start(ctx, Request::Usage(trend.end.clone(), period))
                    }
                    usage::Action::Back => self.report.trend = None,
                    usage::Action::Close => close = true,
                }
                return;
            }
            if let Some(current) = &self.report.current {
                path_label(ui, &current.path);
            } else {
                ui.label(text!(
                    "Для снимка откройте доступную локальную папку без символьных ссылок."
                ));
            }
            let height = (ctx.content_rect().height() * 0.48).max(85.);
            if let Some(changes) = &self.report.changes {
                results(ui, changes, &mut self.selected, height);
                ui.horizontal_wrapped(|ui| {
                    if ui.button(text!("Назад")).clicked() {
                        self.report.changes = None;
                    }
                    close = ui.button(text!("Закрыть")).clicked();
                });
            } else {
                self.list(ui, height, file_work);
                ui.horizontal_wrapped(|ui| {
                    if ui.button(text!("Обновить")).clicked() {
                        self.start(ctx, Request::List(self.path.clone()));
                    }
                    close = ui.button(text!("Закрыть")).clicked();
                });
            }
        });
        if modal.should_close() && !self.stop() && self.confirmation.take().is_none() {
            if self.report.trend.is_some() {
                self.report.trend = None;
            } else if self.report.changes.is_some() {
                self.report.changes = None;
            } else {
                close = true;
            }
        }
        if close && self.worker.is_none() {
            *self = Self::default();
            return true;
        }
        false
    }

    fn list(&mut self, ui: &mut egui::Ui, height: f32, file_work: bool) {
        if file_work {
            ui.label(text!("Дождитесь завершения операций с файлами."));
        }
        if ui
            .add_enabled(
                !file_work && self.report.current.is_some(),
                egui::Button::new(text!("Сохранить снимок…")),
            )
            .clicked()
            && let Some(folder) = self.report.current.clone()
        {
            self.confirmation = Some(Request::Save(folder));
        }
        if self.report.rows.is_empty() {
            ui.label(text!("Сохранённых снимков пока нет."));
        }
        let mut usage = None;
        egui::ScrollArea::vertical()
            .id_salt("saved-snapshots")
            .max_height(height)
            .show(ui, |ui| {
                for row in &self.report.rows {
                    ui.push_id(&row.id, |ui| {
                        ui.separator();
                        let stamp = describe_row(ui, row);
                        ui.horizontal_wrapped(|ui| {
                            if let Some(folder) = &self.report.current
                                && row.summary.as_ref().is_some_and(|s| &s.folder == folder)
                            {
                                let compare = ui.add_enabled(
                                    !file_work,
                                    egui::Button::new(text!("Сравнить с папкой…")),
                                );
                                ui.ctx().accesskit_node_builder(compare.id, |node| {
                                    node.set_label(format!(
                                        "{} · {stamp}",
                                        text!("Сравнить с папкой…")
                                    ))
                                });
                                if compare.clicked() {
                                    self.confirmation = Some(Request::Compare(
                                        folder.clone(),
                                        Box::new(row.clone()),
                                    ));
                                }
                            }
                            if row.summary.is_some() {
                                let trend = ui.button(text!("Динамика места…"));
                                ui.ctx().accesskit_node_builder(trend.id, |node| {
                                    node.set_label(format!(
                                        "{} · {stamp}",
                                        text!("Динамика места…")
                                    ))
                                });
                                if trend.clicked() {
                                    usage = Some(Box::new(row.clone()));
                                }
                            }
                            let remove = ui.button(text!("Удалить снимок…"));
                            ui.ctx().accesskit_node_builder(remove.id, |node| {
                                node.set_label(format!("{} · {stamp}", text!("Удалить снимок…")))
                            });
                            if remove.clicked() {
                                self.confirmation = Some(Request::Delete(Box::new(row.clone())));
                            }
                        });
                    });
                }
            });
        if let Some(row) = usage {
            self.usage = usage::View::default();
            self.start(ui.ctx(), Request::Usage(row, snapshots::usage::Period::Day));
        }
    }

    fn confirm(&mut self, ui: &mut egui::Ui, file_work: bool) {
        let Some(action) = &self.confirmation else {
            return;
        };
        let (label, enabled) = match action {
            Request::Save(folder) => {
                path_label(ui, &folder.path);
                ui.label(text!("Снимок не зашифрован. На этом Mac сохраняются пути, включая скрытые имена, идентификаторы диска и файлов, права, размеры и даты. Содержимое файлов не читается."));
                ui.label(text!("Снимки хранятся до удаления в ~/Library/Application Support/PawCommander/Folder Snapshots."));
                ui.small(text!("До 250 000 объектов, 128 МиБ и 128 уровней. Ссылки не раскрываются. Другие тома и специальные файлы отмечаются как непрочитанные."));
                (text!("Сохранить снимок"), !file_work)
            }
            Request::Compare(_, row) => {
                describe_row(ui, row);
                ui.label(text!("Сравнить метаданные с текущим состоянием этой папки? Новая копия снимка не сохраняется."));
                (text!("Сравнить"), !file_work)
            }
            Request::Delete(row) => {
                describe_row(ui, row);
                ui.label(text!(
                    "Удалить этот снимок с Mac? Файлы в папке останутся на месте."
                ));
                (text!("Удалить снимок"), true)
            }
            Request::List(_) | Request::Usage(..) => return,
        };
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Отмена")).clicked() {
                self.confirmation = None;
            }
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked()
                && let Some(action) = self.confirmation.take()
            {
                self.start(ui.ctx(), action);
            }
        });
    }
}

fn stamp(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis).map_or_else(
        || "—".into(),
        |date| display::date(date.into(), display::DateStyle::ZoneName),
    )
}

fn path_label(ui: &mut egui::Ui, path: &std::path::Path) {
    let label = display::macos_path(path);
    ui.add(egui::Label::new(&label).truncate().selectable(true))
        .on_hover_text(label);
}

fn describe_row(ui: &mut egui::Ui, row: &Row) -> String {
    let id = &row.id[..6];
    if let Some(summary) = &row.summary {
        let label = format!("{} · {id}", stamp(summary.millis));
        ui.strong(&label);
        path_label(ui, &summary.folder.path);
        ui.label(format!(
            "{} {} · {} {}",
            text!("Объектов"),
            display::integer(summary.entries),
            text!("Не прочитаны"),
            display::integer(summary.unreadable)
        ));
        label
    } else {
        let label = format!(
            "{} · {id}",
            text!("Снимок повреждён или имеет неизвестный формат.")
        );
        ui.colored_label(ui.visuals().error_fg_color, &label);
        label
    }
}

fn details(value: &Item) -> String {
    let kind = match value.kind {
        Kind::File => text!("Файл"),
        Kind::Folder => text!("Папка"),
        Kind::Link => text!("Символическая ссылка"),
    };
    let date = chrono::DateTime::from_timestamp(value.modified.0, value.modified.1 as u32)
        .map_or_else(
            || "—".into(),
            |date| display::date(date.into(), display::DateStyle::ZoneName),
        );
    format!(
        "{kind} · {} {} · {date} · {:04o}",
        display::integer(value.size),
        text!("Б"),
        value.mode
    )
}

fn line(diff: &Difference, unreadable: bool) -> String {
    let path = display::macos_path(&diff.path);
    if unreadable {
        return path;
    }
    let label = match (&diff.before, &diff.after) {
        (Some(a), Some(b)) => {
            let from = details(a);
            let to = details(b);
            if from == to {
                format!(
                    "{from} · {}",
                    text!("Изменились идентификатор или метаданные")
                )
            } else {
                format!("{from} -> {to}")
            }
        }
        (Some(item), _) | (_, Some(item)) => details(item),
        _ => return path,
    };
    format!("{path} · {label}")
}

fn results(ui: &mut egui::Ui, changes: &Changes, selected: &mut usize, height: f32) {
    ui.strong(format!(
        "{} -> {}",
        stamp(changes.before),
        stamp(changes.after)
    ));
    let names = [
        text!("Добавлены"),
        text!("Исчезли"),
        text!("Изменены"),
        text!("Не прочитаны"),
    ];
    ui.horizontal_wrapped(|ui| {
        for (index, name) in names.into_iter().enumerate() {
            let label = format!("{name} ({})", display::integer(changes.groups[index].len()));
            ui.selectable_value(selected, index, label);
        }
    });
    let incomplete = *selected == Group::Unreadable as usize;
    if incomplete {
        ui.label(text!(
            "Вложенные объекты непрочитанных папок исключены из сравнения."
        ));
    }
    let rows = &changes.groups[*selected];
    if rows.is_empty() {
        ui.label(text!("В этой группе нет объектов."));
    }
    egui::ScrollArea::vertical()
        .id_salt(("snapshot-results", *selected))
        .max_height(height)
        .show_rows(
            ui,
            ui.text_style_height(&egui::TextStyle::Body),
            rows.len(),
            |ui, range| {
                for diff in &rows[range] {
                    let value = line(diff, incomplete);
                    ui.add(egui::Label::new(&value).truncate().selectable(true))
                        .on_hover_text(value);
                }
            },
        );
}
