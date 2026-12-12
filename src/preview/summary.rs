//! Explicit, local summaries for Quick Look. No automatic document analysis.
mod model;
mod pipeline;
mod source;

use super::{encoding::Codec, Fingerprint};
use crate::{i18n::text, operations::Cancellation};
use eframe::egui;
use model::OnDevice;
pub(crate) use model::{run, WORKER_ARG};
use pipeline::{Issue, Progress, Report, Scope};
use std::{path::Path, sync::mpsc, thread};

pub(super) struct Panel {
    job: Option<Job>,
    state: Stage,
}

enum Stage {
    Checking,
    Ready,
    Reading,
    Working(Progress),
    Finished(Report),
    Failed(Issue),
}

struct Job {
    stop: Cancellation,
    queue: mpsc::Receiver<Stage>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.request();
    }
}

impl Panel {
    pub(super) fn check(ctx: &egui::Context) -> Self {
        Self::start(ctx, Stage::Checking, |stop, _| {
            OnDevice::open(stop)?;
            Ok(Stage::Ready)
        })
    }

    fn generate(
        ctx: &egui::Context,
        path: &Path,
        expected: Fingerprint,
        codec: Option<Codec>,
    ) -> Self {
        let path = path.to_owned();
        Self::start(ctx, Stage::Reading, move |stop, update| {
            pipeline::execute(
                OnDevice::open,
                |cancel| source::read(&path, expected, codec, cancel, update),
                stop,
                update,
            )
            .map(Stage::Finished)
        })
    }

    fn start(
        ctx: &egui::Context,
        initial: Stage,
        work: impl FnOnce(&Cancellation, &dyn Fn(Progress)) -> Result<Stage, Issue> + Send + 'static,
    ) -> Self {
        let (sender, queue) = mpsc::channel();
        let stop = Cancellation::default();
        let token = stop.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        let result = thread::Builder::new()
            .name("pawcommander-summary".into())
            .spawn(move || {
                let publish = |state| {
                    if sender.send(state).is_err() {
                        token.request();
                    }
                    ctx.request_repaint_of(viewport);
                };
                let result = work(&token, &|progress| publish(Stage::Working(progress)));
                publish(result.unwrap_or_else(Stage::Failed));
            });
        if result.is_err() {
            return Self {
                job: None,
                state: Stage::Failed(Issue::Failed),
            };
        }
        Self {
            job: Some(Job { stop, queue }),
            state: initial,
        }
    }

    fn poll(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        loop {
            self.state = match job.queue.try_recv() {
                Ok(state) => state,
                Err(mpsc::TryRecvError::Disconnected) => Stage::Failed(Issue::Failed),
                Err(mpsc::TryRecvError::Empty) => return,
            };
            if !matches!(self.state, Stage::Working(_)) {
                self.job = None;
                return;
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        path: &Path,
        expected: Fingerprint,
        codec: Option<Codec>,
    ) -> bool {
        self.poll();
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            ui.heading(text!("Локальное резюме"));
            close = ui.button(text!("К документу")).clicked();
            if self.job.is_some() {
                ui.spinner();
                if ui.button(text!("Остановить")).clicked() {
                    self.job = None;
                    self.state = Stage::Failed(Issue::Cancelled);
                }
            }
        });
        if close {
            return true;
        }
        ui.small(text!("Только системная модель Apple на этом Mac. Документ и результат не отправляются в облако."));
        match &self.state {
            Stage::Checking => {
                ui.label(text!("Проверка локальной модели…"));
            }
            Stage::Ready => {
                ui.strong(text!("Модель на устройстве доступна."));
                ui.label(text!("До 160 страниц PDF или 512 КиБ исходного текста. Для резюме используем до 256 КиБ текста в UTF-8. Для сканов применяется локальный OCR."));
                ui.label(text!(
                    "Модель может ошибаться. Сверяйте важные детали с документом."
                ));
                if ui.button(text!("Составить резюме")).clicked() {
                    *self = Self::generate(ui.ctx(), path, expected, codec);
                }
            }
            Stage::Reading => {
                ui.label(text!("Читаем документ локально…"));
            }
            Stage::Working(progress) => {
                ui.label(match progress {
                    Progress::Reading { done, total } => crate::tr_format!(
                        "PDF pages read: {done}/{total}",
                        done = done,
                        total = total
                    ),
                    Progress::Writing { round, part, total } => crate::tr_format!(
                        "Summary pass {round} · part {part}/{total}",
                        round = round,
                        part = part,
                        total = total
                    ),
                    Progress::Finishing => text!("Готовим итоговое резюме…").to_owned(),
                });
            }
            Stage::Failed(reason) => {
                ui.colored_label(ui.visuals().warn_fg_color, reason.label());
                if ui.button(text!("Повторить проверку модели")).clicked() {
                    *self = Self::check(ui.ctx());
                }
            }
            Stage::Finished(report) => report.show(ui),
        }
        false
    }
}

impl Report {
    fn show(&self, ui: &mut egui::Ui) {
        if self.incomplete {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Неполное резюме. Учтена только часть материала."),
            );
        }
        ui.label(match self.scope {
            Scope::Text { bytes, total } => crate::tr_format!(
                "Source bytes read: {bytes}/{total}",
                bytes = bytes,
                total = total
            ),
            Scope::Pdf {
                pages,
                total,
                optical,
                blank,
            } => crate::tr_format!(
                "Pages read: {pages}/{total} · OCR: {optical} · no readable text: {blank}",
                pages = pages,
                total = total,
                optical = optical,
                blank = blank
            ),
        });
        if self.clipped {
            ui.weak(text!("Часть текста не вошла из-за ограничения размера."));
        }
        if self.notes_shortened {
            ui.weak(text!("Некоторые промежуточные ответы пришлось сократить."));
        }
        if self.limited_language {
            ui.weak(text!("Не все языки доступны для распознавания сканов."));
        }
        if let Some(issue) = self.failure {
            ui.weak(issue.label());
        }
        ui.small(text!(
            "Модель может ошибаться. Сверяйте важные детали с документом."
        ));
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("summary-result")
            .show(ui, |ui| {
                ui.add(egui::Label::new(&self.text).selectable(true).wrap());
            });
    }
}

impl Issue {
    fn label(self) -> &'static str {
        match self{
            Self::Missing=>text!("В этой сборке нет системной модели. Нужна сборка с SDK macOS 26 или новее."),
            Self::System=>text!("Для локальных резюме нужна macOS 26 или новее."),
            Self::Device=>text!("Этот Mac не поддерживает локальную модель Apple Intelligence."),
            Self::Disabled=>text!("Apple Intelligence отключён. Включите его в системных настройках, если хотите использовать локальные резюме."),
            Self::NotReady=>text!("Модель ещё не готова. Проверьте состояние Apple Intelligence в системных настройках."),
            Self::Language=>text!("Системная модель не поддерживает язык документа или выбранный регион."),
            Self::Context=>text!("Фрагмент не помещается в контекст системной модели."),
            Self::Declined=>text!("Системная модель отказалась составить резюме этого текста."),
            Self::Failed=>text!("Не удалось получить ответ от локальной модели."),
            Self::Timeout=>text!("Время ожидания локальной модели истекло."),
            Self::Unreadable=>text!("Не удалось прочитать локальный документ."),
            Self::Changed=>super::ocr::Problem::Changed.label(),
            Self::Decoding=>text!("Проверьте кодировку текста в окне быстрого просмотра."),
            Self::Empty=>text!("В прочитанной части документа нет текста для резюме."),
            Self::Page(super::ocr::Problem::NotLocal)=>text!("Для резюме откройте копию на локальном диске."),
            Self::Page(reason)=>reason.label(),
            Self::Cancelled=>text!("Создание резюме остановлено."),
        }
    }
}
