use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse},
    PawCommander,
};
use crate::{
    i18n::text,
    operations::Cancellation,
    preview::pdf_builder::{self, Page, Plan, Problem, Saved, DIMENSIONS},
    vfs::Location,
};
use eframe::egui;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

struct Row {
    index: usize,
    include: bool,
    label: String,
    pixels: Option<Vec<u8>>,
    texture: Option<egui::TextureHandle>,
}
impl Row {
    fn preview(&mut self, ui: &mut egui::Ui) {
        if let Some(data) = self.pixels.take() {
            let image = egui::ColorImage::from_rgba_unmultiplied(DIMENSIONS, &data);
            self.texture = Some(ui.ctx().load_texture(
                format!("pdf-sheet-{}", self.index),
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
        if let Some(tex) = &self.texture {
            ui.image((tex.id(), egui::vec2(52.0, 68.0)));
        }
    }
}

enum Update {
    Progress(usize),
    Loaded(Plan, Vec<Page>),
    Done(Saved),
    Error(Problem),
}

struct Job {
    stop: Cancellation,
    queue: mpsc::Receiver<Update>,
    done: usize,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.request();
    }
}

pub(super) struct Builder {
    folder: PathBuf,
    inputs: Vec<PathBuf>,
    job: Option<Job>,
    plan: Option<Plan>,
    rows: Vec<Row>,
    sequence: String,
    name: String,
    error: Option<Problem>,
    output: Option<Saved>,
}

impl PawCommander {
    pub(super) fn open_pdf_builder(&mut self, ctx: &egui::Context) {
        if self.comparison.is_some() || self.conflict_open() {
            return;
        }
        let Some(folder) = self.tab().path.local() else {
            return;
        };
        let Some(inputs) = self
            .selected()
            .iter()
            .map(|item| item.local().map(Path::to_owned))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        if inputs.is_empty() {
            return;
        }
        let mut builder = Builder {
            folder: folder.to_owned(),
            inputs,
            job: None,
            plan: None,
            rows: Vec::new(),
            sequence: String::new(),
            name: "Combined.pdf".into(),
            error: None,
            output: None,
        };
        builder.inspect(ctx);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::PdfBuilder(Box::new(builder)),
            None,
            ctx,
        ));
    }
}

impl Builder {
    fn launch(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(&Cancellation, &dyn Fn(usize)) -> Result<Update, Problem> + Send + 'static,
    ) {
        self.error = None;
        let (send, queue) = mpsc::channel();
        let stop = Cancellation::default();
        let token = stop.clone();
        let ctx = ctx.clone();
        let started = thread::Builder::new()
            .name("pawcommander-build-pdf".into())
            .spawn(move || {
                let report = |update| {
                    if send.send(update).is_err() {
                        token.request();
                    }
                    ctx.request_repaint();
                };
                let result = work(&token, &|done| report(Update::Progress(done)));
                report(result.unwrap_or_else(Update::Error));
            });
        if started.is_ok() {
            self.job = Some(Job {
                stop,
                queue,
                done: 0,
            });
        } else {
            self.error = Some(Problem::Helper);
        }
    }

    fn inspect(&mut self, ctx: &egui::Context) {
        let dir = self.folder.clone();
        let files = self.inputs.clone();
        self.launch(ctx, move |stop, progress| {
            pdf_builder::inspect(&dir, &files, stop, progress)
                .map(|(plan, pages)| Update::Loaded(plan, pages))
        })
    }

    fn save(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.plan.clone() else {
            return;
        };
        let name = self.name.clone();
        let order = self
            .rows
            .iter()
            .filter_map(|row| row.include.then_some(row.index))
            .collect();
        self.launch(ctx, move |stop, progress| {
            plan.save(order, &name, stop, progress).map(Update::Done)
        });
    }

    pub(super) fn poll(&mut self) {
        let Some(job) = &mut self.job else {
            return;
        };
        loop {
            match job.queue.try_recv() {
                Ok(Update::Progress(done)) => {
                    job.done = done;
                    continue;
                }
                Ok(Update::Loaded(plan, pages)) => {
                    self.plan = Some(plan);
                    self.rows = pages
                        .into_iter()
                        .enumerate()
                        .map(|(index, page)| {
                            let path = &self.inputs[page.file];
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            Row {
                                index,
                                include: true,
                                label: crate::tr_format!(
                                    "{name} · page {page}",
                                    name = name,
                                    page = page.number
                                ),
                                pixels: Some(page.pixels),
                                texture: None,
                            }
                        })
                        .collect();
                }
                Ok(Update::Done(saved)) => self.output = Some(saved),
                Ok(Update::Error(error)) => self.error = Some(error),
                Err(mpsc::TryRecvError::Disconnected) => self.error = Some(Problem::Helper),
                Err(mpsc::TryRecvError::Empty) => return,
            }
            self.job = None;
            return;
        }
    }

    pub(super) fn working(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn stop(&self) -> bool {
        if let Some(job) = &self.job {
            job.stop.request();
            true
        } else {
            false
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, file_work: bool) -> ComparisonResponse {
        let modal = egui::Modal::new(egui::Id::unique("pdf-builder"))
            .show(ctx, |ui| self.content(ui, ctx, file_work));
        if (modal.inner || modal.should_close()) && !self.stop() {
            if let Some(saved) = self.output.take() {
                return ComparisonResponse::RevealItem(Location::Local(saved.path));
            }
            return ComparisonResponse::Close;
        }
        ComparisonResponse::Open
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, file_work: bool) -> bool {
        ui.set_width((ctx.content_rect().width() - 56.0).clamp(280.0, 760.0));
        ui.heading(text!("Конструктор PDF"));
        ui.label(egui::RichText::new(self.folder.to_string_lossy()).weak());
        if let Some(saved) = &self.output {
            ui.label(crate::tr_format!(
                "PDF saved and verified · {pages} pages",
                pages = saved.pages
            ));
            ui.label(saved.path.to_string_lossy().as_ref());
            if saved.cleanup_warning {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    text!("PDF сохранён. Проверьте временные файлы в папке назначения."),
                );
            }
            return ui.button(text!("Показать сохранённый PDF")).clicked();
        }
        if let Some(job) = &self.job {
            ctx.request_repaint_after(Duration::from_millis(100));
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                if job.stop.is_requested() {
                    ui.label(text!("Останавливаем сборку PDF…"));
                } else {
                    let total = self.inputs.len();
                    if job.done < total {
                        ui.label(crate::tr_format!(
                            "Reading {file} of {total} · {name}",
                            file = job.done + 1,
                            total = total,
                            name = self.inputs[job.done]
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                        ));
                    } else if job.done == total {
                        ui.label(text!("Собираем и проверяем страницы PDF…"));
                    } else {
                        ui.label(text!("Записываем и сверяем данные PDF…"));
                    }
                    if ui.button(text!("Остановить")).clicked() {
                        job.stop.request();
                    }
                }
            });
            return false;
        }
        if let Some(error) = self.error {
            ui.colored_label(ui.visuals().error_fg_color, error.label());
            if error == Problem::Unconfirmed {
                ui.label(&self.name);
                return ui.button(text!("Закрыть")).clicked();
            }
        }
        if self.plan.is_none() {
            if ui.button(text!("Прочитать файлы заново")).clicked() {
                self.inspect(ctx);
            }
            return ui.button(text!("Закрыть")).clicked();
        }
        ui.small(text!("Отметьте нужные страницы. Аннотации, формы и подписи не сохраняются. Длинная сторона фото ограничена 4096 пикселями."));
        if self.inputs.iter().any(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        }) {
            ui.colored_label(ui.visuals().warn_fg_color,text!("Текст, закрытый аннотациями, может стать видимым в новом PDF. Проверьте копию перед отправкой."));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Все страницы")).clicked() {
                for row in &mut self.rows {
                    row.include = true;
                }
            }
            if ui.button(text!("Снять все отметки")).clicked() {
                for row in &mut self.rows {
                    row.include = false;
                }
            }
            if ui.button(text!("Обратный порядок")).clicked() {
                self.rows.reverse();
            }
            ui.label(crate::tr_format!(
                "Pages selected: {selected}/{total}",
                selected = self.rows.iter().filter(|row| row.include).count(),
                total = self.rows.len()
            ));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(text!("Номера строк"));
            ui.add(
                egui::TextEdit::singleline(&mut self.sequence)
                    .id(egui::Id::unique("pdf-builder-sequence"))
                    .char_limit(2048)
                    .hint_text("4, 2-3, 1"),
            );
            if ui.button(text!("Выбрать в этом порядке")).clicked() {
                match pdf_builder::sequence(&self.sequence, self.rows.len()) {
                    Ok(order) => {
                        let mut rank = vec![usize::MAX; self.rows.len()];
                        for (position, index) in order.into_iter().enumerate() {
                            rank[self.rows[index].index] = position;
                        }
                        for row in &mut self.rows {
                            row.include = rank[row.index] != usize::MAX;
                        }
                        self.rows.sort_by_key(|row| rank[row.index]);
                        self.sequence.clear();
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
        });
        self.thumbnails(ui, ctx);
        ui.horizontal_wrapped(|ui| {
            ui.label(text!("Новый PDF"));
            // Clearing the banner above must not change the focused editor's ID.
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.name)
                        .id(egui::Id::unique("pdf-builder-name")),
                )
                .changed()
            {
                self.error = None;
            }
        });
        let name_valid = pdf_builder::valid_name(&self.name);
        if !name_valid {
            ui.colored_label(ui.visuals().error_fg_color, Problem::Name.label());
        }
        if file_work {
            ui.label(text!(
                "Дождитесь завершения файловой операции, затем сохраните PDF."
            ));
        }
        let can_save = self.sequence.trim().is_empty()
            && !file_work
            && name_valid
            && self.rows.iter().any(|row| row.include);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    can_save,
                    egui::Button::new(text!("Сохранить отдельный PDF")),
                )
                .clicked()
            {
                self.save(ctx);
            }
            ui.button(text!("Закрыть")).clicked()
        })
        .inner
    }

    fn thumbnails(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let count = self.rows.len();
        let mut swap = None;
        let scroll_height = (ctx.content_rect().height() - 390.0).clamp(80.0, 425.0);
        egui::ScrollArea::vertical()
            .id_salt("builder-pages")
            .min_scrolled_height(scroll_height)
            .max_height(scroll_height)
            .show_rows(ui, 72.0, count, |ui, range| {
                for index in range {
                    let row = &mut self.rows[index];
                    ui.push_id(row.index, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_height(72.0);
                            ui.label((index + 1).to_string());
                            row.preview(ui);
                            if ui
                                .add_enabled(index > 0, egui::Button::new(text!("Выше")))
                                .clicked()
                            {
                                swap = Some((index, index - 1));
                            }
                            if ui
                                .add_enabled(index + 1 < count, egui::Button::new(text!("Ниже")))
                                .clicked()
                            {
                                swap = Some((index, index + 1));
                            }
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            ui.checkbox(&mut row.include, &row.label)
                                .on_hover_text(&row.label);
                        });
                    });
                }
            });
        if let Some((a, b)) = swap {
            self.rows.swap(a, b);
        }
    }
}
