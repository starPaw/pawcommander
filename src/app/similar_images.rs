use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    image_compare, PawCommander,
};
use crate::{
    i18n::{
        display::{integer, macos_path},
        key, text,
    },
    vfs::{
        image_exports::{
            self,
            visual::similar::{self, Report},
        },
        Location,
    },
};
use eframe::egui;
use std::path::{Path, PathBuf};

struct Loaded {
    report: Report,
    reference: egui::TextureHandle,
    previews: Vec<egui::TextureHandle>,
}

pub(super) struct Browser {
    reference: PathBuf,
    current: PathBuf,
    other: Option<PathBuf>,
    opposite: bool,
    hidden: bool,
    minimum: u8,
    phase: Phase<Loaded>,
    checking: Phase<similar::Review>,
    compare: bool,
    selected: usize,
    detail: Option<Box<image_compare::Browser>>,
    stopping: bool,
}

impl PawCommander {
    pub(super) fn open_similar_images(&mut self, ctx: &egui::Context) {
        if self.conflict_open() || self.comparison.is_some() || self.dialog.is_some() {
            return;
        }
        let selected = self.selected();
        let [Location::Local(path)] = selected.as_slice() else {
            self.notice = Some((
                text!("Выберите одно локальное фото для поиска похожих.").into(),
                true,
            ));
            return;
        };
        let Some(current) = path.parent().filter(|_| image_exports::supported(path)) else {
            self.notice = Some((
                text!("Выберите одно локальное фото для поиска похожих.").into(),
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
        let browser = Browser {
            reference: path.clone(),
            current: current.to_owned(),
            other,
            opposite: false,
            hidden: false,
            minimum: 80,
            phase: Phase::Ready,
            checking: Phase::Ready,
            compare: false,
            selected: 0,
            detail: None,
            stopping: false,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::SimilarImages(Box::new(browser)),
            None,
            ctx,
        ));
    }
}

fn label(path: &Path) -> String {
    macos_path(path.file_name().unwrap_or_default().as_ref())
}

fn texture(ctx: &egui::Context, pixels: image::RgbaImage) -> egui::TextureHandle {
    let size = [pixels.width() as usize, pixels.height() as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_raw());
    ctx.load_texture("similar-photo", image, egui::TextureOptions::LINEAR)
}

impl Browser {
    fn running(&self) -> bool {
        matches!(self.phase, Phase::Running(_)) || matches!(self.checking, Phase::Running(_))
    }
    fn directory(&self) -> &PathBuf {
        self.other
            .as_ref()
            .filter(|_| self.opposite)
            .unwrap_or(&self.current)
    }

    pub(super) fn poll(&mut self) {
        if let Some(detail) = &mut self.detail {
            detail.poll();
            return;
        }
        let checking = matches!(self.checking, Phase::Running(_));
        self.phase.poll();
        self.checking.poll();
        if self.stopping && !self.running() {
            if checking {
                self.checking = Phase::Stopped;
            } else {
                self.phase = Phase::Stopped;
            }
            self.stopping = false;
        }
    }

    fn search(&mut self, ctx: &egui::Context) {
        let reference = self.reference.clone();
        let folder = self.directory().clone();
        let hidden = self.hidden;
        let textures = ctx.clone();
        self.selected = 0;
        self.checking = Phase::Ready;
        self.phase = Phase::start(ctx, move |progress| {
            let mut report = similar::find(reference, folder, hidden, progress)?;
            let reference = texture(&textures, std::mem::take(&mut report.preview));
            let mut previews = Vec::new();
            for hit in &mut report.hits {
                progress.check_cancelled()?;
                previews.push(texture(&textures, std::mem::take(&mut hit.preview)));
            }
            Ok(Loaded {
                report,
                reference,
                previews,
            })
        });
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        if matches!(self.checking, Phase::Finished(_))
            && let Phase::Finished(review) = std::mem::replace(&mut self.checking, Phase::Ready)
        {
            if self.compare {
                self.detail = Some(Box::new(image_compare::Browser::from_review(review, ctx)));
            } else {
                let [_, target] = review.paths();
                return ComparisonResponse::RevealItem(Location::Local(target));
            }
        }
        if let Some(detail) = &mut self.detail {
            if matches!(detail.show(ctx), ComparisonResponse::Close) {
                self.detail = None;
                ctx.request_repaint();
            }
            return ComparisonResponse::Open;
        }
        let modal = egui::Modal::new(egui::Id::unique("similar-images")).show(ctx, |ui| {
            let area = ctx.content_rect().size();
            ui.set_width((area.x - 48.).clamp(280., 860.));
            let running = self.running();
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                ui.heading(text!("Похожие фотографии"));
                close = ui
                    .button(if running {
                        text!("Остановить")
                    } else {
                        text!("Закрыть")
                    })
                    .clicked();
            });
            let scroll_height = (area.y - 104.).max(156.);
            egui::ScrollArea::vertical()
                .id_salt("similar-body")
                .min_scrolled_height(scroll_height)
                .max_height(scroll_height)
                .show(ui, |ui| {
                    let path = macos_path(&self.reference);
                    ui.add(egui::Label::new(format!("{} · {path}", text!("Образец"))).truncate())
                        .on_hover_text(path);
                    ui.add_enabled_ui(!running, |ui| self.controls(ui, ctx));
                    let mut launch = None;
                    match &mut self.phase {
                        Phase::Running(worker) => show_progress_with_stop(
                            ui,
                            worker,
                            key!("Ищем похожие фото…"),
                            key!("Остановка…"),
                        ),
                        Phase::Failed(error) => {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                error.message(text!("Похожие фотографии")),
                            );
                        }
                        Phase::Stopped => {
                            ui.label(text!("Поиск похожих фото остановлен."));
                        }
                        Phase::Finished(loaded) => {
                            ui.add_enabled_ui(!running, |ui| {
                                launch = loaded.show(ui, &mut self.minimum, &mut self.selected);
                            });
                        }
                        Phase::Ready => {}
                    }
                    if let Some((review, compare)) = launch {
                        self.compare = compare;
                        self.checking = Phase::start(ctx, move |progress| review.check(progress));
                    }
                    match &mut self.checking {
                        Phase::Running(worker) => show_progress_with_stop(
                            ui,
                            worker,
                            key!("Проверяем пару изображений…"),
                            key!("Остановка…"),
                        ),
                        Phase::Failed(error) => {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                error.message(text!("Похожие фотографии")),
                            );
                        }
                        Phase::Stopped => {
                            ui.label(text!("Проверка пары остановлена."));
                        }
                        _ => {}
                    }
                });
            close
        });
        if modal.inner || modal.should_close() {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
            }
            if let Phase::Running(worker) = &self.checking {
                worker.progress.cancel.request();
            }
            if !self.running() {
                return ComparisonResponse::Close;
            }
            self.stopping = true;
        }
        ComparisonResponse::Open
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let old = (self.opposite, self.hidden);
        ui.horizontal_wrapped(|ui| {
            if self.other.is_some() {
                ui.selectable_value(&mut self.opposite, false, text!("Папка образца"));
                ui.selectable_value(&mut self.opposite, true, text!("Соседняя панель"));
            }
            ui.checkbox(&mut self.hidden, text!("Включить скрытые фото"));
        });
        if old != (self.opposite, self.hidden) {
            self.phase = Phase::Ready;
            self.checking = Phase::Ready;
            self.selected = 0;
        }
        let path = macos_path(self.directory());
        ui.add(egui::Label::new(&path).truncate())
            .on_hover_text(&path);
        ui.small(text!(
            "До 64 фото без подпапок. Сходство приблизительное, файлы не удаляются."
        ));
        if ui.button(text!("Найти похожие фото")).clicked() {
            self.search(ctx);
        }
    }
}

impl Loaded {
    fn show(
        &self,
        ui: &mut egui::Ui,
        minimum: &mut u8,
        selected: &mut usize,
    ) -> Option<(similar::Review, bool)> {
        let report = &self.report;
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "{} · {}",
                text!("Сравнено фотографий"),
                integer(report.scanned)
            ));
            ui.add(
                egui::Slider::new(minimum, similar::MIN_SCORE..=100)
                    .suffix("%")
                    .text(text!("Минимальное сходство")),
            );
        });
        if !report.warnings.is_empty() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Некоторые фотографии пропущены."),
            );
            egui::ScrollArea::vertical()
                .id_salt("image-skips")
                .max_height(66.)
                .show(ui, |ui| {
                    for warning in &report.warnings {
                        ui.label(warning);
                    }
                });
        }
        let count = report
            .hits
            .iter()
            .take_while(|hit| hit.score.percent >= *minimum)
            .count();
        ui.strong(format!("{} · {}", text!("Похожих фото"), integer(count)));
        if count == 0 {
            ui.label(text!(
                "Попробуйте снизить порог сходства или выбрать другую папку."
            ));
            return None;
        }
        if *selected >= count {
            *selected = 0;
        }
        let mut launch = None;
        let width = (ui.available_width() / 2. - 16.).max(100.);
        ui.columns(2, |parts| {
            let scroll_height = 246.;
            egui::ScrollArea::vertical()
                .id_salt("similar-hits")
                .min_scrolled_height(scroll_height)
                .max_height(scroll_height)
                .show(&mut parts[0], |ui| {
                    for (i, hit) in report.hits[..count].iter().enumerate() {
                        let kind = if hit.score.cropped {
                            text!("Возможно, кадрировано")
                        } else {
                            text!("Весь кадр")
                        };
                        let row = format!(
                            "{}% · {} · {kind}",
                            integer(hit.score.percent),
                            label(hit.path())
                        );
                        let response =
                            ui.add(egui::Button::selectable(*selected == i, &row).truncate());
                        if response.clicked() {
                            *selected = i;
                        }
                        response.on_hover_text(format!("{row}\n{}", macos_path(hit.path())));
                    }
                });
            let right = &mut parts[1];
            let hit = &report.hits[*selected];
            right.horizontal(|ui| {
                for texture in [&self.reference, &self.previews[*selected]] {
                    let size = texture.size_vec2();
                    let edge = (width / 2. - 8.).clamp(32., 180.);
                    let scale = edge / size.max_elem();
                    ui.image((texture.id(), size * scale));
                }
            });
            let path = macos_path(hit.path());
            right
                .add(egui::Label::new(&path).truncate())
                .on_hover_text(&path);
            if right.button(text!("Сравнить изображения")).clicked() {
                launch = Some((report.review(hit), true));
            }
            if right.button(text!("Показать найденное фото")).clicked() {
                launch = Some((report.review(hit), false));
            }
        });
        launch
    }
}
