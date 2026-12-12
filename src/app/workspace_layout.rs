//! Named snapshots deliberately omit shell state, input, credentials and navigation history.
use super::state::{NamedWorkspace, PaneLayout, SavedPath, Settings, WorkspaceSession};
use super::{Location, Pane, PawCommander};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

const VERSION: u8 = 1;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    version: u8,
    panes: WorkspaceSession,
    layout: PaneLayout,
    split: bool,
    preview: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal: Option<SavedPath>,
}

fn absolute(path: &Path) -> bool {
    path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&0)
}

fn usable(location: Location) -> bool {
    match location {
        Location::Archive { archive, path } => {
            absolute(&archive)
                && path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
                && !path.as_os_str().as_encoded_bytes().contains(&0)
        }
        Location::Local(path) | Location::Sftp { path, .. } => absolute(&path),
    }
}

impl Snapshot {
    fn capture(app: &PawCommander, include_terminal: bool) -> Self {
        let panes = std::array::from_fn(|index| {
            let pane = &app.panes[index];
            let mut session = pane.session();
            for (saved, tab) in session.tabs.iter_mut().zip(&pane.tabs) {
                // Capture only the current folder, not paths from previous projects.
                saved.history.clear();
                saved.history_index = 0;
                let view = tab.folder_view(&app.settings, index, &app.folder_views);
                saved.workspace_view = Some(view);
                saved.workspace_filter.clone_from(&tab.filter);
            }
            session
        });
        Self {
            version: VERSION,
            panes: WorkspaceSession {
                panes,
                active: app.active,
            },
            layout: app.settings.pane_layout.clone(),
            split: app.settings.split,
            preview: app.settings.preview,
            terminal: app
                .last_linked_folder
                .as_deref()
                .filter(|path| include_terminal && absolute(path))
                .map(SavedPath::from),
        }
    }

    pub(super) fn terminal_folder(&self) -> Option<PathBuf> {
        self.terminal
            .clone()?
            .into_path()
            .filter(|path| absolute(path))
    }

    // Validate the entire layout before replacing a single live pane. Existence
    // and access checks belong to the directory worker when a tab becomes visible.
    pub(super) fn compatible(&self) -> bool {
        self.version == VERSION
            && self.panes.active <= usize::from(self.split)
            && self
                .layout
                .fractions
                .iter()
                .all(|fraction| (0.0..=1.0).contains(fraction))
            && (self.terminal.is_none() || self.terminal_folder().is_some())
            && self.panes.panes.iter().all(|pane| {
                pane.current < pane.tabs.len()
                    && pane
                        .tabs
                        .windows(2)
                        .all(|pair| pair[0].pinned || !pair[1].pinned)
                    && pane.tabs.iter().all(|tab| {
                        tab.workspace_view.is_some()
                            && tab.history.is_empty()
                            && tab.path.clone().into_location().is_some_and(usable)
                    })
            })
    }

    pub(super) fn restore(
        self,
        settings: &mut Settings,
        last_folder: &mut Option<PathBuf>,
        ctx: &egui::Context,
    ) -> (Vec<Pane>, usize) {
        *last_folder = self.terminal_folder();
        settings.split = self.split;
        settings.pane_layout = self.layout;
        settings.preview = self.preview;
        let panes = self
            .panes
            .panes
            .into_iter()
            .map(|pane| Pane::from_session(pane, Path::new("/"), ctx))
            .collect();
        (panes, self.panes.active)
    }
}

impl PawCommander {
    pub(super) fn save_layout(&mut self, name: String, include_terminal: bool) {
        let name = name.trim();
        if name.is_empty() || self.workspace_name_taken(name, None) {
            return;
        }
        let snapshot = Snapshot::capture(self, include_terminal);
        if !snapshot.compatible() {
            self.workspace_layout_error();
            return;
        }
        self.workspaces.push(NamedWorkspace {
            name: name.into(),
            folders: std::array::from_fn(|index| (&self.panes[index].tab().path).into()),
            layout: Some(Box::new(snapshot)),
        });
    }

    pub(super) fn restore_layout(&mut self, snapshot: Snapshot, ctx: &egui::Context) {
        if !snapshot.compatible() {
            self.workspace_layout_error();
            return;
        }
        // Never send a folder from a saved profile to a live terminal.
        if let Some(terminal) = &mut self.embedded_terminal {
            terminal.detach_workspace();
        }
        self.linked_navigation = None;
        (self.panes, self.active) =
            snapshot.restore(&mut self.settings, &mut self.last_linked_folder, ctx);
        self.preview.refresh();
        self.directory_tree.refresh();
        ctx.request_repaint();
    }

    fn workspace_layout_error(&mut self) {
        self.notice = Some((
            crate::i18n::text!(
                "Не удалось восстановить расположение вкладок. Проверьте сохранённое пространство."
            )
            .into(),
            true,
        ));
    }
}
