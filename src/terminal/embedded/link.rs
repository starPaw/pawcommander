//! Optional, explicit local zsh mode. Never parse PTY output, inject keystrokes or
//! run cd through the terminal's input queue. A private channel reports prompts.
use crate::i18n::text;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod bridge;
pub(super) use bridge::Bridge;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Waiting,
    Ready,
    Failed,
    Disconnected,
}

#[derive(Default)]
pub(super) struct Wire {
    generation: u64,
    request: Option<PathBuf>,
    reply: Option<(Status, PathBuf)>,
    disconnected: bool,
}

pub(super) type Shared = Arc<Mutex<Wire>>;

pub(super) struct Link {
    shared: Shared,
    pub(super) enabled: bool,
    pane: Option<(u64, PathBuf)>,
    pub(super) current: Option<PathBuf>,
    status: Status,
}

impl Link {
    pub(super) fn new() -> Self {
        Self {
            shared: Shared::default(),
            enabled: true,
            pane: None,
            current: None,
            status: Status::Waiting,
        }
    }

    pub(super) fn generation(&self) -> u64 {
        self.shared.lock().unwrap().generation
    }

    pub(super) fn wire(&self) -> Shared {
        self.shared.clone()
    }

    // The active local tab wins over a response sent for another tab, even
    // when the two tabs previously displayed the same path. A transition to
    // None cancels the last pending request in zsh, including during a job.
    pub(super) fn update(
        &mut self,
        tab: u64,
        folder: Option<&Path>,
        allow_navigation: bool,
    ) -> Option<PathBuf> {
        let target = folder
            .filter(|path| self.enabled && path.is_absolute())
            .map(|path| (tab, path));
        let mut wire = self.shared.lock().unwrap();
        if wire.disconnected {
            self.status = Status::Disconnected;
            return None;
        }
        if target != self.pane.as_ref().map(|(id, path)| (*id, path.as_path())) {
            self.pane = target.map(|(id, path)| (id, path.to_owned()));
            wire.generation += 1;
            wire.request = self.pane.as_ref().map(|(_, path)| path.clone());
            wire.reply = None;
            self.status = Status::Waiting;
        }
        let (status, path) = wire.reply.as_ref()?;
        self.status = *status;
        if self.current.as_ref() != Some(path) {
            self.current = Some(path.clone());
        }
        if allow_navigation && *status == Status::Ready {
            let (_, pane) = self.pane.as_mut()?;
            if path != pane {
                // Acknowledge here so the navigation doesn't echo back as cd.
                pane.clone_from(path);
                return Some(path.clone());
            }
        }
        None
    }

    pub(super) fn header(&mut self, ui: &mut egui::Ui, interactive: bool) {
        let live = self.status != Status::Disconnected;
        ui.add_enabled(interactive && live, egui::Checkbox::new(&mut self.enabled, text!("Связь с панелью")))
            .on_hover_text(text!("Локальная zsh без пользовательских настроек. Смена папки ждёт пустой строки ввода. При включении приоритет у активной панели."));
        let label = match self.status {
            Status::Disconnected => Some(text!("Связь с zsh недоступна")),
            _ if !self.enabled => None,
            _ if self.pane.is_none() => Some(text!("Нужна локальная папка")),
            Status::Waiting => Some(text!("Ожидание пустой строки zsh")),
            Status::Failed => Some(text!("Папка недоступна в zsh")),
            Status::Ready => None,
        };
        if let Some(label) = label {
            ui.label(label);
        }
        if let Some(path) = &self.current {
            let label = format!("zsh · {}", path.display().to_string().escape_debug());
            ui.add(egui::Label::new(&label).truncate())
                .on_hover_text(label);
        }
    }
}

#[cfg(test)]
mod tests;
