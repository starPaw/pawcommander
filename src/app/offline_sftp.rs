use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    i18n::{
        display::{integer, launch_location, macos_path},
        key, text,
    },
    vfs::{
        offline_sftp::{self, Difference, Record, Review, MAX_COPIES, MAX_SELECTION},
        Endpoint, Location, RemoteEditSaveOutcome,
    },
};
use eframe::egui;
use std::{path::PathBuf, sync::mpsc};

const KEY: &str = "pawcommander.offline_sftp.v1";

#[derive(Default)]
pub(super) struct Library {
    records: Vec<Record>,
    pending: Option<mpsc::Receiver<Record>>,
}

impl Library {
    pub(super) fn restore(storage: Option<&dyn eframe::Storage>) -> Self {
        let rows: Vec<Record> = storage
            .and_then(|s| eframe::get_value(s, KEY))
            .unwrap_or_default();
        let mut library = Self::default();
        for row in rows.into_iter().filter(Record::valid).take(MAX_COPIES) {
            if !library.records.iter().any(|old| old.same_copy(&row)) {
                library.records.push(row);
            }
        }
        library
    }

    fn update(&mut self, row: Record) {
        self.records.retain(|old| !old.same_copy(&row));
        self.records.insert(0, row);
    }

    pub(super) fn poll(&mut self) {
        if let Some(channel) = self.pending.take() {
            loop {
                match channel.try_recv() {
                    Ok(row) => self.update(row),
                    Err(mpsc::TryRecvError::Disconnected) => return,
                    Err(mpsc::TryRecvError::Empty) => {
                        self.pending = Some(channel);
                        return;
                    }
                }
            }
        }
    }

    pub(super) fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.poll();
        eframe::set_value(storage, KEY, &self.records);
    }
}

pub(super) enum Command {
    Download(Vec<Location>),
    Publish(Box<Review>),
    KeepBoth(Box<Review>),
    Accept(Box<Review>),
    Forget(Record),
}

impl Command {
    fn response(self) -> ComparisonResponse {
        ComparisonResponse::OfflineSftp(Box::new(self))
    }
}

pub(super) struct Browser {
    records: Vec<Record>,
    root: PathBuf,
    index: usize,
    selected: Vec<Location>,
    endpoint: Option<Endpoint>,
    read_only: bool,
    phase: Phase<Box<Review>>,
    approved: bool,
    forgetting: bool,
}

impl Browser {
    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, busy: bool) -> ComparisonResponse {
        let modal = egui::Modal::new(egui::Id::unique("offline-sftp")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(280., 740.));
            ui.heading(text!("Офлайн-копии SFTP"));
            let action = egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 144.).max(96.))
                .show(ui, |ui| self.content(ui, busy))
                .inner;
            ui.separator();
            if let Phase::Running(worker) = &self.phase {
                if ui.button(text!("Остановить")).clicked() {
                    worker.progress.cancel.request();
                }
            } else if ui.button(text!("Закрыть")).clicked() {
                return ComparisonResponse::Close;
            }
            action
        });
        if modal.should_close() {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
            } else {
                return ComparisonResponse::Close;
            }
        }
        modal.inner
    }

    fn content(&mut self, ui: &mut egui::Ui, busy: bool) -> ComparisonResponse {
        let running = matches!(self.phase, Phase::Running(_));
        ui.label(text!("Файлы хранятся на этом Mac без шифрования приложением. В профиле сохраняются пути, учётная запись и контрольные суммы. Автоотправки нет."));
        path_label(ui, macos_path(&self.root));
        if self.endpoint.is_some()
            && !self.selected.is_empty()
            && self.selected.iter().all(Location::remote)
        {
            let count = self.selected.len();
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!(
                    "{} · {}",
                    text!("Выбрано для загрузки"),
                    integer(count)
                ));
                if count <= MAX_SELECTION {
                    ui.menu_button(text!("Пути файлов"), |ui| {
                        for path in &self.selected {
                            ui.label(launch_location(path));
                        }
                    });
                }
            });
            if count > MAX_SELECTION || self.records.len() + count > MAX_COPIES {
                ui.label(text!(
                    "Выберите до 16 обычных файлов за раз. В списке может быть до 128 копий."
                ));
            } else if ui
                .add_enabled(
                    !running && !busy,
                    egui::Button::new(text!("Скачать для офлайн-работы")),
                )
                .clicked()
            {
                return Command::Download(self.selected.clone()).response();
            }
        } else {
            ui.label(text!(
                "Чтобы создать копии, выберите обычные файлы в панели SFTP."
            ));
        }
        ui.separator();
        ui.strong(format!(
            "{} · {}",
            text!("Рабочие копии"),
            integer(self.records.len())
        ));
        if self.records.is_empty() {
            return ComparisonResponse::Open;
        }
        let old = self.index;
        egui::ScrollArea::vertical()
            .id_salt("offline-list")
            .max_height(105.)
            .show(ui, |ui| {
                ui.add_enabled_ui(!running, |ui| {
                    for (i, row) in self.records.iter().enumerate() {
                        let label = row.label();
                        if ui
                            .add(egui::Button::selectable(i == self.index, &label).truncate())
                            .on_hover_text(&label)
                            .clicked()
                        {
                            self.index = i;
                        }
                    }
                });
            });
        if old != self.index {
            self.phase = Phase::Ready;
            self.approved = false;
            self.forgetting = false;
        }
        let row = &self.records[self.index];
        let local = row.local(&self.root);
        path_label(ui, macos_path(&local));
        let remote = self.endpoint.as_ref().filter(|e| row.matches(e));
        let mut action = ComparisonResponse::Open;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !running,
                    egui::Button::new(text!("Показать локальную копию")),
                )
                .clicked()
            {
                action = ComparisonResponse::RevealItem(Location::Local(local));
            }
            if ui
                .add_enabled(
                    !running && remote.is_some(),
                    egui::Button::new(text!("Сверить с сервером")),
                )
                .clicked()
                && let Some(endpoint) = remote.cloned()
            {
                let root = self.root.clone();
                let row = row.clone();
                self.approved = false;
                self.forgetting = false;
                self.phase = Phase::start(ui.ctx(), move |progress| {
                    row.compare(&root, &endpoint, progress).map(Box::new)
                });
            }
            if ui
                .add_enabled(!running, egui::Button::new(text!("Убрать из списка…")))
                .clicked()
            {
                self.forgetting = true;
                self.approved = false;
            }
        });
        if self.forgetting {
            ui.label(text!(
                "Локальный файл останется на диске. Связь с сервером будет удалена."
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Убрать связь")).clicked() {
                    action = Command::Forget(row.clone()).response();
                }
                if ui.button(text!("Отмена")).clicked() {
                    self.forgetting = false;
                }
            });
            return action;
        }
        if remote.is_none() {
            ui.label(text!(
                "Для сверки откройте в активной панели исходную учётную запись SFTP."
            ));
        } else if self.read_only {
            ui.label(text!("SFTP · Только чтение"));
        }
        let mut send = false;
        let mut both = false;
        let mut accept = false;
        match &mut self.phase {
            Phase::Ready => (),
            Phase::Stopped => {
                ui.label(text!("Сверка остановлена. Локальная копия сохранена."));
            }
            Phase::Failed(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    error.message(text!("Сверить с сервером")),
                );
            }
            Phase::Running(worker) => show_progress_with_stop(
                ui,
                worker,
                key!("Сверяем содержимое файлов…"),
                key!("Остановка…"),
            ),
            Phase::Finished(review) => {
                let status = review.difference();
                ui.strong(match status {
                    Difference::Equal => text!("Содержимое совпадает."),
                    Difference::Local => text!("Изменилась только локальная копия."),
                    Difference::Server => text!("Изменился только файл на сервере."),
                    Difference::Conflict => {
                        text!("Конфликт. Изменены обе версии, отправка заблокирована.")
                    }
                });
                ui.collapsing("SHA-256", |ui| {
                    for (caption, value) in [
                        text!("Исходная версия"),
                        text!("Локальная копия"),
                        text!("Версия на сервере"),
                    ]
                    .into_iter()
                    .zip(review.fingerprints())
                    {
                        ui.label(caption);
                        ui.monospace(value);
                    }
                });
                match status {
                    Difference::Equal => {
                        if review.can_accept() {
                            accept = ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(text!(
                                        "Принять совпадающую версию за исходную"
                                    )),
                                )
                                .clicked();
                        }
                    }
                    Difference::Local if !self.read_only => {
                        ui.label(row.label());
                        ui.checkbox(
                            &mut self.approved,
                            text!("Заменить файл на сервере проверенной локальной копией"),
                        );
                        send = ui
                            .add_enabled(
                                self.approved && !busy,
                                egui::Button::new(text!("Отправить на сервер")),
                            )
                            .clicked();
                    }
                    Difference::Server | Difference::Conflict => {
                        ui.label(text!("Скачайте версию сервера отдельно. Обе копии останутся в списке. Чтобы объединить изменения, редактируйте новую копию."));
                        if self.records.len() < MAX_COPIES {
                            both = ui
                                .add_enabled(!busy, egui::Button::new(text!("Сохранить обе копии")))
                                .clicked();
                        } else {
                            ui.label(text!("Выберите до 16 обычных файлов за раз. В списке может быть до 128 копий."));
                        }
                    }
                    Difference::Local => (),
                }
            }
        }
        if (send || both || accept)
            && let Phase::Finished(review) = std::mem::replace(&mut self.phase, Phase::Ready)
        {
            return if accept {
                Command::Accept(review)
            } else if send {
                Command::Publish(review)
            } else {
                Command::KeepBoth(review)
            }
            .response();
        }
        action
    }
}

fn path_label(ui: &mut egui::Ui, path: String) {
    ui.add(egui::Label::new(&path).selectable(true).truncate())
        .on_hover_text(path);
}

fn root() -> Option<PathBuf> {
    dirs::data_local_dir().map(|base| base.join("PawCommander/Offline SFTP"))
}

impl PawCommander {
    pub(super) fn open_offline_sftp(&mut self, ctx: &egui::Context) {
        if self.comparison.is_some() || self.conflict_open() || self.volumes.ejecting() {
            return;
        }
        self.offline_sftp.poll();
        if self.offline_sftp.pending.is_some() {
            self.notice = Some((
                text!("Дождитесь завершения операции с офлайн-копиями.").into(),
                false,
            ));
            return;
        }
        let Some(root) = root() else {
            self.notice = Some((text!("Не найдена папка данных приложения.").into(), true));
            return;
        };
        let browser = Browser {
            records: self.offline_sftp.records.clone(),
            root,
            index: 0,
            selected: self.selected(),
            endpoint: self.tab().path.sftp_endpoint().cloned(),
            read_only: self.settings.sftp_access.blocks(&self.tab().path),
            phase: Phase::Ready,
            approved: false,
            forgetting: false,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::OfflineSftp(Box::new(browser)),
            None,
            ctx,
        ));
    }

    pub(super) fn offline_action(&mut self, action: Command, ctx: &egui::Context) {
        let label = match &action {
            Command::Forget(row) => {
                self.offline_sftp.records.retain(|stored| stored != row);
                return;
            }
            Command::Accept(_) => text!("Принять совпадающую версию за исходную"),
            Command::Download(_) => text!("Скачать для офлайн-работы"),
            Command::KeepBoth(_) => text!("Сохранить обе копии"),
            Command::Publish(_) => text!("Отправить на сервер"),
        };
        let (sender, receiver) = mpsc::channel();
        self.offline_sftp.pending = Some(receiver);
        let wake = ctx.clone();
        let description = format!("{} · {label}", text!("Офлайн-копии SFTP"));
        self.start_typed_stoppable_job(ctx, label, description, move |progress| {
            let root = root().ok_or(text!("Не найдена папка данных приложения."))?;
            let update = |row| {
                let _ = sender.send(row);
                wake.request_repaint();
            };
            match action {
                Command::Download(items) => offline_sftp::download(items, &root, progress, update)?,
                Command::KeepBoth(review) => update(review.keep_both(&root, progress)?),
                Command::Publish(review) => {
                    let (row, result) = review.publish(&root, progress)?;
                    update(row);
                    if let RemoteEditSaveOutcome::Saved {
                        cleanup_warning: Some(problem),
                    } = result
                    {
                        return Ok(format!(
                            "{} {}",
                            text!("Правка сохранена. Проверьте предупреждение об очистке."),
                            crate::i18n::file_error(&problem)
                        ));
                    }
                    return Ok(text!("Версии на Mac и сервере согласованы.").into());
                }
                Command::Accept(review) => {
                    update(review.agreed(&root, progress)?);
                    return Ok(text!("Версии на Mac и сервере согласованы.").into());
                }
                Command::Forget(_) => unreachable!(),
            }
            Ok(text!("Копии готовы. Откройте «Офлайн-копии SFTP» для продолжения.").into())
        });
    }
}
