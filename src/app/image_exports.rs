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
    vfs::{
        image_exports::{self, Format, Options, Plan},
        Location,
    },
};
use eframe::egui;
use std::path::PathBuf;

pub(super) struct Browser {
    files: Vec<Location>,
    current: PathBuf,
    other: Option<PathBuf>,
    opposite: bool,
    options: Options,
    phase: Phase<Plan>,
    stopping: bool,
}

impl PawCommander {
    pub(super) fn open_image_export(&mut self, ctx: &egui::Context, private: bool) {
        if self.conflict_open() || self.comparison.is_some() || self.dialog.is_some() {
            return;
        }
        let files = self.selected();
        let Some(current) = self.tab().path.local().filter(|_| {
            (1..=image_exports::MAX_FILES).contains(&files.len())
                && files
                    .iter()
                    .all(|p| p.local().is_some_and(image_exports::supported))
        }) else {
            self.notice = Some((
                text!("Выберите от 1 до 16 локальных изображений из одной папки без ссылок.")
                    .into(),
                true,
            ));
            return;
        };
        let other = self
            .settings
            .split
            .then(|| self.panes[1 - self.active].tab().path.local())
            .flatten()
            .filter(|p| *p != current)
            .map(ToOwned::to_owned);
        let dialog = Browser {
            files,
            current: current.to_owned(),
            other,
            opposite: false,
            options: Options {
                format: if private {
                    Format::CleanPng
                } else {
                    Format::Png
                },
                ..Default::default()
            },
            phase: Phase::Ready,
            stopping: false,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::ImageExport(Box::new(dialog)),
            None,
            ctx,
        ));
    }

    pub(super) fn enqueue_image_export(&mut self, plan: Plan, ctx: &egui::Context) {
        let label = plan.label();
        let description = format!(
            "{label} · {} · {}",
            integer(plan.items.len()),
            macos_path(&plan.items[0].target)
        );
        self.start_typed_stoppable_job(ctx, label, description, move |progress| {
            plan.execute(progress)
        });
    }
}

impl Browser {
    pub(super) fn poll(&mut self) {
        self.phase.poll();
        if self.stopping && !matches!(self.phase, Phase::Running(_)) {
            self.phase = Phase::Stopped;
            self.stopping = false;
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let modal = egui::Modal::new(egui::Id::unique("image-export")).show(ctx, |ui| {
            let rect = ctx.content_rect();
            ui.set_width((rect.width() - 48.).clamp(280., 740.));
            ui.heading(self.options.format.label());
            let scroll_height = (rect.height() - 165.).max(156.);
            egui::ScrollArea::vertical()
                .id_salt("images")
                .min_scrolled_height(scroll_height)
                .max_height(scroll_height)
                .show(ui, |ui| self.content(ui, ctx));
            ui.separator();
            let mut close = false;
            let mut export = false;
            ui.horizontal_wrapped(|ui| {
                if matches!(self.phase, Phase::Running(_)) {
                    close = ui.button(text!("Остановить")).clicked();
                } else {
                    close = ui.button(text!("Закрыть")).clicked();
                    if ui.button(text!("Оценить размер")).clicked() {
                        let files = self.files.clone();
                        let options = self.options;
                        let folder = self.destination().clone();
                        self.phase = Phase::start(ctx, move |progress| {
                            image_exports::estimate(files, folder, options, progress)
                        });
                    }
                    export = ui
                        .add_enabled(
                            matches!(self.phase, Phase::Finished(_)),
                            egui::Button::new(text!("Создать копии")),
                        )
                        .clicked();
                }
            });
            (close, export)
        });
        if modal.inner.0 || modal.should_close() {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
                self.stopping = true;
            } else {
                return ComparisonResponse::Close;
            }
        } else if modal.inner.1
            && let Phase::Finished(plan) = std::mem::replace(&mut self.phase, Phase::Ready)
        {
            return ComparisonResponse::ExportImages(Box::new(plan));
        }
        ComparisonResponse::Open
    }

    fn destination(&self) -> &PathBuf {
        self.other
            .as_ref()
            .filter(|_| self.opposite)
            .unwrap_or(&self.current)
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let previous = (self.options, self.opposite);
        if self.options.format == Format::CleanPng {
            ui.label(text!(
                "PNG без GPS, EXIF, данных камеры, автора, комментариев и встроенных тегов."
            ));
            ui.small(text!(
                "Размер сохраняется с учётом ориентации. Копии используют sRGB, 8 бит на канал."
            ));
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Имя файла и видимое содержимое могут раскрывать личные сведения."),
            );
            ui.small(text!(
                "Проверяем блоки PNG и атрибуты файла. Служебная метка macOS может остаться."
            ));
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(text!("Формат копии"));
                ui.selectable_value(&mut self.options.format, Format::Png, "PNG");
                ui.selectable_value(&mut self.options.format, Format::Jpeg, "JPEG");
                ui.selectable_value(&mut self.options.format, Format::Tiff, "TIFF");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(text!("Длинная сторона"));
                ui.selectable_value(&mut self.options.edge, 0, text!("Исходный размер"));
                for n in [512, 1024, 1920] {
                    ui.selectable_value(&mut self.options.edge, n, format!("{n} px"));
                }
                let edge = ui.add(
                    egui::DragValue::new(&mut self.options.edge)
                        .range(0..=8192)
                        .suffix(" px"),
                );
                ui.ctx().accesskit_node_builder(edge.id, |node| {
                    node.set_label(text!("Предел в пикселях"))
                });
            });
            ui.small(text!(
            "0 — исходный размер. Пропорции сохраняются, маленькие изображения не увеличиваются."
        ));
            if self.options.format == Format::Jpeg {
                ui.add(
                    egui::Slider::new(&mut self.options.quality, 1..=100)
                        .text(text!("Качество JPEG")),
                );
                ui.small(text!(
                    "JPEG с потерями. Прозрачные области получат белый фон."
                ));
            } else {
                ui.small(text!(
                    "PNG и TIFF сохраняют прозрачность. Настройка качества доступна для JPEG."
                ));
            }
            ui.small(text!(
            "Копии создаются в sRGB, 8 бит на канал. Набор метаданных в копии может отличаться."
        ));
        }
        if self.other.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.opposite, false, text!("Рядом с оригиналами"));
                ui.selectable_value(&mut self.opposite, true, text!("В соседнюю панель"));
            });
        }
        if previous != (self.options, self.opposite) {
            self.phase = Phase::Ready;
        }
        let label = format!(
            "{} · {}",
            text!("Папка копий"),
            macos_path(self.destination())
        );
        ui.add(egui::Label::new(&label).truncate())
            .on_hover_text(&label);
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(format!(
            "{} · {}",
            text!("Изображения для экспорта"),
            integer(self.files.len())
        ));
        ui.add_enabled_ui(!matches!(self.phase, Phase::Running(_)), |ui| {
            self.controls(ui)
        });
        ui.small(text!(
            "Только новые файлы. Оригиналы и занятые имена останутся без изменений."
        ));
        match &mut self.phase {
            Phase::Ready => {
                for file in &self.files {
                    let path = macos_path(file.path());
                    ui.add(egui::Label::new(&path).truncate())
                        .on_hover_text(&path);
                }
            }
            Phase::Running(worker) => show_progress_with_stop(
                ui,
                worker,
                key!("Оцениваем размер копий…"),
                key!("Остановка…"),
            ),
            Phase::Failed(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    error.message(self.options.format.label()),
                );
            }
            Phase::Stopped => {
                ui.label(text!("Оценка остановлена. Копии не созданы."));
            }
            Phase::Finished(plan) => {
                if self.options.format == Format::CleanPng {
                    ui.strong(text!(
                        "Проверка PNG в памяти пройдена. После записи проверим копии ещё раз."
                    ));
                }
                ui.separator();
                ui.strong(format!(
                    "{} · {} {}",
                    text!("Оценка размера копий"),
                    integer(plan.bytes),
                    text!("байт")
                ));
                ui.small(text!(
                    "После остановки очереди уже созданные копии останутся в папке."
                ));
                let scroll_height = (ctx.content_rect().height() * 0.32).max(128.);
                egui::ScrollArea::vertical()
                    .id_salt("image-plan")
                    .min_scrolled_height(scroll_height)
                    .max_height(scroll_height)
                    .show(ui, |ui| {
                        for item in &plan.items {
                            if self.options.format == Format::CleanPng {
                                ui.label(item.info.categories());
                            }
                            let info = item.info;
                            let source =
                                macos_path(item.source.file_name().unwrap_or_default().as_ref());
                            let target =
                                macos_path(item.target.file_name().unwrap_or_default().as_ref());
                            let label = format!("{source} -> {target}");
                            ui.add(egui::Label::new(&label).truncate())
                                .on_hover_text(format!(
                                    "{}\n{}",
                                    macos_path(&item.source),
                                    macos_path(&item.target)
                                ));
                            ui.horizontal_wrapped(|ui| {
                                let [w, h] = info.original;
                                let [x, y] = info.size;
                                ui.label(format!("{w} x {h} -> {x} x {y} px"));
                                ui.label(format!(
                                    "{} -> {} {}",
                                    integer(item.input_size()),
                                    integer(info.bytes),
                                    text!("байт")
                                ));
                                if info.orientation != 1 {
                                    ui.label(text!("Ориентация применена"));
                                }
                                if info.transparent {
                                    ui.label(if self.options.format == Format::Jpeg {
                                        text!("Белый фон")
                                    } else {
                                        text!("Есть прозрачность")
                                    });
                                }
                            });
                            ui.separator();
                        }
                    });
            }
        }
    }
}
