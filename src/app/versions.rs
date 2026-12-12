//! Local version history. File access, content checks, publication and expiry
//! always run on workers. A selected row is reloaded and verified at restore.
use super::{comparison::Phase, file_result::FileResult, PawCommander};
use crate::{
    i18n::{
        display::{date, integer, DateStyle},
        text,
    },
    vfs::{
        versions::{self, Report, Row},
        Location,
    },
};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const KEY: &str = "pawcommander.file_versions.v1";

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Retention {
    Week,
    #[default]
    Month,
    Quarter,
}
impl Retention {
    fn days(self) -> u16 {
        match self {
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    enabled: bool,
    keep: Retention,
}

pub(super) struct Versions {
    saved: Option<Settings>,
    damaged: bool,
    draft: Settings,
    pub(super) open: bool,
    search: String,
    phase: Phase<Report>,
    next: Option<Instant>,
    chosen: Option<Row>,
    consent: bool,
}

impl Versions {
    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let raw = storage.and_then(|storage| storage.get_string(KEY));
        let saved = raw.as_deref().and_then(|value| ron::from_str(value).ok());
        Self {
            saved,
            damaged: raw.is_some() && saved.is_none(),
            draft: saved.unwrap_or_default(),
            search: String::new(),
            open: false,
            phase: Phase::Ready,
            next: saved.map(|_| Instant::now()),
            chosen: None,
            consent: false,
        }
    }

    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        if let Some(settings) = self.saved {
            eframe::set_value(storage, KEY, &settings);
        }
    }

    pub(super) fn policy(&self, recovery: Option<PathBuf>) -> (bool, Option<PathBuf>) {
        if self.damaged {
            return (true, None);
        }
        (
            self.saved.is_some_and(|s| s.enabled),
            recovery.map(|path| path.join("versions-v1")),
        )
    }

    pub(super) fn manage(&mut self) {
        self.draft = self.saved.unwrap_or_default();
        self.open = true;
        self.chosen = None;
        self.consent = false;
        self.search.clear();
        self.next = Some(Instant::now());
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        active: &Location,
        busy: bool,
        available: bool,
    ) -> Option<(Row, Location)> {
        let mut restore = None;
        let mut close = false;
        let reviewing = self.chosen.is_some();
        let response = egui::Modal::new(egui::Id::unique("file_versions")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(265.0, 670.0));
            if let Some(row) = &self.chosen {
                let target = row.destination(active);
                ui.heading(text!("Восстановить версию?"));
                show_row(ui, row, true);
                ui.label(text!("Файл вернётся по исходному пути. Если там уже есть файл, его содержимое сначала сохранится как новая версия."));
                ui.label(text!("Восстанавливается содержимое файла. Права, расширенные атрибуты и даты могут измениться."));
                if target.is_none() {
                    ui.colored_label(ui.visuals().warn_fg_color, text!("Откройте исходное подключение SFTP в активной панели."));
                }
                ui.checkbox(&mut self.consent, text!("Я проверил путь и выбранную версию"));
                ui.horizontal(|ui| {
                    close = ui.button(text!("Отмена")).clicked();
                    let allowed = !busy && self.consent && target.is_some();
                    if !close
                        && ui.add_enabled(allowed, egui::Button::new(text!("Восстановить версию"))).clicked()
                        && let Some(target) = target
                    {
                        restore = Some((row.clone(), target));
                    }
                });
            } else {
                self.controls(ui, busy, available);
                self.rows(ui, busy, available);
                ui.horizontal(|ui| {
                    close = ui.button(text!("Закрыть")).clicked();
                    let available = !busy && !matches!(self.phase, Phase::Running(_));
                    if ui.add_enabled(available, egui::Button::new(text!("Обновить список"))).clicked() {
                        self.next = Some(Instant::now());
                        ctx.request_repaint();
                    }
                });
            }
        });
        if restore.is_some() {
            self.open = false;
            self.chosen = None;
        } else if close || response.should_close() {
            if reviewing {
                self.chosen = None;
                self.consent = false;
            } else {
                self.open = false;
            }
        }
        restore
    }

    fn controls(&mut self, ui: &mut egui::Ui, busy: bool, available: bool) {
        ui.heading(text!("Версии файлов"));
        if self.damaged {
            ui.colored_label(ui.visuals().warn_fg_color, text!("Настройка версий повреждена. Замена файлов приостановлена до сохранения настройки."));
        } else if !available && self.draft.enabled {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Хранилище версий недоступно. Замена остановлена."),
            );
        }
        ui.add_enabled_ui(!busy, |ui| {
            ui.checkbox(&mut self.draft.enabled, text!("Сохранять файл перед заменой"));
            ui.small(text!("Содержимое локальных файлов и файлов SFTP хранится на этом Mac без дополнительного шифрования."));
            ui.horizontal_wrapped(|ui| {
                ui.label(text!("Хранить, дней"));
                for keep in [Retention::Week, Retention::Month, Retention::Quarter] {
                    ui.selectable_value(&mut self.draft.keep, keep, keep.days().to_string());
                }
                if ui
                    .add_enabled(
                        (self.damaged || self.saved.unwrap_or_default() != self.draft) && !matches!(self.phase, Phase::Running(_)),
                        egui::Button::new(text!("Сохранить настройки версий")),
                    )
                    .clicked()
                {
                    self.saved = Some(self.draft);
                    self.damaged = false;
                    self.next = Some(Instant::now());
                }
            });
            ui.small(text!("При сокращении срока старые версии удалятся после сохранения. Очистка продолжится и при отключённой записи версий."));
        });
    }

    fn rows(&mut self, ui: &mut egui::Ui, busy: bool, available: bool) {
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text(text!("Фильтр по пути"))
                .desired_width(f32::INFINITY),
        );
        match &self.phase {
            Phase::Ready | Phase::Running(_) => {
                ui.spinner();
            }
            Phase::Failed(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    error.message(text!("Версии файлов")),
                );
            }
            Phase::Stopped => (),
            Phase::Finished(report) => {
                let needle = self.search.to_lowercase();
                let found: Vec<_> = report
                    .rows
                    .iter()
                    .filter(|row| {
                        needle.is_empty() || display(&row.target).to_lowercase().contains(&needle)
                    })
                    .collect();
                if report.pruning_paused {
                    ui.small(text!(
                        "Хранилище защищено. Удаление старых версий приостановлено."
                    ));
                }
                if report.skipped > 0 || report.expired > 0 {
                    ui.small(format!(
                        "{} {} · {} {}",
                        text!("Удалено по сроку"),
                        report.expired,
                        text!("Пропущено при проверке"),
                        report.skipped
                    ));
                }
                if found.is_empty() {
                    ui.weak(text!("Подходящих версий нет"));
                }
                egui::ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - 425.0).clamp(95.0, 300.0))
                    .show_rows(ui, 54.0, found.len(), |ui, range| {
                        for &row in &found[range] {
                            ui.push_id(row, |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(
                                            !busy && available,
                                            egui::Button::new(text!("Восстановить…")),
                                        )
                                        .clicked()
                                    {
                                        self.chosen = Some(row.clone());
                                        self.consent = false;
                                    }
                                    ui.vertical(|ui| show_row(ui, row, false));
                                });
                                ui.separator();
                            });
                        }
                    });
            }
        }
    }
}

fn display(target: &Location) -> String {
    match target {
        Location::Local(path) => format!("{path:?}"),
        Location::Sftp { endpoint, path } => {
            format!("{} · {path:?}", endpoint.label().escape_debug())
        }
        Location::Archive { .. } => target.display().escape_debug().to_string(),
    }
}

fn show_row(ui: &mut egui::Ui, row: &Row, full: bool) {
    let time = chrono::DateTime::from_timestamp(row.created as i64, 0)
        .map(|instant| date(instant.with_timezone(&chrono::Local), DateStyle::Seconds))
        .unwrap_or_default();
    ui.strong(format!("{time} · {} B", integer(row.size)));
    let path = display(&row.target);
    if full {
        ui.add(egui::Label::new(path).wrap().selectable(true));
    } else {
        ui.add(egui::Label::new(path.clone()).truncate())
            .on_hover_text(path);
    }
}

impl PawCommander {
    pub(super) fn poll_versions(&mut self, ctx: &egui::Context) {
        self.versions.phase.poll();
        if self.jobs.is_busy()
            || matches!(self.versions.phase, Phase::Running(_))
            || self.versions.chosen.is_some()
            || self.versions.next.is_none_or(|due| due > Instant::now())
        {
            return;
        }
        let (_, root) = self.versions.policy(self.recovery.directory());
        let Some(root) = root else {
            self.versions.phase = Phase::Finished(Report::default());
            self.versions.next = None;
            return;
        };
        let protected = self.protection.version_roots();
        let days = self
            .versions
            .saved
            .map_or(0, |settings| settings.keep.days());
        self.versions.phase = Phase::start(ctx, move |progress| {
            versions::scan(
                &root,
                days,
                crate::result_history::now(),
                protected.as_deref(),
                progress,
            )
        });
        self.versions.next = self
            .versions
            .saved
            .map(|_| Instant::now() + Duration::from_secs(86_400));
    }

    pub(super) fn show_versions(&mut self, ctx: &egui::Context) {
        let active = self.tab().path.clone();
        let (_, root) = self.versions.policy(self.recovery.directory());
        let Some((row, target)) =
            self.versions
                .show(ctx, &active, self.jobs.is_busy(), root.is_some())
        else {
            return;
        };
        let Some(root) = root else { return };
        let title = text!("Восстановить версию");
        self.start_file_job(
            ctx,
            title,
            format!("{title} · {}", display(&target)),
            move |progress| {
                progress.results.plan_selected_items([target.clone()]);
                progress.results.begin(&target);
                let result = versions::restore(&root, &row, &target, progress)
                    .map(|()| format!("{} · {}", text!("Версия восстановлена"), display(&target)));

                if result.is_ok() {
                    progress
                        .activity
                        .record(super::activity::Kind::VersionRestored, &target);
                }
                FileResult::Action {
                    result,
                    target: Some(target),
                    stopped: None,
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Storage(Option<String>);
    impl eframe::Storage for Storage {
        fn get_string(&self, key: &str) -> Option<String> {
            assert_eq!(key, KEY);
            self.0.clone()
        }
        fn set_string(&mut self, key: &str, value: String) {
            assert_eq!(key, KEY);
            self.0 = Some(value);
        }
        fn remove_string(&mut self, key: &str) {
            assert_eq!(key, KEY);
            self.0 = None;
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn version_settings_are_opt_in_and_explicitly_saved() {
        let mut storage = Storage::default();
        let mut panel = Versions::load(None);
        assert!(!panel.policy(None).0);
        panel.manage();
        panel.draft.enabled = true;
        panel.draft.keep = Retention::Week;
        panel.save(&mut storage);
        assert!(storage.0.is_none());
        panel.saved = Some(panel.draft);
        panel.save(&mut storage);
        let reopened = Versions::load(Some(&storage));
        assert!(reopened.policy(None).0);
        assert_eq!(reopened.draft.keep.days(), 7);
    }

    #[test]
    fn version_settings_damage_cannot_disable_recording_or_erase_the_original_setting() {
        let mut storage = Storage(Some("corrupt setting".into()));
        let panel = Versions::load(Some(&storage));
        assert_eq!(panel.policy(Some("/recovery".into())), (true, None));
        panel.save(&mut storage);
        assert_eq!(storage.0.as_deref(), Some("corrupt setting"));
    }
}
