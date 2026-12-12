mod editor;

use super::{
    comparison::{show_progress, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase},
    PawCommander,
};
use crate::{
    i18n::{key, text},
    shortcuts::Command,
    vfs::{
        project_templates::{problem, Library, Plan, Template},
        Location,
    },
};
use eframe::egui::{self, Key};

const KEY: &str = "pawcommander.project_templates.v1";

pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Library {
    Library::load(
        storage
            .and_then(|storage| storage.get_string(KEY))
            .as_deref(),
    )
}
pub(super) fn save(storage: &mut dyn eframe::Storage, library: &Library) {
    if let Some(value) = library.saved() {
        storage.set_string(KEY, value);
    }
}

enum Pending {
    Load(Option<usize>),
    Overwrite,
    RemoveTemplate(usize),
    RemoveNode,
    Close,
}

pub(super) struct Projects {
    folder: Location,
    draft: Template,
    project: String,
    date: String,
    selected: usize,
    focus_project: bool,
    focus_component: bool,
    dirty: bool,
    pending: Option<Pending>,
    notice: Option<Result<String, String>>,
    phase: Phase<Box<Plan>>,
}

impl Projects {
    fn new(folder: Location, library: &mut Library) -> Self {
        let dirty = library.draft.is_some();
        let (draft, project) = library
            .draft
            .take()
            .unwrap_or_else(|| (Template::starter(), String::new()));
        Self {
            folder,
            draft,
            project,
            date: chrono::Local::now().format("%Y-%m-%d").to_string(),
            selected: 0,
            focus_project: true,
            focus_component: false,
            dirty,
            pending: None,
            notice: dirty.then(|| {
                Ok(text!("Восстановлен несохранённый шаблон. Проверьте папку назначения.").into())
            }),
            phase: Phase::Ready,
        }
    }

    fn keep_unsaved_draft(&self, library: &mut Library) {
        library.draft = self
            .dirty
            .then(|| (self.draft.clone(), self.project.clone()));
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    fn reset(&mut self, template: Option<&Template>) {
        self.draft = template.cloned().unwrap_or_else(Template::starter);
        self.dirty = false;
        self.selected = 0;
        self.focus_component = false;
        self.notice = None;
    }

    fn store(&mut self, library: &mut Library, replace: bool) {
        if !replace && library.find(&self.draft.title).is_some() {
            self.pending = Some(Pending::Overwrite);
            return;
        }
        match library.save(&self.draft, replace) {
            Ok(index) => {
                self.draft.title = library.entries()[index].title.clone();
                self.dirty = false;
                self.notice = Some(Ok(text!("Шаблон проекта сохранён.").into()));
            }
            Err(issue) => self.notice = Some(Err(problem(issue))),
        }
    }

    fn confirm(&mut self, library: &mut Library) -> bool {
        match self.pending.take() {
            Some(Pending::Load(target)) => {
                self.reset(target.map(|index| &library.entries()[index]))
            }
            Some(Pending::Overwrite) => self.store(library, true),
            Some(Pending::RemoveTemplate(index)) => {
                library.remove(index);
                self.dirty = true;
                self.notice = Some(Ok(
                    text!("Шаблон удалён. Дерево осталось в редакторе.").into()
                ));
            }
            Some(Pending::RemoveNode) => {
                self.selected = self.draft.remove(self.selected);
                self.dirty = true;
                self.notice = None;
            }
            Some(Pending::Close) => return true,
            None => {}
        }
        false
    }

    fn preview(&mut self, ctx: &egui::Context) {
        let folder = self.folder.clone();
        let draft = self.draft.clone();
        let project = self.project.clone();
        let date = self.date.clone();
        self.notice = None;
        self.phase = Phase::start(ctx, move |progress| {
            Plan::prepare(folder, &draft, &project, &date, progress).map(Box::new)
        });
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        library: &mut Library,
    ) -> ComparisonResponse {
        let mut close = false;
        let mut create = false;
        let mut review = false;
        let mut back = false;
        let mut reject = false;
        let mut accept = false;
        let modal = egui::Modal::new(egui::Id::unique("project-templates")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(280., 880.));
            ui.heading(Command::ProjectTemplates.label());
            let path = self.folder.display().escape_debug().to_string();
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(&path);
            if let Phase::Running(worker) = &mut self.phase {
                show_progress(ui, worker, key!("Проверяем проект…"));
                if ui.button(text!("Остановить")).clicked()
                    || ctx.input(|i| i.key_pressed(Key::Escape))
                {
                    worker.progress.cancel.request();
                }
                return;
            }
            if let Phase::Finished(plan) = &self.phase {
                let target = plan.target().display().escape_debug().to_string();
                ui.strong(text!("Новая папка проекта"));
                ui.add(egui::Label::new(&target).truncate().selectable(true))
                    .on_hover_text(&target);
                ui.small(text!(
                    "Занятые имена не заменяются. Остановка до публикации отменяет весь проект."
                ));
                if self.dirty {
                    ui.small(text!(
                        "Черновик можно открыть снова до выхода из приложения."
                    ));
                }
                let height = (ctx.content_rect().height() - 280.).clamp(92., 450.);
                editor::review(ui, plan.tree(), &mut self.selected, height);
                ui.horizontal_wrapped(|ui| {
                    create = ui.button(text!("Создать проект")).clicked();
                    back = ui.button(text!("К редактору")).clicked();
                    close = ui.button(text!("Отмена")).clicked();
                });
                return;
            }
            if let Phase::Failed(error) = &self.phase {
                self.notice = Some(Err(error.message(Command::ProjectTemplates.label())));
                self.phase = Phase::Ready;
            }
            if matches!(self.phase, Phase::Stopped) {
                self.notice = Some(Ok(text!("Проверка проекта остановлена.").into()));
                self.phase = Phase::Ready;
            }
            let height = (ctx.content_rect().height() - 176.).max(96.);
            egui::ScrollArea::vertical()
                .id_salt("project-template-form")
                .max_height(height)
                .show(ui, |ui| {
                    ui.add_enabled_ui(self.pending.is_none(), |ui| self.edit(ui, library));
                    if let Some(notice) = &self.notice {
                        match notice {
                            Ok(message) => {
                                ui.label(message);
                            }
                            Err(message) => {
                                ui.colored_label(ui.visuals().error_fg_color, message);
                            }
                        }
                    }
                });
            ui.separator();
            if let Some(action) = &self.pending {
                let question = match action {
                    Pending::Overwrite => text!("Заменить сохранённый шаблон с этим названием?"),
                    Pending::RemoveTemplate(_) => text!("Удалить шаблон из библиотеки?"),
                    Pending::RemoveNode => {
                        text!("Удалить элемент и всё его содержимое из шаблона?")
                    }
                    Pending::Load(_) | Pending::Close => {
                        text!("Отказаться от несохранённых изменений шаблона?")
                    }
                };
                ui.strong(question);
                ui.horizontal(|ui| {
                    accept = ui.button(text!("Подтвердить")).clicked();
                    reject = ui.button(text!("Назад")).clicked();
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    review = ui
                        .add_enabled(
                            !self.project.trim().is_empty(),
                            egui::Button::new(text!("Проверить проект")),
                        )
                        .clicked();
                    close = ui.button(text!("Закрыть")).clicked();
                });
            }
        });
        if matches!(self.phase, Phase::Running(_)) {
            return ComparisonResponse::Open;
        }
        let dismissed = modal.should_close();
        if self.pending.is_some() {
            if reject || dismissed {
                self.pending = None;
            } else if accept && self.confirm(library) {
                return ComparisonResponse::Close;
            }
        } else if back || dismissed && matches!(self.phase, Phase::Finished(_)) {
            self.phase = Phase::Ready;
        } else if close || dismissed {
            if !self.dirty {
                return ComparisonResponse::Close;
            }
            self.phase = Phase::Ready;
            self.pending = Some(Pending::Close);
        } else if create
            && let Phase::Finished(plan) = std::mem::replace(&mut self.phase, Phase::Ready)
        {
            self.keep_unsaved_draft(library);
            return ComparisonResponse::CreateProject(plan);
        } else if review {
            self.preview(ctx);
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn can_create_project(&self) -> bool {
        self.can_create_file() && self.tab().path.local().is_some()
    }

    pub(super) fn open_project_templates(&mut self, ctx: &egui::Context) {
        if self.comparison.is_none() && self.can_create_project() {
            let view = Projects::new(self.tab().path.clone(), &mut self.project_templates);
            self.comparison = Some(ComparisonDialog::new(
                ComparisonBody::Projects(Box::new(view)),
                None,
                ctx,
            ));
        }
    }

    pub(super) fn enqueue_project(&mut self, plan: Box<Plan>, ctx: &egui::Context) {
        self.start_typed_stoppable_job(
            ctx,
            text!("Создание проекта"),
            plan.target().display(),
            move |progress| plan.apply(progress),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_draft_survives_cancellation_without_persisting_its_text_or_old_destination() {
        let mut library = Library::default();
        let persisted = library.saved();
        let mut dialog = Projects::new(Location::Local("/source".into()), &mut library);
        dialog.draft.nodes[2].body = Some("private {name} {date}".into());
        dialog.project = "Sample".into();
        dialog.dirty = true;
        dialog.keep_unsaved_draft(&mut library);
        assert_eq!(library.saved(), persisted);
        let target = Location::Local("/elsewhere".into());
        let restored = Projects::new(target.clone(), &mut library);
        assert_eq!(restored.folder, target);
        assert_eq!(restored.draft, dialog.draft);
        assert_eq!(restored.project, dialog.project);
        assert!(restored.dirty && restored.notice.is_some());
        assert!(matches!(restored.phase, Phase::Ready));
        assert!(library.draft.is_none());
    }
}
