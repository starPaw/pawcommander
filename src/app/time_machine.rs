use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse},
    file_dialog::Picker,
    PawCommander,
};
use crate::{
    i18n::{display, key, text, MessageKey},
    volumes::time_machine::{self, Error, History, Plan, Progress, Version},
};
use eframe::egui;
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

enum Request {
    Search(PathBuf),
    Check(Box<Version>, PathBuf),
    Restore(Box<Plan>),
}

enum Reply {
    Found(History),
    Review(Box<Plan>),
    Done(PathBuf),
}

struct Worker {
    label: MessageKey,
    progress: Arc<Progress>,
    reply: mpsc::Receiver<Result<Reply, Error>>,
}

#[derive(Default)]
pub(super) struct Browser {
    original: Option<PathBuf>,
    anchor: Option<PathBuf>,
    other: Option<PathBuf>,
    folder: Option<PathBuf>,
    picker: Option<(Picker, bool)>,
    worker: Option<Worker>,
    notice: Option<(String, bool)>,
    history: Option<History>,
    review: Option<Box<Plan>>,
    published: Option<PathBuf>,
}

impl PawCommander {
    pub(super) fn open_time_machine(&mut self, ctx: &egui::Context) {
        if self.conflict_open() || self.comparison.is_some() || self.dialog.is_some() {
            return;
        }
        let original = self
            .tab()
            .selected_regular_file(self.folder_view(self.active))
            .and_then(|location| location.local().map(Path::to_owned));
        let anchor = original
            .as_ref()
            .filter(|path| time_machine::backup_path(path))
            .cloned();
        let other = if self.settings.split {
            self.panes[1 - self.active]
                .tab()
                .path
                .local()
                .map(Path::to_owned)
        } else {
            None
        };
        let browser = Browser {
            original,
            anchor,
            other,
            ..Browser::default()
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::TimeMachine(Box::new(browser)),
            None,
            ctx,
        ));
    }

    pub(super) fn refreshed_restore(&mut self, path: &Path, ctx: &egui::Context) {
        let Some(folder) = path.parent() else { return };
        self.directory_tree.refresh();
        for pane in &mut self.panes {
            pane.git_status.refresh();
            pane.columns.refresh();
            for tab in &mut pane.tabs {
                if tab.path.local() == Some(folder) {
                    tab.reload(ctx);
                }
            }
        }
        ctx.request_repaint();
    }
}

fn message(err: Error) -> &'static str {
    match err {
        Error::ChooseBackup=>text!("Выберите файл внутри уже доступной резервной копии Time Machine."),
        Error::Offline=>text!("Копия или папка недоступна. Подключите диск и проверьте путь."),
        Error::Access=>text!("Нет доступа к копии или папке. Проверьте права и настройки конфиденциальности macOS."),
        Error::Unsafe=>text!("Нужен локальный путь без ссылок и диск с проверяемым идентификатором."),
        Error::WrongKind=>text!("Восстановить можно только обычный файл без символьных ссылок."),
        Error::Changed=>text!("Файл, диск или папка изменились. Найдите версии заново."),
        Error::Exists=>text!("Файл с таким именем уже существует. Выберите другую папку."),
        Error::Destination=>text!("Выберите доступную для записи локальную папку вне резервных копий."),
        Error::Limit=>text!("Достигнут предел поиска версий Time Machine."),
        Error::Full=>text!("Для восстановления не хватает места на диске."),
        Error::Fork=>text!("Не удалось сохранить ресурсную вилку или метку карантина. Проверьте поддержку атрибутов и предел 16 МиБ."),
        Error::Verification=>text!("Контрольная сумма восстановленного файла не совпала. Копия не сохранена."),
        Error::Cleanup=>text!("Не удалось безопасно удалить временный файл .paw-tm-*.partial. Проверьте папку назначения."),
        Error::Published=>text!("Копия создана, но папку назначения не удалось подтвердить. Проверьте её перед повтором."),
        Error::Stopped=>text!("Работа с Time Machine остановлена."),
        Error::Io=>text!("Не удалось прочитать резервную копию или записать файл."),
    }
}

impl Browser {
    fn choose(&mut self, ctx: &egui::Context, folder: bool) {
        self.notice = None;
        match Picker::time_machine(folder, ctx) {
            Ok(picker) => self.picker = Some((picker, folder)),
            Err(error) => self.notice = Some((error, true)),
        }
    }

    fn start(&mut self, ctx: &egui::Context, request: Request) {
        if self.worker.is_some() {
            return;
        }
        let label = match &request {
            Request::Search(_) => {
                self.history = None;
                key!("Поиск версий Time Machine…")
            }
            Request::Check(..) => key!("Проверка версии и папки…"),
            Request::Restore(_) => key!("Скопировано байт"),
        };
        let (sender, reply) = mpsc::channel();
        let progress = Arc::new(Progress::default());
        let observer = progress.clone();
        let ctx = ctx.clone();
        self.notice = None;
        match thread::Builder::new()
            .name("pawcommander-time-machine".into())
            .spawn(move || {
                let result = match request {
                    Request::Search(path) => {
                        time_machine::history(&path, &observer).map(Reply::Found)
                    }
                    Request::Check(version, target) => {
                        time_machine::prepare(*version, target, &observer)
                            .map(Box::new)
                            .map(Reply::Review)
                    }
                    Request::Restore(plan) => {
                        time_machine::restore(&plan, &observer).map(Reply::Done)
                    }
                };
                let _ = sender.send(result);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }) {
            Ok(_) => {
                self.worker = Some(Worker {
                    label,
                    progress,
                    reply,
                })
            }
            Err(_) => {
                self.notice = Some((
                    text!("Не удалось запустить задачу Time Machine.").into(),
                    true,
                ))
            }
        }
    }

    pub(super) fn working(&self) -> bool {
        self.worker.is_some() || self.picker.is_some()
    }

    pub(super) fn stop(&self) -> bool {
        if let Some(worker) = &self.worker {
            worker.progress.cancel();
            return true;
        }
        self.picker.is_some()
    }

    pub(super) fn poll(&mut self) {
        if let Some((picker, folder)) = &self.picker
            && let Some(result) = picker.poll()
        {
            match result {
                Ok(Some(path)) if *folder => self.folder = Some(path),
                Ok(Some(path)) => {
                    self.history = None;
                    if time_machine::backup_path(&path) {
                        self.anchor = Some(path);
                    } else {
                        self.original = Some(path);
                        self.anchor = None;
                        self.notice = Some((message(Error::ChooseBackup).into(), true));
                    }
                }
                Ok(None) => (),
                Err(error) => self.notice = Some((error, true)),
            }
            self.picker = None;
        }
        let Some(worker) = self.worker.take() else {
            return;
        };
        match worker.reply.try_recv() {
            Ok(Ok(Reply::Found(history))) => self.history = Some(history),
            Ok(Ok(Reply::Review(plan))) => self.review = Some(plan),
            Ok(Ok(Reply::Done(path))) => {
                self.notice = Some((
                    format!(
                        "{} · {}",
                        text!("Копия файла восстановлена"),
                        display::macos_path(&path)
                    ),
                    false,
                ));
                self.published = Some(path);
            }
            Ok(Err(err)) => {
                let failed = err != Error::Stopped;
                if matches!(err, Error::Changed | Error::Offline | Error::Published) {
                    self.history = None;
                }
                self.notice = Some((message(err).into(), failed));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.notice = Some((
                    text!("Задача Time Machine прервана. Проверьте папку назначения.").into(),
                    true,
                ))
            }
            Err(mpsc::TryRecvError::Empty) => self.worker = Some(worker),
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, file_work: bool) -> ComparisonResponse {
        if let Some(path) = self.published.take() {
            return ComparisonResponse::RecoveredFile(path);
        }
        let modal = egui::Modal::new(egui::Id::unique("time-machine-history"))
            .show(ctx, |ui| self.content(ui, ctx, file_work));
        if (modal.inner || modal.should_close()) && !self.stop() && self.review.take().is_none() {
            ComparisonResponse::Close
        } else {
            ComparisonResponse::Open
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, file_work: bool) -> bool {
        ui.set_width((ctx.content_rect().width() - 48.).clamp(280., 740.));
        ui.heading(text!("Версии Time Machine"));
        if let Some((notice, failed)) = &self.notice {
            if *failed {
                ui.colored_label(ui.visuals().error_fg_color, notice);
            } else {
                ui.label(notice);
            }
        }
        if self.picker.is_some() {
            ui.spinner();
            return false;
        }
        if let Some(worker) = &self.worker {
            ctx.request_repaint_after(Duration::from_millis(120));
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                let p = &worker.progress;
                let status = if p.stopped() {
                    text!("Остановка…")
                } else if p.verifying() {
                    text!("Проверено байт")
                } else {
                    text(worker.label)
                };
                ui.label(format!("{status} {}", display::integer(p.count())));
                if ui
                    .add_enabled(!p.stopped(), egui::Button::new(text!("Остановить")))
                    .clicked()
                {
                    p.cancel();
                }
            });
            return false;
        }
        if file_work {
            ui.label(text!(
                "Перед восстановлением дождитесь окончания операций с файлами."
            ));
        }
        if self.review.is_some() {
            self.confirm(ui, file_work);
            return false;
        }
        if let Some(original) = &self.original
            && !time_machine::backup_path(original)
        {
            ui.label(text!("Путь к исходному файлу"));
            path_label(ui, original);
        }
        if let Some(anchor) = &self.anchor {
            path_label(ui, anchor);
        } else {
            ui.label(message(Error::ChooseBackup));
            ui.small(text!("Обычный файл нельзя автоматически связать с копией. В окне выбора нажмите Command+Shift+G и укажите путь к файлу внутри копии."));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Выбрать файл в копии…")).clicked() {
                self.choose(ctx, false);
            }
            if ui
                .add_enabled(
                    self.anchor.is_some(),
                    egui::Button::new(text!("Найти версии")),
                )
                .clicked()
                && let Some(path) = self.anchor.clone()
            {
                self.start(ctx, Request::Search(path));
            }
        });
        ui.weak(text!("Поиск по пути внутри выбранного хранилища. Одинаковый путь не гарантирует, что это тот же файл. Программа не подключает диски и снимки."));
        if self.history.is_some() {
            self.list(ui, file_work);
        }
        ui.separator();
        ui.button(text!("Закрыть")).clicked()
    }

    fn list(&mut self, ui: &mut egui::Ui, file_work: bool) {
        ui.separator();
        ui.strong(text!("Папка назначения"));
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Выбрать папку…")).clicked() {
                self.choose(ui.ctx(), true);
            }
            if ui
                .add_enabled(
                    self.other.is_some(),
                    egui::Button::new(text!("Папка соседней панели")),
                )
                .clicked()
            {
                self.folder = self.other.clone();
                self.notice = None;
            }
        });
        if let Some(target) = &self.folder {
            path_label(ui, target);
        } else {
            ui.label(text!("Сначала выберите папку для восстановления."));
        }
        let Some(history) = &self.history else { return };
        ui.label(format!(
            "{} {} · {} {}",
            text!("Доступно версий"),
            display::integer(history.versions.len()),
            text!("Не удалось проверить"),
            display::integer(history.skipped)
        ));
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("tm-versions")
            .max_height((ui.ctx().content_rect().height() - 390.).clamp(68., 325.))
            .show_rows(
                ui,
                ui.spacing().interact_size.y,
                history.versions.len(),
                |ui, range| {
                    for version in &history.versions[range] {
                        ui.horizontal(|ui| {
                            let stamp = version.date.format("%Y-%m-%d %H:%M:%S").to_string();
                            let review = ui.add_enabled(
                                self.folder.is_some() && !file_work,
                                egui::Button::new(text!("Проверить версию…")),
                            );
                            ui.ctx().accesskit_node_builder(review.id, |node| {
                                node.set_label(format!("{} · {stamp}", text!("Проверить версию…")))
                            });
                            if review.clicked() {
                                chosen = Some(version.clone());
                            }
                            ui.label(format!(
                                "{stamp} · {} {}",
                                display::integer(version.size()),
                                text!("Б")
                            ))
                            .on_hover_text(display::macos_path(&version.path));
                        });
                    }
                },
            );
        if let (Some(version), Some(folder)) = (chosen, self.folder.clone()) {
            self.start(ui.ctx(), Request::Check(Box::new(version), folder));
        }
    }

    fn confirm(&mut self, ui: &mut egui::Ui, file_work: bool) {
        let Some(plan) = &self.review else { return };
        ui.strong(format!(
            "{} · {} {}",
            plan.version.date.format("%Y-%m-%d %H:%M:%S"),
            display::integer(plan.version.size()),
            text!("Б")
        ));
        ui.label(text!("Файл в резервной копии"));
        path_label(ui, &plan.version.path);
        ui.label(text!("Новый файл"));
        path_label(ui, &plan.target());
        ui.label(text!("Существующий файл не заменяется. Сохраняются содержимое, время изменения, ресурсная вилка и карантин. Новая копия доступна только владельцу. Другие атрибуты не переносятся."));
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Отмена")).clicked() {
                self.review = None;
            }
            if ui
                .add_enabled(!file_work, egui::Button::new(text!("Восстановить копию")))
                .clicked()
                && let Some(plan) = self.review.take()
            {
                self.start(ui.ctx(), Request::Restore(plan));
            }
        });
    }
}

fn path_label(ui: &mut egui::Ui, path: &Path) {
    let label = display::macos_path(path);
    ui.add(egui::Label::new(&label).truncate().selectable(true))
        .on_hover_text(label);
}
