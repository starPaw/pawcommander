use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    i18n::{key, text},
    shortcuts::Command,
    vfs::{
        photo_sets::{self, Choice, Plan, Set},
        Location,
    },
};
use eframe::egui;
use std::{collections::HashSet, sync::Arc};

struct Pick {
    set: Arc<Set>,
    included: bool,
    stem: String,
    names: String,
}

pub(super) struct Dialog {
    folder: Location,
    destination: Option<Location>,
    rename: bool,
    selected: HashSet<Location>,
    scan: Phase<Vec<Arc<Set>>>,
    rows: Vec<Pick>,
    preview: Phase<Plan>,
}

impl Dialog {
    pub(super) fn poll(&mut self) {
        self.scan.poll();
        if let Phase::Finished(sets) = &mut self.scan
            && !sets.is_empty()
        {
            self.rows = std::mem::take(sets)
                .into_iter()
                .map(|set| {
                    let included = set.available
                        && set
                            .members
                            .iter()
                            .any(|m| self.selected.contains(&self.folder.join(&m.name)));
                    let names = set
                        .members
                        .iter()
                        .map(|m| m.name.escape_debug().to_string())
                        .collect::<Vec<_>>()
                        .join("  +  ");
                    Pick {
                        stem: set.stem.clone(),
                        set,
                        included,
                        names,
                    }
                })
                .collect();
        }
        self.preview.poll();
    }

    fn edit(&mut self, ui: &mut egui::Ui) -> bool {
        if self.rows.is_empty() {
            ui.label(text!("Файлы RAW, JPEG или XMP не найдены."));
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(self.destination.is_some(), |ui| {
                ui.selectable_value(
                    &mut self.rename,
                    false,
                    text!("Копировать во вторую панель"),
                );
            });
            ui.selectable_value(&mut self.rename, true, text!("Переименовать на месте"));
        });
        if !self.rename
            && let Some(destination) = &self.destination
        {
            let path = destination.display().escape_debug().to_string();
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(path);
        }
        ui.label(text!("Выберите комплекты и задайте общее имя без расширения. Исходные расширения сохранятся."));
        ui.small(text!(
            "Ссылки, одиночные XMP и неоднозначные пары недоступны."
        ));
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Выбрать доступные комплекты")).clicked() {
                for row in &mut self.rows {
                    row.included = row.set.available;
                }
            }
            if ui.button(text!("Снять отметки")).clicked() {
                for row in &mut self.rows {
                    row.included = false;
                }
            }
            if ui.button(text!("Вернуть исходные имена")).clicked() {
                for row in &mut self.rows {
                    row.stem.clone_from(&row.set.stem);
                }
            }
        });
        let height = (ui.ctx().content_rect().height() * 0.38).clamp(84.0, 355.0);
        egui::ScrollArea::vertical()
            .id_salt("photo_set_rows")
            .min_scrolled_height(height)
            .max_height(height)
            .show_rows(
                ui,
                ui.spacing().interact_size.y.max(24.0),
                self.rows.len(),
                |ui, range| {
                    for index in range {
                        let row = &mut self.rows[index];
                        ui.push_id(index, |ui| {
                            ui.add_enabled_ui(row.set.available, |ui| {
                                ui.horizontal(|ui| {
                                    let width = ui.available_width();
                                    ui.scope_builder(
                                        egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                                            ui.next_widget_position(),
                                            egui::vec2(width * 0.62, 24.0),
                                        )),
                                        |ui| {
                                            ui.style_mut().wrap_mode =
                                                Some(egui::TextWrapMode::Truncate);
                                            ui.checkbox(&mut row.included, &row.names)
                                                .on_hover_text(&row.names);
                                        },
                                    );
                                    ui.add_enabled(
                                        row.included,
                                        egui::TextEdit::singleline(&mut row.stem)
                                            .desired_width((width * 0.34).max(64.0))
                                            .char_limit(255)
                                            .hint_text(text!("Общее имя")),
                                    );
                                });
                            });
                        });
                    }
                },
            );
        let selected = self.rows.iter().filter(|row| row.included).count();
        ui.label(format!(
            "{} {} / {}",
            text!("Выбрано комплектов"),
            selected,
            self.rows.len()
        ));
        if selected > photo_sets::MAX_SETS {
            ui.label(text!(
                "В папке слишком много файлов или комплектов для одной операции."
            ));
        }
        (1..=photo_sets::MAX_SETS).contains(&selected)
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut close = false;
        let mut stop = false;
        let mut preview = false;
        let mut edit = false;
        let mut apply = false;
        let mut reload = false;
        let modal = egui::Modal::new(egui::Id::unique("photo-sets")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).clamp(295.0, 810.0));
            ui.heading(Command::PhotoSets.label());
            let folder = self.folder.display().escape_debug().to_string();
            ui.add(egui::Label::new(&folder).truncate())
                .on_hover_text(folder);
            match &mut self.scan {
                Phase::Running(worker) => {
                    show_progress_with_stop(
                        ui,
                        worker,
                        key!("Ищем комплекты фотографий…"),
                        key!("Остановка…"),
                    );
                    stop = ui.button(text!("Остановить")).clicked();
                    return;
                }
                Phase::Failed(error) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        error.message(Command::PhotoSets.label()),
                    );
                }
                Phase::Stopped => {
                    ui.label(text!("Предпросмотр остановлен"));
                }
                _ => {}
            }
            if let Phase::Running(worker) = &mut self.preview {
                show_progress_with_stop(ui, worker, key!("Проверяем имена…"), key!("Остановка…"));
                stop = ui.button(text!("Остановить")).clicked();
                return;
            }
            if let Phase::Finished(plan) = &self.preview {
                let target = plan.target().display().escape_debug().to_string();
                ui.add(egui::Label::new(&target).truncate())
                    .on_hover_text(target);
                ui.strong(if plan.rename {
                    text!("Переименовать на месте")
                } else {
                    text!("Копирование с проверкой SHA-256")
                });
                let count = plan.lines.len();
                ui.label(format!(
                    "{} {count} · {} {}",
                    text!("Файлов в плане"),
                    text!("Конфликтующих комплектов"),
                    plan.blocked
                ));
                let scroll_height = (ctx.content_rect().height() * 0.42).clamp(80.0, 360.0);
                egui::ScrollArea::vertical()
                    .id_salt("photo_changes")
                    .min_scrolled_height(scroll_height)
                    .max_height(scroll_height)
                    .show_rows(
                        ui,
                        ui.text_style_height(&egui::TextStyle::Body),
                        count,
                        |ui, range| {
                            for row in &plan.lines[range] {
                                let mut line = format!(
                                    "{} -> {}",
                                    row.before.escape_debug(),
                                    row.after.escape_debug()
                                );
                                let color = if let Some(conflict) = row.conflict {
                                    line = format!("{} · {line}", conflict.label());
                                    ui.visuals().warn_fg_color
                                } else {
                                    ui.visuals().text_color()
                                };
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&line).color(color))
                                        .truncate(),
                                )
                                .on_hover_text(line);
                            }
                        },
                    );
                if !plan.ready() {
                    ui.label(text!("Исправьте все конфликты. Ничего не будет заменено."));
                }
                ui.horizontal_wrapped(|ui| {
                    close = ui.button(text!("Отмена")).clicked();
                    edit = ui.button(text!("Изменить выбор")).clicked();
                    apply = ui
                        .add_enabled(
                            plan.ready(),
                            egui::Button::new(if plan.rename {
                                text!("Подтвердить переименование")
                            } else {
                                text!("Копировать комплекты")
                            }),
                        )
                        .clicked();
                });
                return;
            }
            let valid = matches!(self.scan, Phase::Finished(_)) && self.edit(ui);
            if let Phase::Failed(error) = &self.preview {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    error.message(Command::PhotoSets.label()),
                );
            }
            if matches!(self.preview, Phase::Stopped) {
                ui.label(text!("Предпросмотр остановлен"));
            }
            ui.horizontal_wrapped(|ui| {
                close = ui.button(text!("Отмена")).clicked();
                reload = ui.button(text!("Перечитать папку")).clicked();
                preview = ui
                    .add_enabled(valid, egui::Button::new(text!("Проверить комплекты")))
                    .clicked();
            });
        });
        if stop || close || modal.should_close() {
            if let Phase::Running(worker) = &self.scan {
                worker.progress.cancel.request();
            } else if let Phase::Running(worker) = &self.preview {
                worker.progress.cancel.request();
            } else {
                return ComparisonResponse::Close;
            }
        } else if reload {
            self.rows.clear();
            self.preview = Phase::Ready;
            let source = self.folder.clone();
            self.scan = Phase::start(ctx, move |progress| photo_sets::scan(source, progress));
        } else if preview {
            let folder = self.folder.clone();
            let dest = if self.rename {
                None
            } else {
                self.destination.clone()
            };
            let choices = self
                .rows
                .iter()
                .filter(|row| row.included)
                .map(|row| Choice {
                    set: row.set.clone(),
                    stem: row.stem.clone(),
                })
                .collect();
            self.preview = Phase::start(ctx, move |progress| {
                photo_sets::prepare(folder, dest, choices, progress)
            });
        } else if edit {
            self.preview = Phase::Ready;
        } else if apply
            && let Phase::Finished(plan) = std::mem::replace(&mut self.preview, Phase::Ready)
            && plan.ready()
        {
            return ComparisonResponse::ApplyPhotoSets(Box::new(plan));
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn can_open_photo_sets(&self) -> bool {
        self.tab().path.local().is_some() && !self.conflict_open() && !self.flat_active()
    }

    pub(super) fn open_photo_sets(&mut self, focus: Option<egui::Id>, ctx: &egui::Context) {
        if self.comparison.is_some() || !self.can_open_photo_sets() {
            return;
        }
        let folder = self.tab().path.clone();
        let destination = self
            .settings
            .split
            .then(|| self.panes[1 - self.active].tab().path.clone())
            .filter(|target| target.local().is_some() && *target != folder);
        let source = folder.clone();
        let dialog = Dialog {
            selected: self.selected().into_iter().collect(),
            folder,
            rename: destination.is_none(),
            destination,
            scan: Phase::start(ctx, move |progress| photo_sets::scan(source, progress)),
            rows: Vec::new(),
            preview: Phase::Ready,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::PhotoSets(Box::new(dialog)),
            focus,
            ctx,
        ));
    }
}
