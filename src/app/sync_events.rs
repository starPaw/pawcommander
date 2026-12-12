//! Sync observations are opt-in. A signal can open a preview only through
//! the user's explicit action. No monitor has a queue or credential handle.
mod trigger;

use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse},
    folder_sync::FolderSyncDialog,
    monitor::{Mode, Monitor},
    sync_profiles::SyncProfile,
    PawCommander,
};
use crate::{
    i18n::{
        display::{integer, launch_location},
        text,
    },
    operations::TransferError,
};
use eframe::egui;
use std::time::Duration;
use trigger::{Binding, Clock, Edges, Request, Side, Signal, Trigger};
pub(super) use trigger::{Config, Guard};

const MAX_EVENTS: usize = 8;

fn profile_for(profiles: &[SyncProfile], id: Binding) -> Option<(usize, &SyncProfile)> {
    let mut matched = profiles
        .iter()
        .enumerate()
        .filter(|(_, p)| p.event_binding() == Some(id));
    let entry = matched.next()?;
    matched.next().is_none().then_some(entry)
}

struct Watch {
    config: Config,
    since: Clock,
    monitor: Monitor<Option<Signal>>,
    edges: Edges,
    status: String,
}

impl Watch {
    fn new(config: Config) -> Self {
        let seconds = match config.trigger {
            Trigger::Disk(..) => 8,
            Trigger::Server(_) => 30,
            Trigger::Daily { .. } => 10,
        };
        Self {
            config,
            since: Clock::now(),
            monitor: Monitor::new(Duration::from_secs(seconds)),
            edges: Edges::default(),
            status: text!("Наблюдение выключено.").into(),
        }
    }

    fn set(&mut self, mode: Mode) {
        self.monitor.set(mode);
        self.edges.dismiss();
        self.since = Clock::now();
        self.status = match mode {
            Mode::Paused => text!("Наблюдение на паузе."),
            Mode::Off => text!("Наблюдение выключено."),
            Mode::Watching => text!("Проверяем событие…"),
        }
        .into();
    }

    fn request(&self, profiles: &[SyncProfile]) -> Option<Request> {
        let (_, profile) = profile_for(profiles, self.config.profile)?;
        let folders = profile.folders()?;
        self.config.trigger.compatible(&folders).then_some(Request {
            trigger: self.config.trigger,
            folders,
            since: self.since,
        })
    }

    fn update(&mut self, result: Result<Option<Signal>, TransferError>) -> bool {
        let signal = match result {
            Ok(value) => value,
            Err(error) => {
                if matches!(self.config.trigger, Trigger::Disk(_, None)) {
                    self.set(Mode::Off)
                }
                self.edges.probe_failed();
                self.status = crate::i18n::file_error(&error);
                return false;
            }
        };
        if let Trigger::Disk(side, None) = self.config.trigger {
            if let Some(Signal::Disk(disk)) = &signal {
                self.config.trigger = Trigger::Disk(side, Some(disk.uuid));
            } else {
                self.set(Mode::Off);
                self.status=text!("Подключите отдельный локальный диск с папкой профиля и запустите проверку снова.").into();
                return false;
            }
        }
        let present = signal.is_some();
        let fresh = self.edges.observe(signal, &mut self.config);
        self.status = if self.edges.pending() {
            text!("Предложение синхронизации")
        } else if present {
            text!("Это событие уже обработано.")
        } else {
            match self.config.trigger {
                Trigger::Disk(..) => text!("Ожидаем диск и исходный путь."),
                Trigger::Server(_) => text!("Откройте сеанс SFTP для этого профиля."),
                Trigger::Daily { .. } => text!("Ожидаем назначенное время."),
            }
        }
        .into();
        fresh
    }

    fn poll(&mut self, ctx: &egui::Context, profiles: &[SyncProfile]) -> bool {
        let result = self.monitor.poll();
        if self.monitor.busy() {
            ctx.request_repaint_after(Duration::from_secs(1));
            return false;
        }
        let due = self.monitor.due(ctx);
        if result.is_none() && !due {
            return false;
        }
        let Some(request) = self.request(profiles) else {
            self.set(Mode::Off);
            self.status = text!("Профиль изменён или удалён. Создайте событие заново.").into();
            return false;
        };
        if let Some(result) = result {
            return self.update(result);
        }
        if let Err(error) = self
            .monitor
            .launch(ctx, move |cancel| request.check(cancel))
        {
            self.set(Mode::Off);
            self.status = crate::i18n::file_error(&error);
        }
        false
    }

    fn dismiss(&mut self) -> Option<Signal> {
        let signal = self.edges.dismiss()?;
        self.status = text!("Это событие уже обработано.").into();
        Some(signal)
    }
}

pub(super) struct Events {
    entries: Vec<Watch>,
    chosen: Option<Binding>,
    hour: u8,
    minute: u8,
    problem: Option<String>,
}

impl Events {
    pub(super) fn restore(saved: Vec<Config>) -> Self {
        let (hour, minute) = Clock::now().parts();
        let entries = saved
            .into_iter()
            .filter(|config| config.trigger.valid())
            .take(MAX_EVENTS)
            .map(Watch::new)
            .collect();
        Self {
            entries,
            chosen: None,
            hour,
            minute,
            problem: None,
        }
    }

    pub(super) fn saved(&self) -> Vec<Config> {
        self.entries
            .iter()
            .map(|w| w.config)
            .filter(|config| config.trigger.valid())
            .collect()
    }

    pub(super) fn caption(&self) -> String {
        let title = text!("События синхронизации");
        let ready = self.entries.iter().filter(|w| w.edges.pending()).count();
        if ready == 0 {
            title.into()
        } else {
            format!("{} · {title}", integer(ready))
        }
    }

    fn add(&mut self, profile: Binding, trigger: Trigger, since: Clock, ctx: &egui::Context) {
        let already = self.entries.iter().any(|entry| {
            entry.config.profile == profile
                && match (trigger, entry.config.trigger) {
                    (Trigger::Disk(a, _), Trigger::Disk(b, _)) => a == b,
                    _ => entry.config.trigger == trigger,
                }
        });
        if already {
            self.problem = Some(text!("Это событие уже есть у профиля.").into());
        } else if self.entries.len() >= MAX_EVENTS {
            self.problem = Some(text!("Можно наблюдать до восьми событий.").into());
        } else {
            let mut item = Watch::new(Config {
                profile,
                trigger,
                last_day: None,
            });
            item.set(Mode::Watching);
            item.since = since;
            self.entries.push(item);
            self.problem = None;
            ctx.request_repaint();
        }
    }

    fn configure(&mut self, ui: &mut egui::Ui, profiles: &[SyncProfile]) {
        let available: Vec<_> = profiles
            .iter()
            .filter_map(|p| Some((p.event_binding()?, p.event_name(), p.folders()?)))
            .collect();
        if available.is_empty() {
            ui.label(text!(
                "Сначала сохраните профиль в окне синхронизации папок."
            ));
            return;
        }
        if !available.iter().any(|(id, _, _)| Some(*id) == self.chosen) {
            self.chosen = Some(available[0].0);
        }
        let label = available
            .iter()
            .find(|(id, _, _)| Some(*id) == self.chosen)
            .map_or("", |(_, name, _)| *name);
        egui::ComboBox::from_id_salt("sync-event-profile")
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (id, name, _) in &available {
                    ui.selectable_value(&mut self.chosen, Some(*id), *name);
                }
            });
        let Some((id, _, folders)) = available.iter().find(|(id, _, _)| Some(*id) == self.chosen)
        else {
            return;
        };
        for side in [Side::Left, Side::Right] {
            let folder = &folders[side.index()];
            let trigger = if folder.local().is_some() {
                Trigger::Disk(side, None)
            } else {
                Trigger::Server(side)
            };
            ui.horizontal_wrapped(|ui| {
                if ui.button(trigger.label()).clicked() {
                    self.add(*id, trigger, Clock::now(), ui.ctx())
                }
                let path = launch_location(folder);
                ui.add(egui::Label::new(&path).truncate().selectable(true))
                    .on_hover_text(path);
            });
        }
        ui.horizontal_wrapped(|ui| {
            let hours = ui.label(text!("Местное время"));
            ui.add(
                egui::DragValue::new(&mut self.hour)
                    .range(0..=23)
                    .min_decimals(0),
            )
            .labelled_by(hours.id);
            let minutes = ui.label(text!("Минуты"));
            ui.add(egui::DragValue::new(&mut self.minute).range(0..=59))
                .labelled_by(minutes.id);
            if ui.button(text!("Добавить ежедневное событие")).clicked() {
                self.add(
                    *id,
                    Trigger::Daily {
                        hour: self.hour,
                        minute: self.minute,
                    },
                    Clock::now(),
                    ui.ctx(),
                );
            }
            if ui.button(text!("Сейчас и затем ежедневно")).clicked() {
                let since = Clock::now();
                let (hour, minute) = since.parts();
                self.add(*id, Trigger::Daily { hour, minute }, since, ui.ctx());
            }
        });
    }

    fn entry(
        ui: &mut egui::Ui,
        watch: &mut Watch,
        profiles: &[SyncProfile],
    ) -> (bool, Option<(usize, Guard)>) {
        let target = profile_for(profiles, watch.config.profile);
        let title = target.map_or_else(|| text!("Профиль недоступен"), |(_, p)| p.event_name());
        let mut open = None;
        let mut forget = false;
        ui.strong(format!("{} · {}", title, watch.config.trigger.label()));
        ui.label(&watch.status);
        if watch.edges.pending() {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        target.is_some(),
                        egui::Button::new(text!("Открыть план профиля…")),
                    )
                    .clicked()
                    && let Some((index, _)) = target
                    && let Some(request) = watch.request(profiles)
                    && let Some(signal) = watch.dismiss()
                {
                    open = Some((index, Guard { request, signal }));
                }
                if ui.button(text!("Пропустить событие")).clicked() {
                    watch.dismiss();
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if watch.monitor.mode() == Mode::Watching {
                if ui.button(text!("Пауза")).clicked() {
                    watch.set(Mode::Paused)
                }
            } else if ui
                .add_enabled(
                    target.is_some() && !watch.monitor.busy(),
                    egui::Button::new(text!("Начать наблюдение")),
                )
                .clicked()
            {
                watch.set(Mode::Watching);
                ui.ctx().request_repaint();
            }
            if ui.button(text!("Удалить событие")).clicked() {
                forget = true
            }
            if watch.monitor.busy() {
                ui.spinner();
            }
        });
        (forget, open)
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        profiles: &[SyncProfile],
    ) -> ComparisonResponse {
        let mut close = false;
        let mut open = None;
        let content = |ui: &mut egui::Ui| {
            ui.set_width((ctx.content_rect().width() - 54.0).clamp(260.0, 720.0));
            ui.heading(text!("События синхронизации"));
            ui.label(text!("Выберите профиль и условие. Наблюдение предложит открыть план. Файлы меняются только после применения плана."));
            let height = (ctx.content_rect().height() - 224.0).clamp(160.0, 540.0);
            let list = |ui: &mut egui::Ui| {
                self.configure(ui, profiles);
                ui.small(text!("При добавлении подключите диск. Для SFTP проверяется только уже открытый сеанс. После перезапуска включите наблюдение вручную."));
                if let Some(problem) = &self.problem {
                    ui.colored_label(ui.visuals().error_fg_color, problem);
                }
                let mut forget = None;
                for (i, watch) in self.entries.iter_mut().enumerate() {
                    ui.separator();
                    let (remove, event) =
                        ui.push_id(i, |ui| Self::entry(ui, watch, profiles)).inner;
                    if remove {
                        forget = Some(i);
                    }
                    if event.is_some() {
                        open = event;
                    }
                }
                if let Some(i) = forget {
                    self.entries.remove(i);
                    self.problem = None;
                }
            };
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, list);
            close = ui.button(text!("Закрыть")).clicked();
        };
        let modal = egui::Modal::new(egui::Id::unique("sync-events")).show(ctx, content);
        if close || modal.should_close() {
            ComparisonResponse::Close
        } else if let Some((index, guard)) = open {
            ComparisonResponse::PreviewSyncEvent(index, Box::new(guard))
        } else {
            ComparisonResponse::Open
        }
    }
}

impl PawCommander {
    pub(super) fn open_sync_events(&mut self, ctx: &egui::Context) {
        if self.volumes.ejecting() || self.conflict_open() || self.comparison.is_some() {
            return;
        }
        self.comparison = Some(ComparisonDialog::new(ComparisonBody::SyncEvents, None, ctx));
    }

    pub(super) fn poll_sync_events(&mut self, ctx: &egui::Context) {
        for watch in &mut self.sync_events.entries {
            if self.volumes.ejecting() && matches!(watch.config.trigger, Trigger::Disk(..)) {
                if watch.monitor.mode() == Mode::Watching && watch.monitor.busy() {
                    watch.monitor.set(Mode::Watching);
                }
                continue;
            }
            if watch.poll(ctx, &self.sync_profiles) && self.notice.is_none() {
                self.notice=Some((text!("Событие синхронизации. Откройте «События синхронизации» для просмотра плана.").into(),false));
            }
        }
    }

    pub(super) fn preview_sync_event(&mut self, index: usize, guard: Guard, ctx: &egui::Context) {
        if self.volumes.ejecting() || self.conflict_open() || self.comparison.is_some() {
            return;
        }
        let Some(profile) = self.sync_profiles.get(index) else {
            return;
        };
        if let Some(dialog) = FolderSyncDialog::for_event(index, profile, guard, ctx) {
            self.comparison = Some(ComparisonDialog::new(
                ComparisonBody::Sync(Box::new(dialog)),
                self.palette_focus_to_restore.take(),
                ctx,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_configuration_and_stale_registration_are_not_saved() {
        let items = [
            Trigger::Disk(Side::Right, None),
            Trigger::Daily {
                hour: 99,
                minute: 12,
            },
        ]
        .into_iter()
        .map(|trigger| Config {
            profile: [3; 32],
            trigger,
            last_day: None,
        })
        .collect();
        let observer = Events::restore(items);
        assert!(observer.saved().is_empty());
    }
    #[test]
    fn a_failed_check_reoffers_only_unacknowledged_events_after_recovery() {
        let mut watch = Watch::new(Config {
            profile: [4; 32],
            trigger: Trigger::Disk(Side::Left, None),
            last_day: None,
        });
        watch.set(Mode::Watching);
        let live = || {
            Ok(Some(Signal::Disk(
                crate::volumes::sync_event::Disk::fixture(8),
            )))
        };
        let offline = || Err(std::io::Error::other("temporary failure").into());
        assert!(watch.update(live()));
        assert!(!watch.update(offline()));
        assert!(!watch.edges.pending());
        assert!(!watch.update(offline()));
        assert!(watch.update(live()));
        assert!(watch.edges.pending());
        assert!(watch.dismiss().is_some());
        assert!(!watch.update(offline()));
        assert!(!watch.update(live()));
        assert!(!watch.edges.pending());
    }

    #[test]
    fn disk_capture_requires_a_live_and_unambiguous_volume() {
        let mut watch = Watch::new(Config {
            profile: [4; 32],
            trigger: Trigger::Disk(Side::Left, None),
            last_day: None,
        });
        watch.set(Mode::Watching);
        assert!(!watch.update(Ok(None)));
        assert!(watch.monitor.mode() == Mode::Off);
        watch.set(Mode::Watching);
        assert!(watch.update(Ok(Some(Signal::Disk(
            crate::volumes::sync_event::Disk::fixture(8)
        )))));
        assert!(watch.config.trigger.valid());
        watch.set(Mode::Paused);
        assert!(!watch.edges.pending());
        watch.set(Mode::Watching);
        assert!(!watch.update(Ok(Some(Signal::Disk(
            crate::volumes::sync_event::Disk::fixture(8)
        )))));
    }
}
