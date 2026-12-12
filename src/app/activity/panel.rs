use super::{valid, Entry, Feed, Kind, MAX_PROJECTS};
use crate::app::PawCommander;
use crate::i18n::{display, text};
use crate::vfs::Location;
use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Opened => text!("Открыто"),
            Self::Created => text!("Создано"),
            Self::Copied => text!("Скопировано"),
            Self::Replaced => text!("Заменено при копировании"),
            Self::FinderTagsChanged => text!("Изменены теги Finder"),
            Self::ArchiveUpdated => text!("Изменён архив"),
            Self::VersionRestored => text!("Версия восстановлена"),
            Self::Restored => text!("Возвращено на прежнее место"),
            Self::Renamed => text!("Переименовано"),
            Self::Moved => text!("Перемещено"),
        }
    }
}

fn path_text(path: &Path) -> String {
    path.display().to_string().escape_debug().to_string()
}

impl Entry {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.kind.label().to_lowercase().contains(query)
            || self.path.to_string_lossy().to_lowercase().contains(query)
            || self
                .from
                .as_ref()
                .is_some_and(|path| path.to_string_lossy().to_lowercase().contains(query))
    }

    fn row(&self, ui: &mut egui::Ui) -> bool {
        let mut reveal = false;
        ui.horizontal_wrapped(|ui| {
            if let Some(time) = chrono::DateTime::from_timestamp(self.time, 0) {
                ui.weak(display::date(
                    time.with_timezone(&chrono::Local),
                    display::DateStyle::Seconds,
                ));
            }
            ui.strong(self.kind.label());
            reveal = ui.small_button(text!("Показать в панели")).clicked();
        });
        if let Some(source) = &self.from {
            let from = format!("{} ->", path_text(source));
            ui.add(egui::Label::new(egui::RichText::new(&from).weak()).truncate())
                .on_hover_text(from);
        }
        let path = path_text(&self.path);
        ui.add(egui::Label::new(&path).truncate())
            .on_hover_text(path);
        ui.separator();
        reveal
    }
}

type Groups<'a> = Vec<(&'a Path, Vec<&'a Entry>)>;

impl Feed {
    // The first event in each group fixes its position. Both projects and
    // events stay newest-first even when the system clock changes.
    pub(super) fn groups<'a>(&'a self, entries: &'a VecDeque<Entry>) -> Groups<'a> {
        let query = self.query.trim().to_lowercase();
        let mut indices = HashMap::new();
        let mut groups: Groups<'a> = Vec::new();
        for entry in entries.iter().filter(|e| e.matches(&query)) {
            let key = if self.grouped {
                self.project(&entry.path)
            } else {
                Path::new("")
            };
            let index = *indices.entry(key).or_insert_with(|| {
                groups.push((key, Vec::new()));
                groups.len() - 1
            });
            groups[index].1.push(entry);
        }
        groups
    }

    fn project_picker(&mut self, ui: &mut egui::Ui, current: Option<&Path>) {
        ui.label(text!(
            "Подпапки относятся к ближайшему проекту. Остальные записи сгруппированы по папкам."
        ));
        if let Some(folder) = current.filter(|path| valid(path)) {
            let known = self.projects.iter().any(|root| root == folder);
            if !known
                && self.enabled
                && self.projects.len() < MAX_PROJECTS
                && ui.button(text!("Сделать текущую папку проектом")).clicked()
            {
                self.projects.push(folder.to_owned());
            }
            if !known && self.projects.len() == MAX_PROJECTS {
                ui.label(text!(
                    "Уже выбрано 16 проектов. Уберите один, чтобы добавить новый."
                ));
            }
        }
        let mut remove = None;
        for (index, root) in self.projects.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button(text!("Убрать из проектов")).clicked() {
                    remove = Some(index);
                }
                let name = path_text(root);
                ui.add(egui::Label::new(&name).truncate())
                    .on_hover_text(name);
            });
        }
        if let Some(index) = remove {
            self.projects.remove(index);
        }
    }

    fn entries(
        &mut self,
        ui: &mut egui::Ui,
        current: Option<&Path>,
        entries: &VecDeque<Entry>,
    ) -> Option<PathBuf> {
        let mut jump = None;
        ui.horizontal_wrapped(|ui| {
            let toggle = if self.enabled {
                text!("Остановить запись")
            } else {
                text!("Начать запись")
            };
            if ui.button(toggle).clicked() {
                self.toggle();
            }
            if ui
                .add_enabled(
                    !entries.is_empty() || !self.projects.is_empty(),
                    egui::Button::new(text!("Очистить ленту")),
                )
                .clicked()
            {
                self.confirm_clear = true;
            }
            if !self.enabled {
                ui.weak(text!("Запись выключена"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.grouped, false, text!("По времени"));
            ui.selectable_value(&mut self.grouped, true, text!("По проектам"));
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(text!("Путь или действие"))
                    .desired_width(220.0),
            );
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 255.0).clamp(80.0, 430.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.grouped {
                    self.project_picker(ui, current);
                    ui.separator();
                }
                let groups = self.groups(entries);
                if groups.is_empty() {
                    ui.label(if entries.is_empty() {
                        text!("В ленте пока нет записей")
                    } else {
                        text!("Нет подходящих записей")
                    });
                }
                for (project, rows) in groups {
                    if self.grouped {
                        let name = path_text(project);
                        ui.add(egui::Label::new(egui::RichText::new(&name).strong()).truncate())
                            .on_hover_text(name);
                    }
                    for row in rows {
                        if row.row(ui) {
                            jump = Some(row.path.clone());
                        }
                    }
                }
            });
        jump
    }

    fn panel(&mut self, ctx: &egui::Context, current: Option<&Path>) -> Option<PathBuf> {
        let mut jump = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("local_activity")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(240.0, 670.0));
            ui.horizontal_wrapped(|ui| {
                ui.heading(text!("Лента активности"));
                close = ui.button(text!("Закрыть")).clicked();
            });
            ui.label(text!("В профиле на этом Mac сохраняются время, действие и локальные пути для 200 последних событий PawCommander."));
            let entries = self.snapshot();
            if self.confirm_clear {
                ui.label(text!("Удалить все записи и список проектов? Настройка записи сохранится."));
                ui.horizontal_wrapped(|ui| {
                    if ui.button(text!("Отмена")).clicked() { self.confirm_clear = false; }
                    if ui.button(text!("Удалить записи и проекты")).clicked() { self.clear(); }
                });
                return;
            }
            jump = self.entries(ui, current, &entries);
        });
        if close || modal.should_close() || jump.is_some() {
            self.open = false;
            self.confirm_clear = false;
            self.query.clear();
        }
        jump
    }
}

impl PawCommander {
    pub(in crate::app) fn show_activity(&mut self, ctx: &egui::Context) {
        if !self.activity.open {
            return;
        }
        let folder = self.panes[self.active].tab().path.local();
        if let Some(path) = self.activity.panel(ctx, folder) {
            if path.parent().is_some() {
                self.reveal_search_result(Location::Local(path), ctx);
            } else {
                self.tab_mut().navigate(Location::Local(path), ctx);
            }
        }
    }
}
