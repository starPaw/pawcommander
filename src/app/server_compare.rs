use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse, Phase},
    PawCommander,
};
use crate::{
    i18n::text,
    shortcuts::Command,
    vfs::{
        server_compare::{self, Report, Server, Status, MAX_SERVERS},
        Location,
    },
};
use eframe::egui;
use std::{path::PathBuf, sync::mpsc};

mod table;

struct Choice {
    server: Server,
    selected: bool,
    path: String,
}

pub(super) struct ServerGroup {
    tabs: Vec<Location>,
    choices: Vec<Choice>,
    common: String,
    separate: bool,
    phase: Phase<Report>,
    updates: Option<mpsc::Receiver<(usize, Status)>>,
    states: Vec<Option<Status>>,
    targets: Vec<String>,
    differences_only: bool,
    error: Option<&'static str>,
}

impl PawCommander {
    pub(super) fn open_server_comparison(&mut self, ctx: &egui::Context) {
        if self.comparison.is_some() || self.conflict_open() {
            return;
        }
        let active = &self.tab().path;
        let common = active
            .sftp_endpoint()
            .and_then(|_| active.path().to_str())
            .unwrap_or_default()
            .to_owned();
        let tabs = std::iter::once(active)
            .chain(self.panes.iter().map(|pane| &pane.tab().path))
            .chain(
                self.panes
                    .iter()
                    .flat_map(|pane| pane.tabs.iter().map(|tab| &tab.path)),
            )
            .filter(|item| item.sftp_endpoint().is_some())
            .cloned()
            .collect();
        let mut group = ServerGroup {
            tabs,
            choices: Vec::new(),
            common,
            separate: false,
            phase: Phase::Ready,
            updates: None,
            states: Vec::new(),
            targets: Vec::new(),
            differences_only: false,
            error: None,
        };
        group.refresh();
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::ServerGroup(Box::new(group)),
            None,
            ctx,
        ));
    }
}

impl ServerGroup {
    fn refresh(&mut self) {
        self.choices.clear();
        self.error = None;
        match server_compare::available() {
            Ok(servers) => {
                self.choices = servers
                    .into_iter()
                    .map(|server| {
                        let path = server
                            .tab_path(&self.tabs)
                            .unwrap_or(&self.common)
                            .to_owned();
                        Choice {
                            server,
                            selected: false,
                            path,
                        }
                    })
                    .collect()
            }
            Err(problem) => self.error = Some(problem),
        }
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
        if let Some(receiver) = &self.updates {
            for (index, state) in receiver.try_iter() {
                self.states[index] = Some(state);
            }
        }
        if !matches!(self.phase, Phase::Running(_)) {
            self.updates = None;
        }
    }

    fn selected(&self) -> impl Iterator<Item = (&Server, &str)> {
        self.choices
            .iter()
            .filter(|item| item.selected)
            .map(|item| {
                let path = if self.separate {
                    &item.path
                } else {
                    &self.common
                };
                (&item.server, path.as_str())
            })
    }

    fn start(&mut self, ctx: &egui::Context) {
        let selected: Vec<_> = self
            .selected()
            .map(|(server, path)| (server.clone(), PathBuf::from(path)))
            .collect();
        self.targets = selected
            .iter()
            .enumerate()
            .map(|(index, (server, path))| {
                format!(
                    "#{}  {}  ·  {}",
                    index + 1,
                    server.label(),
                    path.to_string_lossy().escape_debug()
                )
            })
            .collect();
        self.states = vec![None; selected.len()];
        self.differences_only = false;
        let (send, receive) = mpsc::channel();
        self.updates = Some(receive);
        let repaint = ctx.clone();
        self.phase = Phase::start(ctx, move |progress| {
            server_compare::compare(selected, progress, |index, state| {
                let _ = send.send((index, state));
                repaint.request_repaint();
            })
        });
    }

    fn setup(&mut self, ui: &mut egui::Ui, height: f32) -> bool {
        ui.label(text!("Выберите от двух до шести открытых сеансов SFTP. Сравнение только читает файлы и не подключается повторно."));
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Обновить список")).clicked() {
                self.refresh();
            }
            if ui
                .add_enabled(
                    (2..=MAX_SERVERS).contains(&self.choices.len()),
                    egui::Button::new(text!("Выбрать все сеансы")),
                )
                .clicked()
            {
                for item in &mut self.choices {
                    item.selected = true;
                }
            }
            if ui
                .selectable_label(self.separate, text!("Пути из вкладок"))
                .clicked()
            {
                self.separate = !self.separate;
            }
        });
        if let Some(error) = self.error {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        } else if self.choices.len() < 2 {
            ui.label(text!(
                "Сначала откройте папки на двух серверах SFTP, затем обновите список."
            ));
        }
        if self.separate {
            ui.label(text!(
                "Для каждого сеанса проверьте путь из открытой вкладки или укажите другой."
            ));
        } else {
            ui.label(text!("Общий абсолютный путь к файлу или папке"));
            ui.add(
                egui::TextEdit::singleline(&mut self.common)
                    .desired_width(f32::INFINITY)
                    .hint_text("/data"),
            );
        }
        egui::ScrollArea::vertical()
            .id_salt("servers")
            .max_height((height - 290.0).clamp(72.0, 390.0))
            .show(ui, |ui| {
                for (index, item) in self.choices.iter_mut().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.checkbox(&mut item.selected, item.server.label());
                        if self.separate {
                            ui.add(
                                egui::TextEdit::singleline(&mut item.path)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("/data"),
                            );
                        }
                    });
                }
            });
        let count = self.selected().count();
        let valid = self
            .selected()
            .all(|(_, path)| server_compare::valid_path(path));
        if !valid || count > MAX_SERVERS {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Выберите от двух до шести сеансов и укажите абсолютные пути SFTP."),
            );
        }
        ui.add_enabled(
            valid && (2..=MAX_SERVERS).contains(&count),
            egui::Button::new(text!("Сравнить пути")),
        )
        .clicked()
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut close = false;
        let mut start = false;
        let mut edit = false;
        let title = Command::CompareServers.label();
        let height = ctx.content_rect().height();
        let modal = egui::Modal::new(egui::Id::unique("compare-servers")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 54.0).clamp(240.0, 1030.0));
            ui.heading(title);
            match &self.phase {
                Phase::Ready => start = self.setup(ui, height),
                Phase::Running(worker) => {
                    table::targets(ui, &self.targets, |i| self.states[i]);
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        if worker.progress.cancel.is_requested() {
                            ui.label(text!("Остановка после текущего запроса SFTP…"));
                        } else if ui.button(text!("Остановить")).clicked() {
                            worker.progress.cancel.request();
                        }
                    });
                }
                Phase::Finished(report) => {
                    table::targets(ui, &self.targets, |i| Some(report.states[i]));
                    table::report(ui, height, report, &mut self.differences_only);
                }
                Phase::Failed(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error.message(title));
                }
                Phase::Stopped => {
                    ui.label(text!("Сравнение серверов остановлено."));
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if !matches!(self.phase, Phase::Ready | Phase::Running(_)) {
                    edit = ui.button(text!("Изменить выбор")).clicked();
                    start |= ui.button(text!("Повторить сравнение")).clicked();
                }
                close = ui.button(text!("Закрыть")).clicked();
            });
        });
        if close || modal.should_close() {
            // Dropping a running Phase requests cooperative cancellation.
            return ComparisonResponse::Close;
        }
        if edit {
            self.phase = Phase::Ready;
        } else if start {
            self.start(ctx);
        }
        ComparisonResponse::Open
    }
}
