use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    i18n::{
        display::{integer, macos_path},
        key, text,
    },
    name_match::normalize,
    operations::Cancellation,
    vfs::{
        folder_rules::file_macros::{Plan, Recipe, Step, MAX_SAVED, MAX_STEPS},
        Location,
    },
};
use eframe::egui;
use std::sync::mpsc;

enum Event {
    Started(Cancellation),
    Completed(usize, Option<String>, Option<Location>),
    End(Option<String>),
}
#[derive(Default)]
struct Report {
    lines: Vec<String>,
    completed: usize,
    stop: Option<Cancellation>,
    problem: Option<String>,
}

#[derive(Default)]
pub(super) struct Library {
    pub(super) saved: Vec<Recipe>,
    running: Option<mpsc::Receiver<Event>>,
    report: Report,
}

impl Library {
    pub(super) fn restore(saved: Vec<Recipe>) -> Self {
        let mut library = Self::default();
        for recipe in saved.into_iter().take(MAX_SAVED) {
            let _ = library.save(recipe);
        }
        library
    }

    fn save(&mut self, recipe: Recipe) -> Result<(), &'static str> {
        if !recipe.valid() {
            return Err(text!(
                "Укажите название до 64 символов и запишите хотя бы одно действие."
            ));
        }
        if self.saved.len() >= MAX_SAVED {
            return Err(text!("Сохранено 32 макроса. Удалите один из них."));
        }
        if self
            .saved
            .iter()
            .any(|other| normalize(&recipe.title) == normalize(&other.title))
        {
            return Err(text!("Макрос с таким названием уже есть."));
        }
        self.saved.push(recipe);
        Ok(())
    }

    fn blank(&self) -> Recipe {
        let title = (1..)
            .map(|i| format!("{} {i}", text!("Макрос")))
            .find(|title| {
                self.saved
                    .iter()
                    .all(|other| normalize(title) != normalize(&other.title))
            })
            .unwrap();
        Recipe {
            title,
            steps: Vec::new(),
        }
    }

    fn start(&mut self, plan: &Plan) -> mpsc::Sender<Event> {
        let (send, receive) = mpsc::channel();
        self.running = Some(receive);
        self.report = Report {
            lines: describe(plan),
            ..Report::default()
        };
        send
    }

    fn poll(&mut self) -> Vec<Location> {
        let mut moved = Vec::new();
        while let Some(rx) = &self.running {
            match rx.try_recv() {
                Ok(Event::Started(cancel)) => self.report.stop = Some(cancel),
                Ok(Event::Completed(index, digest, source)) => {
                    if let Some(line) = self.report.lines.get_mut(index) {
                        if let Some(digest) = digest {
                            line.push_str(&format!(" · SHA-256 {digest}"))
                        }
                        self.report.completed = index + 1;
                    }
                    moved.extend(source);
                }
                Ok(Event::End(problem)) => {
                    self.report.problem = problem;
                    self.report.stop = None;
                    self.running = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.report.problem = Some(
                        text!("Задание снято с очереди или прервано. Проверьте историю.").into(),
                    );
                    self.report.stop = None;
                    self.running = None;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        moved
    }

    fn show_report(&self, ui: &mut egui::Ui, height: f32) {
        let report = &self.report;
        ui.strong(summary(report.completed, report.lines.len()));
        if let Some(problem) = &report.problem {
            ui.colored_label(ui.visuals().error_fg_color, problem);
            ui.label(text!(
                "Завершённые шаги сохранены. Перед повтором проверьте файлы и историю операций."
            ));
        }
        if let Some(cancel) = &report.stop {
            if ui
                .add_enabled(
                    !cancel.is_requested(),
                    egui::Button::new(text!("Остановить макрос")),
                )
                .clicked()
            {
                cancel.request()
            }
        } else if self.running.is_some() {
            ui.label(text!("Макрос ожидает в очереди."));
        }
        lines(ui, height, &report.lines, Some(report.completed));
    }
}

fn describe(plan: &Plan) -> Vec<String> {
    plan.actions
        .iter()
        .map(|action| {
            let (source, target) = plan.paths(action);
            let mut label = format!(
                "{}. {} · {}",
                action.number,
                action.step.label(),
                macos_path(&source)
            );
            if source != target {
                label.push_str(&format!(" -> {}", macos_path(&target)))
            } else if action.unchanged() {
                label.push_str(&format!(" · {}", text!("Без изменений")))
            }
            label
        })
        .collect()
}

fn summary(done: usize, total: usize) -> String {
    format!(
        "{} {} / {}",
        text!("Выполнено действий макроса"),
        integer(done),
        integer(total)
    )
}

fn lines(ui: &mut egui::Ui, height: f32, lines: &[String], completed: Option<usize>) {
    let h = ui
        .text_style_height(&egui::TextStyle::Body)
        .max(ui.spacing().interact_size.y);
    egui::ScrollArea::both()
        .id_salt(("macro-rows", completed.is_some()))
        .max_height(height)
        .show_rows(ui, h, lines.len(), |ui, range| {
            for i in range {
                let label = match completed {
                    None => lines[i].clone(),
                    Some(done) => format!(
                        "{} · {}",
                        if i < done {
                            text!("Завершено")
                        } else {
                            text!("Не завершено")
                        },
                        lines[i]
                    ),
                };
                ui.add(egui::Label::new(&label).extend().selectable(true))
                    .on_hover_text(label);
            }
        });
}

pub(super) struct Browser {
    selected: Vec<Location>,
    panes: [Option<Location>; 2],
    draft: Recipe,
    recording: bool,
    saved: Option<usize>,
    removing: bool,
    message: Option<String>,
    phase: Phase<Plan>,
    rows: Vec<String>,
    reviewed: bool,
    last: bool,
}

impl Browser {
    fn new(selected: Vec<Location>, panes: [Option<Location>; 2], library: &Library) -> Self {
        let saved = library.saved.first().cloned();
        Self {
            selected,
            panes,
            saved: saved.as_ref().map(|_| 0),
            draft: saved.unwrap_or_else(|| library.blank()),
            recording: false,
            removing: false,
            message: None,
            phase: Phase::Ready,
            rows: Vec::new(),
            reviewed: false,
            last: library.running.is_some(),
        }
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
        if self.rows.is_empty()
            && let Phase::Finished(plan) = &self.phase
        {
            self.rows = describe(plan);
        }
    }

    fn preview(&mut self, ctx: &egui::Context) {
        let selected = self.selected.clone();
        let panes = self.panes.clone();
        let steps = self.draft.steps.clone();
        self.rows.clear();
        self.message = None;
        self.reviewed = false;
        self.phase = Phase::start(ctx, move |progress| {
            Plan::build(selected, panes, &steps, &progress.cancellation())
        });
    }

    fn edit(&mut self, ui: &mut egui::Ui, library: &mut Library, height: f32) {
        if self.removing {
            ui.label(format!(
                "{} · {}",
                text!("Удалить сохранённый макрос?"),
                self.draft.title
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Отмена")).clicked() {
                    self.removing = false
                }
                if ui.button(text!("Удалить макрос")).clicked() {
                    if let Some(index) = self.saved.take() {
                        library.saved.remove(index);
                    }
                    self.draft = library.blank();
                    self.message = None;
                    self.removing = false;
                }
            });
            return;
        }
        if !self.recording {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("saved-macros")
                    .selected_text(&self.draft.title)
                    .show_ui(ui, |ui| {
                        for (i, preset) in library.saved.iter().enumerate() {
                            if ui
                                .selectable_label(Some(i) == self.saved, &preset.title)
                                .clicked()
                            {
                                self.draft = preset.clone();
                                self.saved = Some(i);
                                self.message = None;
                            }
                        }
                    });
                if ui.button(text!("Записать макрос")).clicked() {
                    self.draft = library.blank();
                    self.saved = None;
                    self.recording = true;
                    self.message = None;
                }
                if self.saved.is_some() {
                    if ui.button(text!("Изменить копию")).clicked() {
                        self.draft.title = library.blank().title;
                        self.saved = None;
                        self.recording = true;
                        self.message = None;
                    }
                    if ui.button(text!("Удалить макрос…")).clicked() {
                        self.removing = true
                    }
                }
            });
        }
        if self.saved.is_none() {
            ui.horizontal_wrapped(|ui| {
                let title = ui.label(text!("Название макроса"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.title)
                        .char_limit(64)
                        .desired_width(200.0),
                )
                .labelled_by(title.id);
                if self.recording {
                    if ui.button(text!("Завершить запись")).clicked() {
                        self.recording = false
                    }
                } else if !self.draft.steps.is_empty() {
                    if ui.button(text!("Продолжить запись")).clicked() {
                        self.recording = true;
                        self.message = None;
                    }
                    if ui.button(text!("Сохранить макрос")).clicked() {
                        self.draft.title = self.draft.title.trim().into();
                        match library.save(self.draft.clone()) {
                            Ok(()) => {
                                self.saved = Some(library.saved.len() - 1);
                                self.message = Some(text!("Макрос сохранён.").into());
                            }
                            Err(reason) => self.message = Some(reason.into()),
                        }
                    }
                }
            });
        }
        if self.recording {
            ui.strong(text!("Запись действий без выполнения"));
            ui.horizontal_wrapped(|ui| {
                for op in Step::ALL {
                    if ui
                        .add_enabled(
                            self.draft.steps.len() < MAX_STEPS,
                            egui::Button::new(op.label()),
                        )
                        .clicked()
                    {
                        self.draft.steps.push(op)
                    }
                }
                if ui
                    .add_enabled(
                        !self.draft.steps.is_empty(),
                        egui::Button::new(text!("Убрать последний шаг")),
                    )
                    .clicked()
                {
                    self.draft.steps.pop();
                }
            });
        }
        if let Some(message) = &self.message {
            ui.label(message);
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("recorded-steps")
            .max_height(height.min(185.0))
            .show(ui, |ui| {
                for (i, step) in self.draft.steps.iter().enumerate() {
                    ui.label(format!("{}. {}", i + 1, step.label()));
                }
            });
        if !self.recording
            && ui
                .add_enabled(
                    !self.draft.steps.is_empty()
                        && !self.selected.is_empty()
                        && library.running.is_none(),
                    egui::Button::new(text!("План для выделения")),
                )
                .clicked()
        {
            self.preview(ui.ctx());
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, library: &mut Library) -> (bool, bool) {
        let mut run = false;
        let mut close = false;
        let size = ui.ctx().content_rect().size();
        ui.set_width((size.x - 52.0).clamp(280.0, 806.0));
        let height = (size.y - 350.0).clamp(100.0, 395.0);
        ui.heading(text!("Макросы"));
        if self.last {
            library.show_report(ui, height);
            if ui.button(text!("Назад")).clicked() {
                self.last = false;
            }
        } else {
            match &mut self.phase {
                Phase::Ready => {
                    ui.label(text!("Выберите действия в режиме записи. Сохраняются только название и команды. Для другого набора выделите файлы и откройте макрос заново."));
                    ui.label(text!("После копирования следующие действия применяются к копиям. Перемещение между разными томами отключено."));
                    ui.strong(format!(
                        "{} {}",
                        text!("Входных файлов"),
                        integer(self.selected.len())
                    ));
                    self.edit(ui, library, height);
                    if !self.recording
                        && !library.report.lines.is_empty()
                        && ui.button(text!("Последний запуск")).clicked()
                    {
                        self.last = true;
                    }
                }
                Phase::Running(worker) => {
                    show_progress_with_stop(
                        ui,
                        worker,
                        key!("Строим план макроса…"),
                        key!("Остановка…"),
                    );
                    if ui.button(text!("Остановить")).clicked() {
                        worker.progress.cancel.request()
                    }
                }
                Phase::Failed(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error.message(text!("Макросы")));
                    if ui.button(text!("Назад")).clicked() {
                        self.phase = Phase::Ready;
                    }
                }
                Phase::Stopped => {
                    ui.label(text!("Предпросмотр остановлен"));
                    if ui.button(text!("Назад")).clicked() {
                        self.phase = Phase::Ready;
                    }
                }
                Phase::Finished(plan) => {
                    ui.strong(format!(
                        "{} · {} {} · {} {}",
                        self.draft.title,
                        text!("Входных файлов"),
                        integer(plan.input_count()),
                        text!("Действий"),
                        integer(plan.actions.len())
                    ));
                    lines(ui, height, &self.rows, None);
                    ui.label(text!("Замена отключена. При остановке уже выполненные действия останутся в силе."));
                    ui.checkbox(&mut self.reviewed, text!("Я проверил все шаги и пути"));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(text!("Назад")).clicked() {
                            self.phase = Phase::Ready;
                        }
                        run = ui
                            .add_enabled(
                                self.reviewed && library.running.is_none(),
                                egui::Button::new(text!("Выполнить макрос")),
                            )
                            .clicked();
                    });
                }
            }
        }
        if !matches!(self.phase, Phase::Running(_)) {
            close = ui.button(text!("Закрыть")).clicked()
        }
        (close, run)
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        library: &mut Library,
    ) -> ComparisonResponse {
        let modal = egui::Modal::new(egui::Id::unique("file-macros"))
            .show(ctx, |ui| self.content(ui, library));
        if modal.should_close() || modal.inner.0 {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
            } else {
                return ComparisonResponse::Close;
            }
        } else if modal.inner.1
            && self.reviewed
            && library.running.is_none()
            && let Phase::Finished(plan) = std::mem::replace(&mut self.phase, Phase::Ready)
        {
            return ComparisonResponse::RunMacro(Box::new(plan));
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn open_file_macros(&mut self, ctx: &egui::Context) {
        if self.comparison.is_some() || self.conflict_open() || self.volumes.ejecting() {
            return;
        }
        let current = Some(self.tab().path.clone());
        let other = self
            .settings
            .split
            .then(|| self.panes[1 - self.active].tab().path.clone());
        let browser = Browser::new(self.selected(), [current, other], &self.file_macros);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::FileMacros(Box::new(browser)),
            None,
            ctx,
        ));
    }

    pub(super) fn poll_file_macros(&mut self) {
        for moved in self.file_macros.poll() {
            self.file_shelf.record_moved(moved, Vec::new());
        }
    }

    pub(super) fn enqueue_file_macro(&mut self, ctx: &egui::Context, plan: Plan) {
        let label = text!("Макросы");
        let description = format!(
            "{} · {} {}",
            label,
            text!("Входных файлов"),
            integer(plan.input_count())
        );
        let sender = self.file_macros.start(&plan);
        let wake = ctx.clone();
        self.start_typed_stoppable_job(ctx, label, description, move |progress| {
            let _ = sender.send(Event::Started(progress.cancellation()));
            wake.request_repaint();
            let mut completed = 0;
            let outcome = plan.execute(progress, |index, digest, moved| {
                completed = index + 1;
                let _ = sender.send(Event::Completed(index, digest, moved));
                wake.request_repaint();
            });
            let _ = sender.send(Event::End(
                outcome.as_ref().err().map(crate::i18n::file_error),
            ));
            wake.request_repaint();
            outcome.map(|()| summary(completed, plan.actions.len()))
        });
    }
}
