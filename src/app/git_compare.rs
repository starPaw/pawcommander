//! A paired view of immutable trees. Both read-only columns belong to this
//! dialog and never dispatch a filesystem, shell or branch-changing action.
mod panel;

use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse, Phase},
    PawCommander,
};
use crate::{
    git_compare::{Error, Page, Row, Session},
    git_history::Preview,
    i18n::text,
    shortcuts::Command,
};
use eframe::egui;
use std::path::PathBuf;

pub(super) struct BranchComparison {
    folder: PathBuf,
    fields: [String; 2],
    view: Option<(Session, Page)>,
    detail: Option<(Row, Option<Preview>)>,
    task: Phase<Result<Reply, Error>>,
    notice: Option<String>,
}

enum Reply {
    Listing(Session, Page),
    File(Row, Option<Preview>),
}

#[derive(Clone, Copy)]
enum Intent {
    Close,
    Cancel,
    Compare,
    Swap,
    Toggle,
    Up,
    Previous,
    Next,
    Open(usize, usize),
    Back,
}

impl Error {
    fn message(self) -> &'static str {
        match self {
            Self::NoRepository => text!("Папка не принадлежит рабочей копии Git."),
            Self::Revision(0) => {
                text!("Слева укажите существующую ветку, метку или однозначный SHA коммита.")
            }
            Self::Revision(_) => {
                text!("Справа укажите существующую ветку, метку или однозначный SHA коммита.")
            }
            Self::Read => {
                text!("Не удалось прочитать объекты Git. Проверьте доступность локальной истории.")
            }
            Self::Depth => text!("Достигнут предел вложенности дерева Git."),
            Self::Cancelled => text!("Операция остановлена"),
        }
    }
}

impl PawCommander {
    pub(super) fn open_git_comparison(&mut self, ctx: &egui::Context) {
        if self.comparison.is_some() || self.conflict_open() {
            return;
        }
        let Some(folder) = self.tab().path.local() else {
            return;
        };
        self.open_git_comparison_at(folder.to_owned(), ctx);
    }

    pub(super) fn open_git_comparison_at(&mut self, folder: PathBuf, ctx: &egui::Context) {
        let dialog = BranchComparison::start(folder, ctx);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::CompareGit(Box::new(dialog)),
            ctx.memory(|m| m.focused()),
            ctx,
        ));
    }
}

impl BranchComparison {
    fn start(folder: PathBuf, ctx: &egui::Context) -> Self {
        let mut dialog = Self {
            folder,
            fields: ["HEAD".into(), String::new()],
            view: None,
            detail: None,
            task: Phase::Ready,
            notice: None,
        };
        dialog.load(None, ctx);
        dialog
    }

    fn load(&mut self, labels: Option<[String; 2]>, ctx: &egui::Context) {
        let folder = self.folder.clone();
        self.task = Phase::start(ctx, move |progress| {
            let stop = || progress.check_cancelled().is_err();
            Ok(Session::start(&folder, labels, &stop).and_then(|session| {
                let page = session.read(&stop)?;
                Ok(Reply::Listing(session, page))
            }))
        });
    }

    pub(super) fn poll(&mut self) {
        self.task.poll();
        if matches!(self.task, Phase::Ready | Phase::Running(_)) {
            return;
        }
        let result = std::mem::replace(&mut self.task, Phase::Ready);
        match result {
            Phase::Finished(Ok(Reply::Listing(session, page))) => {
                self.fields.clone_from(&session.labels);
                self.view = Some((session, page));
                self.detail = None;
            }
            Phase::Finished(Ok(Reply::File(row, preview))) => self.detail = Some((row, preview)),
            Phase::Finished(Err(error)) => self.notice = Some(error.message().into()),
            Phase::Failed(error) => self.notice = Some(error.message(Command::CompareGit.label())),
            _ => self.notice = Some(text!("Операция остановлена").into()),
        }
    }

    fn apply(&mut self, intent: Intent, ctx: &egui::Context) {
        self.notice = None;
        match intent {
            Intent::Compare => return self.load(Some(self.fields.clone()), ctx),
            Intent::Cancel => {
                self.task = Phase::Ready;
                self.notice = Some(text!("Операция остановлена").into());
                return;
            }
            Intent::Back => {
                self.detail = None;
                return;
            }
            _ => {}
        }
        let Some((current, page)) = &self.view else {
            return;
        };
        let mut session = current.clone();
        match intent {
            Intent::Swap => session.swap(),
            Intent::Toggle => session.filter(),
            Intent::Up if session.levels.len() > 1 => {
                session.levels.pop();
            }
            Intent::Previous => {
                let Some(level) = session.levels.last_mut().filter(|l| l.pages.len() > 1) else {
                    return;
                };
                level.pages.pop();
            }
            Intent::Next => {
                let Some(next) = page.next else {
                    return;
                };
                let Some(level) = session.levels.last_mut() else {
                    return;
                };
                level.pages.push(next);
            }
            Intent::Open(index, side) => {
                let Some(row) = page.rows.get(index) else {
                    return;
                };
                if let Some(folder) = row.folder(side) {
                    if let Err(error) = session.enter(folder) {
                        self.notice = Some(error.message().into());
                        return;
                    }
                } else {
                    let row = row.clone();
                    self.task = Phase::start(ctx, move |progress| {
                        let content =
                            session.compare(&row, &|| progress.check_cancelled().is_err());
                        Ok(content.map(|preview| Reply::File(row, preview)))
                    });
                    return;
                }
            }
            _ => return,
        }
        self.task = Phase::start(ctx, move |progress| {
            let page = session.read(&|| progress.check_cancelled().is_err());
            Ok(page.map(|page| Reply::Listing(session, page)))
        });
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::unique("git-compare")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(310.0, 1020.0));
            ui.horizontal_wrapped(|ui| {
                ui.heading(Command::CompareGit.label());
                ui.weak(text!("Только чтение · объекты Git"));
                if ui.button(text!("Закрыть")).clicked() {
                    action = Some(Intent::Close);
                }
            });
            if let Some(notice) = &self.notice {
                ui.label(notice);
            }
            if matches!(self.task, Phase::Running(_)) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(text!("Читаем деревья Git…"));
                    if ui.button(text!("Остановить")).clicked() {
                        action = Some(Intent::Cancel);
                    }
                });
                return;
            }
            if let Some(intent) = self.content(ui) {
                action = Some(intent);
            }
        });
        if modal.should_close() || matches!(action, Some(Intent::Close)) {
            return ComparisonResponse::Close;
        }
        if let Some(intent) = action {
            self.apply(intent, ctx);
        }
        ComparisonResponse::Open
    }
}
