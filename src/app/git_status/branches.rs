mod repository;

use crate::app::comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse};
use crate::app::PawCommander;
use crate::i18n::{display, text};
use eframe::egui;
use repository::{Change, Issue, Request, View};
use std::path::PathBuf;
use std::sync::mpsc;

pub(in crate::app) struct Branches {
    protection: crate::app::protection::Protection,
    folder: PathBuf,
    view: Option<View>,
    input: String,
    focus_name: bool,
    confirm: Option<Request>,
    worker: Option<Worker>,
    notice: Option<(String, bool)>,
    refresh: Option<Refresh>,
}

pub(in crate::app) struct Refresh {
    root: PathBuf,
    folder: PathBuf,
    folder_gone: bool,
}

struct Worker {
    changing: bool,
    result: mpsc::Receiver<Reply>,
}

struct Reply {
    view: Result<View, Issue>,
    change: Option<Result<Change, Issue>>,
    refresh: Option<Refresh>,
}

impl Issue {
    fn message(self) -> &'static str {
        match self {
            Self::Repository => text!("Не удалось прочитать репозиторий или обновить ссылки Git."),
            Self::FirstCommit => text!("Сначала создайте первый коммит в Git."),
            Self::LocalOnly => text!("Для веток Git нужен локальный диск."),
            Self::InvalidName => text!("Недопустимое имя ветки Git."),
            Self::Exists => text!("Такая локальная ветка уже существует."),
            Self::Dirty => text!("Есть незакоммиченные изменения или неотслеживаемые файлы. Сохраните изменения в Git и обновите список."),
            Self::Conflict => text!("Сначала разрешите конфликты Git."),
            Self::Operation => text!("В репозитории идёт другая операция Git."),
            Self::Occupied => text!("Ветка занята другой рабочей копией."),
            Self::Locked => text!("Репозиторий занят. Дождитесь окончания операции Git."),
            Self::Changed => text!("Репозиторий или ветка изменились. Проверьте обновлённый список."),
            Self::Unsupported => text!("Не поддерживаются подмодули, скрытые изменения индекса и неоднозначные имена веток."),
            Self::Collision => text!("Переключение может заменить локальные файлы. Операция отменена."),
            Self::Interrupted => text!("Git не завершил операцию. Проверьте файлы, индекс и HEAD перед продолжением."),
            Self::Protected => text!("Изменение Git не разрешено. Проверьте защищённые папки."),
            Self::Worker => text!("Не удалось выполнить фоновую задачу Git."),
        }
    }
}

impl PawCommander {
    pub(in crate::app) fn open_git_branches(
        &mut self,
        index: usize,
        tab: u64,
        ctx: &egui::Context,
    ) {
        let current = self.panes[index].tab();
        if current.id != tab
            || current.git_snapshot().is_none()
            || self.conflict_open()
            || self.comparison.is_some()
            || self.dialog.is_some()
        {
            return;
        }
        let Some(folder) = current.path.local() else {
            return;
        };
        let mut branches = Branches {
            protection: self.protection.for_branch_dialog(),
            folder: folder.to_owned(),
            view: None,
            input: String::new(),
            focus_name: false,
            confirm: None,
            worker: None,
            notice: None,
            refresh: None,
        };
        branches.start(ctx, None);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::GitBranches(Box::new(branches)),
            None,
            ctx,
        ));
    }

    pub(in crate::app) fn refresh_git_tabs(&mut self, scope: Refresh, ctx: &egui::Context) {
        self.preview.refresh();
        self.directory_tree.refresh();
        for pane in &mut self.panes {
            pane.git_status.refresh();
            pane.columns.refresh();
            for tab in &mut pane.tabs {
                let Some(path) = tab.path.local() else {
                    continue;
                };
                if path.starts_with(&scope.root) || path == scope.folder {
                    tab.git_snapshot = None;
                    if scope.folder_gone && path == scope.folder {
                        tab.navigate(scope.root.clone().into(), ctx);
                    } else {
                        tab.reload(ctx);
                    }
                }
            }
        }
        ctx.request_repaint();
    }
}

impl Branches {
    pub(in crate::app) fn changing(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| worker.changing)
    }

    fn start(&mut self, ctx: &egui::Context, request: Option<Request>) {
        if self.worker.is_some() {
            return;
        }
        let folder = self.folder.clone();
        let root = self.view.as_ref().map(|view| view.root().to_owned());
        let changing = request.is_some();
        let mut progress = crate::operations::Progress::default();
        if changing {
            self.protection.install(&mut progress, ctx);
        }
        let ctx = ctx.clone();
        let (send, result) = mpsc::channel();
        self.notice = None;
        self.confirm = None;
        match std::thread::Builder::new()
            .name("pawcommander-git-branches".into())
            .spawn(move || {
                let change = request.map(|req| {
                    repository::apply_with_review(&req, |paths| {
                        progress
                            .authorize(paths.iter().map(|path| {
                                crate::vfs::protection::Change::Git {
                                    path: crate::vfs::Location::Local(path.clone()),
                                    branch: req.change.name().to_owned(),
                                    checkout: matches!(&req.change, Change::Switch(_)),
                                }
                            }))
                            .map_err(|_| Issue::Protected)
                    })
                    .map(|()| req.change)
                });
                let refresh = root.filter(|_| changing).map(|root| Refresh {
                    folder_gone: matches!(change, Some(Ok(Change::Switch(_)))) && !folder.is_dir(),
                    folder: folder.clone(),
                    root,
                });
                let path = refresh
                    .as_ref()
                    .filter(|s| s.folder_gone)
                    .map_or(&folder, |s| &s.root);
                let view = repository::inspect(path);
                let _ = send.send(Reply {
                    view,
                    change,
                    refresh,
                });
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }) {
            Ok(_) => self.worker = Some(Worker { changing, result }),
            Err(_) => self.notice = Some((Issue::Worker.message().into(), true)),
        }
    }

    pub(in crate::app) fn poll(&mut self) {
        self.protection.poll();
        let Some(worker) = self.worker.take() else {
            return;
        };
        let reply = match worker.result.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => {
                self.worker = Some(worker);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let error = if worker.changing {
                    Issue::Interrupted
                } else {
                    Issue::Worker
                };
                self.notice = Some((error.message().into(), true));
                self.view = None;
                return;
            }
        };
        self.refresh = reply.refresh;
        if let Some(scope) = self.refresh.as_ref().filter(|s| s.folder_gone) {
            self.folder = scope.root.clone();
        }
        // The fresh inspection already explains why changing branches is blocked.
        let inspection_issue = match &reply.view {
            Ok(view) => view.blocked,
            Err(issue) => Some(*issue),
        };
        let change = reply
            .change
            .filter(|result| !matches!(result, Err(issue) if Some(*issue) == inspection_issue));
        self.notice = change.map(|result| match result {
            Ok(Change::Create(name)) => {
                self.input.clear();
                (format!("{} · {name}", text!("Ветка создана")), false)
            }
            Ok(Change::Switch(branch)) => (
                format!("{} · {}", text!("Ветка переключена"), branch.name),
                false,
            ),
            Err(issue) => (issue.message().into(), true),
        });
        self.view = match reply.view {
            Ok(view) => Some(view),
            Err(issue) => {
                let previous = self
                    .notice
                    .take()
                    .map_or_else(String::new, |(message, _)| format!("{message}\n"));
                self.notice = Some((format!("{previous}{}", issue.message()), true));
                None
            }
        };
        self.focus_name = true;
    }

    pub(in crate::app) fn show(
        &mut self,
        ctx: &egui::Context,
        file_work: bool,
    ) -> ComparisonResponse {
        if self.protection.active() {
            self.protection.show(ctx, true);
            return ComparisonResponse::Open;
        }
        if let Some(refresh) = self.refresh.take() {
            return ComparisonResponse::RefreshGit(refresh);
        }
        let mut close = false;
        let mut browse = false;
        let modal = egui::Modal::new(egui::Id::unique("local-git-branches")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.).clamp(280., 640.));
            ui.heading(text!("Ветки Git"));
            if let Some((notice, error)) = &self.notice {
                if *error {
                    ui.colored_label(ui.visuals().error_fg_color, notice);
                } else {
                    ui.label(notice);
                }
            }
            if self.worker.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if self.changing() {
                        text!("Git обновляет ветки. Дождитесь завершения.")
                    } else {
                        text!("Чтение локальных веток…")
                    });
                });
                if !self.changing() {
                    close = ui.button(text!("Закрыть")).clicked();
                }
                return;
            }
            if file_work {
                ui.label(text!("Дождитесь завершения файловых операций."));
            }
            if let Some(view) = &self.view {
                ui.label(display::macos_path(view.root()));
                let current = view.current().unwrap_or(text!("Git · Отсоединённый HEAD"));
                ui.strong(format!(
                    "{} · {current} · {:.10}",
                    text!("Текущая ветка"),
                    view.oid().to_string()
                ));
                if let Some(issue) = view.blocked {
                    ui.colored_label(ui.visuals().warn_fg_color, issue.message());
                }
            }
            if self.confirm.is_some() {
                self.confirmation(ui, file_work);
                return;
            }
            self.form(ui, file_work);
            browse = ui.button(text!("Сравнить ветки Git")).clicked();
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Обновить")).clicked() {
                    self.start(ctx, None);
                }
                close = ui.button(text!("Закрыть")).clicked();
            });
        });
        if browse {
            return ComparisonResponse::BrowseGit(self.folder.clone());
        }
        if close || (modal.should_close() && !self.changing() && self.confirm.take().is_none()) {
            ComparisonResponse::Close
        } else {
            ComparisonResponse::Open
        }
    }

    fn confirmation(&mut self, ui: &mut egui::Ui, file_work: bool) {
        let Some(request) = &self.confirm else {
            return;
        };
        let button = match &request.change {
            Change::Create(name) => {
                ui.label(text!(
                    "Новая ветка начнётся с текущего коммита. Переключиться можно после создания."
                ));
                ui.strong(name);
                text!("Создать ветку")
            }
            Change::Switch(branch) => {
                ui.label(text!("Git обновит отслеживаемые файлы во всей рабочей копии. Автоматического stash не будет."));
                ui.strong(format!("{} · {:.10}", branch.name, branch.oid.to_string()));
                text!("Переключиться")
            }
        };
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Отмена")).clicked() {
                self.confirm = None;
            }
            if ui
                .add_enabled(!file_work, egui::Button::new(button))
                .clicked()
                && let Some(request) = self.confirm.take()
            {
                self.start(ui.ctx(), Some(request));
            }
        });
    }

    fn form(&mut self, ui: &mut egui::Ui, file_work: bool) {
        let Some(view) = &self.view else {
            return;
        };
        let ready = view.blocked.is_none() && !file_work;
        let name = text!("Имя новой ветки");
        let label = ui.label(name);
        ui.horizontal_wrapped(|ui| {
            let field = ui
                .add_enabled(
                    ready,
                    egui::TextEdit::singleline(&mut self.input)
                        .desired_width((ui.available_width() - 175.).max(130.))
                        .char_limit(255)
                        .return_key(None),
                )
                .labelled_by(label.id);
            ui.ctx()
                .accesskit_node_builder(field.id, |node| node.set_label(name));
            if self.focus_name && ready {
                field.request_focus();
                self.focus_name = ui.is_sizing_pass();
            }
            let valid = ready && !self.input.trim().is_empty();
            if ui
                .add_enabled(valid, egui::Button::new(text!("Создать ветку…")))
                .clicked()
                || (valid && field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                self.confirm = Some(view.request(Change::Create(self.input.clone())));
            }
        });
        ui.separator();
        let height = (ui.ctx().content_rect().height() * 0.43).max(78.);
        let line = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("local-branches")
            .max_height(height)
            .show_rows(ui, line, view.branches.len(), |ui, range| {
                for branch in &view.branches[range] {
                    let current = Some(branch.name.as_str()) == view.current();
                    ui.horizontal(|ui| {
                        if !current && !branch.occupied {
                            let label = text!("Переключиться…");
                            let button = ui.add_enabled(ready, egui::Button::new(label));
                            ui.ctx().accesskit_node_builder(button.id, |node| {
                                node.set_label(format!("{label} · {}", branch.name));
                            });
                            if button.clicked() {
                                self.confirm = Some(view.request(Change::Switch(branch.clone())));
                            }
                        }
                        let line = if branch.occupied {
                            format!("{} · {}", branch.name, Issue::Occupied.message())
                        } else if current {
                            format!("{} · {}", branch.name, text!("Текущая ветка"))
                        } else {
                            branch.name.clone()
                        };
                        ui.add(egui::Label::new(&line).truncate())
                            .on_hover_text(line);
                    });
                }
            });
    }
}
