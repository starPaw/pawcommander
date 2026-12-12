use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    file_dialog::Picker,
    PawCommander,
};
use crate::{
    i18n::text,
    shortcuts::Command,
    vfs::{
        multi_copy::{self, Plan, MAX_REVIEWED_ITEMS, MAX_TARGETS},
        placement,
        sftp_access::Access,
        Location,
    },
};
use eframe::egui;
use std::collections::HashSet;

enum Review {
    Copies(Plan),
    Placement(placement::Preview),
}

fn disk_preview(ui: &mut egui::Ui, preview: &placement::Preview, confirmed: &mut bool) {
    use super::footer::human_size;
    ui.heading(text!("Распределить по дискам…"));
    let height = ui.ctx().content_rect().height();
    ui.label(text!("На каждую папку указаны свободное место, оценка с запасом и остаток. Общий запас учитывается один раз."));
    egui::ScrollArea::vertical()
        .id_salt("disk_summary")
        .max_height((height * 0.19).clamp(64.0, 170.0))
        .show(ui, |ui| {
            for (index, disk) in preview.disks.iter().enumerate() {
                let path = disk.path.display().escape_debug().to_string();
                ui.add(egui::Label::new(format!("{}. {}", index + 1, path)).truncate())
                    .on_hover_text(path);
                let shared = if disk.shared {
                    text!("Общий запас")
                } else {
                    ""
                };
                ui.small(format!(
                    "{} {} · {} {} · {} {}  {shared}",
                    text!("Свободно на диске"),
                    human_size(disk.free),
                    text!("Потребуется"),
                    human_size(disk.planned),
                    text!("Останется"),
                    human_size(disk.remaining)
                ));
            }
        });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!(
            "{} {}",
            text!("Назначено"),
            preview.items.len() - preview.unplaced
        ));
        let color = if preview.unplaced > 0 {
            ui.visuals().warn_fg_color
        } else {
            ui.visuals().text_color()
        };
        ui.colored_label(
            color,
            format!("{} {}", text!("Не поместилось"), preview.unplaced),
        );
    });
    egui::ScrollArea::vertical()
        .id_salt("disk_items")
        .max_height((height * 0.23).clamp(66.0, 230.0))
        .show_rows(
            ui,
            ui.text_style_height(&egui::TextStyle::Body),
            preview.items.len(),
            |ui, range| {
                for row in &preview.items[range] {
                    let path = row.source.display().escape_debug().to_string();
                    let target = row.target.map_or_else(
                        || text!("Не поместилось").to_owned(),
                        |slot| format!("{} {}", text!("Папка №"), slot + 1),
                    );
                    let line = format!("{} -> {target}  ·  {path}", human_size(row.bytes));
                    let color = if row.target.is_some() {
                        ui.visuals().text_color()
                    } else {
                        ui.visuals().warn_fg_color
                    };
                    ui.add(egui::Label::new(egui::RichText::new(&line).color(color)).truncate())
                        .on_hover_text(line);
                }
            },
        );
    ui.separator();
    if preview.plan.is_some() {
        ui.checkbox(
            confirmed,
            text!("Я проверил план. Копировать только назначенные объекты с проверкой SHA-256."),
        );
    } else {
        ui.label(text!(
            "Нет места ни для одного объекта. Измените выбор папок."
        ));
    }
}

struct Destination {
    path: Location,
    selected: bool,
    blocked: bool,
}

pub(super) struct Dialog {
    sources: Vec<Location>,
    choices: Vec<Destination>,
    seen: HashSet<Location>,
    access: Access,
    preview: Phase<Review>,
    distribute: bool,
    confirmed: bool,
    picker: Option<Picker>,
    error: Option<String>,
}

impl Dialog {
    fn add(&mut self, folder: Location, choose: bool) {
        if folder.is_archive() {
            return;
        }
        if self.seen.insert(folder.clone()) {
            let blocked = self.access.blocks(&folder);
            let option = Destination {
                path: folder,
                selected: choose && !blocked,
                blocked,
            };
            if choose {
                self.choices.insert(0, option)
            } else {
                self.choices.push(option)
            }
        } else if choose && let Some(row) = self.choices.iter_mut().find(|row| row.path == folder) {
            row.selected = !row.blocked;
        }
    }

    pub(super) fn poll(&mut self) {
        self.preview.poll();
        if let Some(result) = self.picker.as_ref().and_then(Picker::poll) {
            self.picker = None;
            match result {
                Ok(Some(path)) => {
                    self.add(Location::Local(path), true);
                    self.preview = Phase::Ready;
                    self.error = None;
                }
                Ok(None) => {}
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn selection_count(&self) -> usize {
        self.choices.iter().filter(|row| row.selected).count()
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut preview = false;
        let mut launch = false;
        let mut edit = false;
        let mut close = false;
        let mut stop = false;
        let picking = self.picker.is_some();
        let checking = matches!(self.preview, Phase::Running(_));
        let modal = egui::Modal::new(egui::Id::unique("copy-to-folders")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).clamp(270.0, 720.0));
            if let Phase::Finished(Review::Placement(result)) = &self.preview {
                disk_preview(ui, result, &mut self.confirmed);
                ui.horizontal_wrapped(|ui| {
                    close = ui.button(text!("Отмена")).clicked();
                    edit = ui.button(text!("Изменить папки")).clicked();
                    launch = ui.add_enabled(result.plan.is_some() && self.confirmed, egui::Button::new(text!("Копировать по плану"))).clicked();
                });
                return;
            }
            ui.heading(if self.distribute {
                Command::Distribute.label()
            } else {
                Command::CopyToMany.label()
            });
            ui.add_enabled_ui(!checking && !picking, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let duplicate = ui.selectable_value(&mut self.distribute, false, text!("Копия в каждую папку")).changed();
                    let place = ui.selectable_value(&mut self.distribute, true, text!("Распределение по дискам")).changed();
                    if duplicate || place {
                        self.preview = Phase::Ready;
                        self.error = None;
                        if self.distribute {
                            for choice in self.choices.iter_mut() {
                                if choice.path.local().is_none() {
                                    choice.selected = false;
                                }
                            }
                        }
                    }
                });
            });
            let count = self.sources.len();
            egui::CollapsingHeader::new(crate::tr_format!("Selected items: {count}", count = crate::i18n::display::integer(count))).id_salt("sources").show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("multi_sources").max_height(90.0).show_rows(ui, ui.text_style_height(&egui::TextStyle::Body), count, |ui, range| {
                    for source in &self.sources[range] {
                        let path = source.display().escape_debug().to_string();
                        ui.add(egui::Label::new(&path).truncate().selectable(true)).on_hover_text(path);
                    }
                });
            });
            if self.distribute {
                ui.label(text!("Выберите папки на локальных дисках. Каждый исходный объект копируется один раз. Папки не разделяются."));
            } else {
                ui.label(text!("Выберите папки из вкладок, закладок и профилей SFTP или добавьте папку на диске."));
            }
            ui.small(text!("Каждое назначение получит отдельное задание с проверкой SHA-256. Повтор доступен в журнале результатов."));
            let mut changed = false;
            ui.add_enabled_ui(!checking && !picking, |ui| {
                egui::ScrollArea::vertical().id_salt("multi_destinations").max_height((ctx.content_rect().height() * 0.32).clamp(85.0, 270.0)).show(ui, |ui| {
                    for row in &mut self.choices {
                        if self.distribute && row.path.local().is_none() {
                            continue;
                        }
                        ui.push_id(&row.path, |ui| {
                            let mut label = row.path.display().escape_debug().to_string();
                            if row.blocked {
                                label.push_str(" · ");
                                label.push_str(text!("Только чтение"));
                            }
                            let toggle = ui.add_enabled(!row.blocked, egui::Checkbox::new(&mut row.selected, &label));
                            changed |= toggle.changed();
                            toggle.on_hover_text(label);
                        });
                    }
                });
                if ui.button(text!("Добавить папку с диска…")).clicked() {
                    match Picker::folder(ctx) {
                        Ok(picker) => self.picker = Some(picker),
                        Err(error) => self.error = Some(error),
                    }
                }
            });
            if changed {
                self.preview = Phase::Ready;
            }
            let n = self.selection_count();
            let valid = (2..=MAX_TARGETS).contains(&n)
                && if self.distribute {
                    count <= placement::MAX_ROOTS
                } else {
                    n.saturating_mul(count) <= MAX_REVIEWED_ITEMS
                };
            if !valid {
                ui.small(if self.distribute {
                    text!("Выберите от 2 до 16 разных папок на локальных дисках и до 4096 исходных объектов. Включая вложенные файлы и папки, предел — 100 000. Ссылки не поддерживаются.")
                } else {
                    text!("Выберите от 2 до 16 разных папок. Общий предел — 100 000 объектов во всех заданиях.")
                });
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            match &mut self.preview {
                Phase::Ready => {}
                Phase::Running(worker) => show_progress_with_stop(ui, worker, crate::i18n::key!("Проверяем папки назначения…"), crate::i18n::key!("Остановка…")),
                Phase::Failed(error) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        error.message(if self.distribute {
                            Command::Distribute.label()
                        } else {
                            Command::CopyToMany.label()
                        }),
                    );
                }
                Phase::Stopped => {
                    ui.label(text!("Предпросмотр остановлен"));
                }
                Phase::Finished(Review::Placement(_)) => {}
                Phase::Finished(Review::Copies(plan)) => {
                    ui.strong(format!("{} {} · SHA-256", text!("Готово назначений"), plan.copies().len()));
                }
            }
            ui.add_enabled_ui(self.picker.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Phase::Running(worker) = &self.preview {
                        stop = ui.add_enabled(!worker.progress.cancel.is_requested(), egui::Button::new(text!("Остановить"))).clicked();
                    } else {
                        close = ui.button(text!("Отмена")).clicked();
                        preview = ui
                            .add_enabled(
                                valid,
                                egui::Button::new(if self.distribute {
                                    text!("Рассчитать распределение")
                                } else {
                                    text!("Проверить назначения")
                                }),
                            )
                            .clicked();
                        if matches!(self.preview, Phase::Finished(_)) {
                            launch = ui.button(text!("Копировать с проверкой")).clicked();
                        }
                    }
                });
            });
        });
        if self.picker.is_some() {
            return ComparisonResponse::Open;
        }
        if let Phase::Running(worker) = &self.preview {
            if stop || modal.should_close() {
                worker.progress.cancel.request();
            }
        } else if close || modal.should_close() {
            return ComparisonResponse::Close;
        } else if edit {
            self.preview = Phase::Ready;
            self.confirmed = false;
        } else if launch {
            let plan = match std::mem::replace(&mut self.preview, Phase::Ready) {
                Phase::Finished(Review::Copies(plan)) => Some(plan),
                Phase::Finished(Review::Placement(result)) if self.confirmed => result.plan,
                _ => None,
            };
            if let Some(plan) = plan {
                return ComparisonResponse::ApplyMultiCopy(Box::new(plan));
            }
        } else if preview {
            let sources = self.sources.clone();
            let targets = self
                .choices
                .iter()
                .filter(|row| row.selected)
                .map(|row| row.path.clone())
                .collect();
            let access = self.access.clone();
            let distribute = self.distribute;
            self.confirmed = false;
            self.preview = Phase::start(ctx, move |progress| {
                access.run(|| {
                    if distribute {
                        placement::build(sources, targets, progress).map(Review::Placement)
                    } else {
                        multi_copy::duplicate(sources, targets, progress).map(Review::Copies)
                    }
                })
            });
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn can_copy_to_many(&self) -> bool {
        !self.conflict_open() && !self.tab().path.is_archive() && !self.selected().is_empty()
    }

    pub(super) fn open_multi_copy(&mut self, focus: Option<egui::Id>, ctx: &egui::Context) {
        self.open_copy_destinations(focus, ctx, false)
    }

    pub(super) fn open_copy_destinations(
        &mut self,
        focus: Option<egui::Id>,
        ctx: &egui::Context,
        distribute: bool,
    ) {
        if self.comparison.is_some() || !self.can_copy_to_many() {
            return;
        }
        let mut dialog = Dialog {
            sources: self.selected(),
            choices: Vec::new(),
            seen: HashSet::new(),
            access: self.settings.sftp_access.clone(),
            preview: Phase::Ready,
            distribute,
            confirmed: false,
            picker: None,
            error: None,
        };
        let here = &self.tab().path;
        for folder in self
            .panes
            .iter()
            .flat_map(|pane| pane.tabs.iter().map(|tab| &tab.path))
            .chain(self.bookmarks.iter().map(|bookmark| &bookmark.location))
            .chain(&self.settings.sftp_profiles)
        {
            if folder != here {
                dialog.add(folder.clone(), false);
            }
        }
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::MultiCopy(Box::new(dialog)),
            focus,
            ctx,
        ));
    }
}
