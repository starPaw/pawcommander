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
    operations::TransferError,
    vfs::image_exports::{self, visual},
};
use eframe::egui::{self, Color32, Rect, Vec2};
use std::path::PathBuf;

pub(super) struct Browser {
    paths: [PathBuf; 2],
    review: Option<visual::similar::Review>,
    phase: Phase<Loaded>,
    view: View,
}

#[derive(Default)]
struct View {
    mode: Mode,
    position: u32,
    zoom: Option<u32>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Split,
    Overlay,
    Difference,
}

struct Loaded {
    images: [egui::TextureHandle; 3],
    changed: usize,
    total: usize,
}

impl PawCommander {
    pub(super) fn images_to_compare(&self) -> Option<[PathBuf; 2]> {
        if self.conflict_open() {
            return None;
        }
        let files = self.selected();
        let [a, b] = if files.len() == 2 {
            files.try_into().ok()?
        } else {
            self.files_to_compare()?
        };
        let pair = [a.local()?.to_owned(), b.local()?.to_owned()];
        pair.iter()
            .all(|p| image_exports::supported(p))
            .then_some(pair)
    }

    pub(super) fn open_image_compare(&mut self, ctx: &egui::Context) {
        if self.comparison.is_some() || self.dialog.is_some() {
            return;
        }
        let Some(paths) = self.images_to_compare() else {
            self.notice = Some((
                text!("Выберите два локальных изображения в одной панели или по одному в каждой.")
                    .into(),
                true,
            ));
            return;
        };
        let browser = Browser::new(paths, None, ctx);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::ImageCompare(Box::new(browser)),
            None,
            ctx,
        ));
    }
}

impl Browser {
    pub(super) fn from_review(review: visual::similar::Review, ctx: &egui::Context) -> Self {
        Self::new(review.paths(), Some(review), ctx)
    }

    fn new(
        paths: [PathBuf; 2],
        review: Option<visual::similar::Review>,
        ctx: &egui::Context,
    ) -> Self {
        let mut browser = Browser {
            paths,
            review,
            phase: Phase::Ready,
            view: View {
                position: 50,
                ..Default::default()
            },
        };
        browser.load(ctx);
        browser
    }
    fn load(&mut self, ctx: &egui::Context) {
        let paths = self.paths.clone();
        let review = self.review.clone();
        let textures = ctx.clone();
        let side = ctx.input(|i| i.max_texture_side);
        self.phase = Phase::start(ctx, move |progress| {
            let pair = if let Some(review) = review {
                review.compare(progress)?
            } else {
                visual::compare(paths, progress)?
            };
            if pair
                .images
                .iter()
                .any(|img| img.width().max(img.height()) as usize > side)
            {
                return Err(TransferError::from(text!(
                    "Размер изображения превышает предел графического устройства."
                )));
            }
            progress.check_cancelled()?;
            let images = pair.images.map(|image| {
                let size = [image.width() as usize, image.height() as usize];
                let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                textures.load_texture(
                    "image-comparison",
                    pixels,
                    egui::TextureOptions {
                        magnification: egui::TextureFilter::Nearest,
                        ..egui::TextureOptions::LINEAR
                    },
                )
            });
            progress.check_cancelled()?;
            Ok(Loaded {
                images,
                changed: pair.changed,
                total: pair.total,
            })
        });
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let modal = egui::Modal::new(egui::Id::unique("image-comparison")).show(ctx, |ui| {
            let available = ctx.content_rect().size();
            ui.set_width((available.x - 48.).clamp(280., 1020.));
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                ui.heading(text!("Сравнить изображения"));
                let running = matches!(self.phase, Phase::Running(_));
                if !running && ui.button(text!("Обновить")).clicked() {
                    self.load(ctx);
                }
                close = ui
                    .button(if running {
                        text!("Остановить")
                    } else {
                        text!("Закрыть")
                    })
                    .clicked();
            });
            let scroll_height = (available.y - 116.).max(156.);
            egui::ScrollArea::vertical()
                .id_salt("comparison-body")
                .min_scrolled_height(scroll_height)
                .max_height(scroll_height)
                .show(ui, |ui| {
                    for (i, prefix) in ["A", "B"].iter().enumerate() {
                        let path = macos_path(&self.paths[i]);
                        let dimensions = if let Phase::Finished(result) = &self.phase {
                            let [w, h] = result.images[i].size();
                            format!("{w} x {h} px · ")
                        } else {
                            String::new()
                        };
                        ui.add(
                            egui::Label::new(format!("{prefix} · {dimensions}{path}")).truncate(),
                        )
                        .on_hover_text(path);
                    }
                    match &mut self.phase {
                        Phase::Running(worker) => show_progress_with_stop(
                            ui,
                            worker,
                            key!("Сравниваем изображения…"),
                            key!("Остановка…"),
                        ),
                        Phase::Finished(result) => {
                            self.view
                                .show(ui, result, (available.y - 304.).clamp(120., 660.))
                        }
                        Phase::Failed(error) => {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                error.message(text!("Сравнить изображения")),
                            );
                        }
                        Phase::Ready | Phase::Stopped => {
                            ui.label(text!("Сравнение изображений остановлено."));
                        }
                    }
                });
            close
        });
        if modal.inner || modal.should_close() {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
            } else {
                return ComparisonResponse::Close;
            }
        }
        ComparisonResponse::Open
    }
}

impl View {
    fn show(&mut self, ui: &mut egui::Ui, result: &Loaded, height: f32) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.mode, Mode::Split, text!("Граница"));
            ui.selectable_value(&mut self.mode, Mode::Overlay, text!("Наложение"));
            ui.selectable_value(&mut self.mode, Mode::Difference, text!("Разница пикселей"));
            ui.separator();
            ui.selectable_value(&mut self.zoom, None, text!("Вписать"));
            for zoom in [100, 200, 400, 800] {
                ui.selectable_value(&mut self.zoom, Some(zoom), format!("{zoom}%"));
            }
        });
        match self.mode {
            Mode::Difference => {
                ui.label(text!("Розовый — цвет, фиолетовый — прозрачность, голубой — только A, жёлтый — только B."));
            }
            mode => {
                ui.horizontal_wrapped(|ui| {
                    let label = if mode == Mode::Split {
                        text!("Положение границы")
                    } else {
                        text!("Непрозрачность B")
                    };
                    ui.add(
                        egui::Slider::new(&mut self.position, 0..=100)
                            .text(label)
                            .suffix("%"),
                    );
                    for amount in [25, 50, 75] {
                        ui.selectable_value(&mut self.position, amount, format!("{amount} %"));
                    }
                });
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "{} · {} / {}",
                text!("Различающиеся пиксели"),
                integer(result.changed),
                integer(result.total)
            ));
            ui.small(text!(
                "Общее начало в левом верхнем углу. Шахматный фон обозначает прозрачность."
            ));
        });
        let width = (ui.available_width() - 12.).max(128.);
        let natural = result.images[2].size_vec2();
        let viewport = Vec2::new(width, (height - 12.).max(100.));
        let scale = self.zoom.map_or_else(
            || (viewport.x / natural.x).min(viewport.y / natural.y),
            |percent| percent as f32 / (100. * ui.ctx().pixels_per_point()),
        );
        let extent = natural * scale;
        egui::ScrollArea::both()
            .id_salt("image-pixels")
            .scroll_source(egui::scroll_area::ScrollSource {
                drag: egui::scroll_area::DragScroll::Never,
                ..Default::default()
            })
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                let (bounds, response) =
                    ui.allocate_exact_size(extent.max(viewport), egui::Sense::click_and_drag());
                let rect = Rect::from_center_size(bounds.center(), extent);
                if self.mode == Mode::Split
                    && (response.dragged() || response.clicked())
                    && let Some(point) = response.interact_pointer_pos()
                {
                    self.position = ((point.x - rect.left()) * 100. / rect.width())
                        .clamp(0., 100.)
                        .round() as u32;
                }
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                checkerboard(&painter, rect);
                let paint = |index: usize, clip: Rect, opacity: u8| {
                    let texture = &result.images[index];
                    let destination = Rect::from_min_size(rect.min, texture.size_vec2() * scale);
                    painter
                        .with_clip_rect(clip.intersect(painter.clip_rect()))
                        .image(
                            texture.id(),
                            destination,
                            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                            Color32::from_white_alpha(opacity),
                        );
                };
                match self.mode {
                    Mode::Split => {
                        let x = rect.left() + rect.width() * self.position as f32 / 100.;
                        paint(
                            0,
                            Rect::from_min_max(rect.min, egui::pos2(x, rect.bottom())),
                            255,
                        );
                        paint(
                            1,
                            Rect::from_min_max(egui::pos2(x, rect.top()), rect.max),
                            255,
                        );
                        painter.vline(x, rect.y_range(), egui::Stroke::new(3., Color32::BLACK));
                        painter.vline(x, rect.y_range(), egui::Stroke::new(1.5, Color32::WHITE));
                    }
                    Mode::Overlay => {
                        paint(0, rect, 255);
                        paint(1, rect, ((self.position * 255 + 50) / 100) as u8);
                    }
                    Mode::Difference => paint(2, rect, 255),
                }
                if let Some(position) = response.hover_pos().filter(|p| rect.contains(*p)) {
                    let pixel = (position - rect.min) / scale;
                    response
                        .on_hover_cursor(if self.mode == Mode::Split {
                            egui::CursorIcon::ResizeHorizontal
                        } else {
                            egui::CursorIcon::Crosshair
                        })
                        .on_hover_text(format!(
                            "x {} · y {}",
                            pixel.x.floor() as usize,
                            pixel.y.floor() as usize
                        ));
                }
            });
    }
}

fn checkerboard(painter: &egui::Painter, rect: Rect) {
    let visible = painter.clip_rect();
    if !visible.is_positive() {
        return;
    }
    painter.rect_filled(visible, 0, Color32::from_gray(88));
    let block = 13.;
    let start = (visible.min - rect.min) / block;
    let end = (visible.max - rect.min) / block;
    for y in start.y.floor() as i32..end.y.ceil() as i32 {
        for x in start.x.floor() as i32..end.x.ceil() as i32 {
            if (x + y) % 2 == 0 {
                let origin = rect.min + egui::vec2(x as f32, y as f32) * block;
                painter.rect_filled(
                    Rect::from_min_size(origin, Vec2::splat(block)),
                    0,
                    Color32::from_gray(145),
                );
            }
        }
    }
}
