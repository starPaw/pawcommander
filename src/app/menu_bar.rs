//! An opt-in AppKit status item. The main window remains the sole owner of
//! navigation and transfer controls. No file is launched from the menu.
mod native;
#[cfg(test)]
mod tests;

use super::{actions::Action, PawCommander};
use crate::{i18n::text, operations::PauseState, vfs::Location};
use eframe::egui;
use std::path::{Path, PathBuf};

const KEY: &str = "pawcommander.menu_bar";
const LIMIT: usize = 12;

#[derive(Clone, PartialEq, Eq)]
enum Intent {
    Focus,
    Favorites,
    Bookmark(u64, Location),
    Recent(PathBuf),
    Activity,
    Shelf,
    ShelfItem(Location),
    Transfers,
    History,
    Hide,
    Quit,
}

#[derive(PartialEq, Eq)]
struct Row {
    title: String,
    intent: Option<Intent>,
}
impl Row {
    fn link(title: impl Into<String>, intent: Intent) -> Self {
        Self {
            title: title.into(),
            intent: Some(intent),
        }
    }
    fn note(text: &str) -> Self {
        Self {
            title: text.to_owned(),
            intent: None,
        }
    }
}

#[derive(PartialEq, Eq)]
struct Group {
    title: String,
    rows: Vec<Row>,
    links: Vec<Row>,
}

impl Group {
    fn new(label: &str, count: usize, mut rows: Vec<Row>, links: Vec<Row>) -> Self {
        if rows.is_empty() {
            rows.push(Row::note(text!("Пока нет элементов")));
        }
        // Avoid indistinguishable actions for identically named entries.
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for row in &mut rows {
            let number = counts.entry(row.title.clone()).or_default();
            *number += 1;
            if *number > 1 {
                row.title.push_str(&format!(" · #{number}"));
            }
        }
        Self {
            title: format!("{label} · {count}"),
            rows,
            links,
        }
    }
}

#[derive(PartialEq, Eq)]
struct Model {
    groups: [Group; 4],
    badge: usize,
}

#[derive(Default)]
pub(super) struct MenuBar {
    enabled: bool,
    keep_running: bool,
    native: Option<native::Native>,
    pub(super) reveal_queue: Option<bool>,
    pub(super) reveal_favorites: Option<bool>,
}

impl MenuBar {
    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        Self {
            enabled: storage.is_some_and(|s| s.get_string(KEY).as_deref() == Some("true")),
            keep_running: storage.is_some_and(|s| {
                s.get_string("pawcommander.keep_running").as_deref() == Some("true")
            }),
            ..Self::default()
        }
    }
    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        if self.keep_running {
            storage.set_string("pawcommander.keep_running", "true".to_owned());
        } else {
            storage.remove_string("pawcommander.keep_running");
        }
        if self.enabled {
            storage.set_string(KEY, "true".to_owned());
        } else {
            storage.remove_string(KEY);
        }
    }
    pub(super) fn detach(&mut self) {
        self.native = None;
    }

    pub(super) fn keeps_window_alive(&self) -> bool {
        self.keep_running && self.native.is_some()
    }

    pub(super) fn setting(&mut self, ui: &mut egui::Ui) {
        let response = ui
            .checkbox(&mut self.enabled, text!("PawCommander в строке меню"))
            .on_hover_text(text!(
                "Показывать избранное, недавние файлы, полку и передачи, пока приложение открыто."
            ));
        if response.changed() {
            if !self.enabled {
                self.detach();
            }
            ui.ctx().request_repaint();
        }
        ui.add_enabled(
            self.enabled,
            egui::Checkbox::new(
                &mut self.keep_running,
                text!("Оставлять в строке меню при закрытии окна"),
            ),
        );
    }
}

// One line per AppKit item. Never render a full address, connection label,
// transfer description or an invisible bidirectional control in this menu.
fn short(value: &str) -> String {
    let mut chars = value.chars().map(|ch| match ch {
        c if c.is_control() => ' ',
        '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' => ' ',
        other => other,
    });
    let mut label = chars
        .by_ref()
        .take(52)
        .collect::<String>()
        .trim()
        .to_owned();
    if chars.next().is_some() {
        label.push('…');
    }
    if label.is_empty() {
        label.push('…');
    }
    label
}
fn leaf(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| "/".to_owned(), |name| short(&name.to_string_lossy()))
}
fn item_title(path: &Location) -> String {
    let name = leaf(path.path());
    if path.remote() {
        format!("SFTP · {name}")
    } else {
        name
    }
}
fn favorite(name: &str, path: &Location) -> String {
    if name.trim().is_empty() || name.contains(['/', '@', ':']) || path.remote() {
        item_title(path)
    } else {
        short(name)
    }
}

fn percent(bytes: u64, total: u64) -> Option<u64> {
    (total != 0).then(|| ((bytes as u128 * 100) / (total as u128)).min(100) as u64)
}

fn queue_row(index: usize, state: &str, label: &str, value: Option<u64>) -> Row {
    let mut title = format!("{}. {state}", index + 1);
    if let Some(percent) = value {
        title.push_str(&format!(" · {percent}%"));
    }
    if !label.is_empty() && !label.contains(['/', '@', ':']) {
        title.push_str(" · ");
        title.push_str(&short(label));
    }
    Row::link(title, Intent::Transfers)
}

// Keep the full queue count, but never allocate a menu row or take a
// progress snapshot for a transfer outside the visible prefix.
#[derive(Default)]
struct TransferRows {
    total: usize,
    visible: Vec<Row>,
}

impl TransferRows {
    fn push(&mut self, build: impl FnOnce(usize) -> Row) {
        let index = self.total;
        self.total += 1;
        if index < LIMIT {
            self.visible.push(build(index));
        }
    }
}

impl PawCommander {
    pub(super) fn toggle_menu_bar(&mut self, ctx: &egui::Context) {
        self.menu_bar.enabled = !self.menu_bar.enabled;
        if !self.menu_bar.enabled {
            self.menu_bar.detach();
        }
        ctx.request_repaint();
    }

    fn transfer_menu(&mut self) -> (Group, usize) {
        let mut rows = TransferRows::default();
        for (job, _) in self.jobs.active_mut() {
            let Some(interaction) = &job.transfer else {
                continue;
            };
            rows.push(|index| {
                let stopping = job.progress.cancel.is_requested();
                let pause = job.progress.pause_state();
                let progress = job.progress.snapshot();
                let state = if stopping {
                    text!("Остановка…")
                } else if interaction.conflict.is_some() || progress.waiting_for_conflict {
                    text!("Ожидается решение")
                } else if pause == Some(PauseState::Paused) {
                    text!("Передача приостановлена")
                } else if pause == Some(PauseState::Requested) {
                    text!("Запрошена пауза")
                } else if progress.verification.is_some() {
                    text!("Проверка копии")
                } else {
                    text!("Идёт передача")
                };
                let value = if let Some(v) = &progress.verification {
                    percent(v.read, v.expected)
                } else {
                    progress
                        .transfer
                        .as_ref()
                        .and_then(|t| percent(t.written, t.expected?))
                };
                queue_row(index, state, &job.label, value)
            });
        }
        let active = rows.total;
        for job in &self.jobs.pending {
            if job.transfer.is_some() {
                rows.push(|index| queue_row(index, text!("Ожидает в очереди"), &job.label, None));
            }
        }
        let total = rows.total;
        let mut links = Vec::new();
        if total > 0 {
            links.push(Row::link(
                text!("Показать очередь в окне"),
                Intent::Transfers,
            ));
        }
        links.push(Row::link(text!("Журнал результатов"), Intent::History));
        let mut group = Group::new(text!("Передачи"), total, rows.visible, links);
        if total > 0 {
            group.title = format!(
                "{} · {} {} · {} {}",
                text!("Передачи"),
                text!("Активных"),
                active,
                text!("Ожидающих"),
                total - active
            );
        }
        (group, total)
    }

    fn menu_model(&mut self, tracking: bool) -> Option<Model> {
        // AppKit retains the current menu until the user finishes choosing.
        // Leave the model and targets alone throughout that nested event loop.
        if tracking {
            return None;
        }

        let favorites = self
            .bookmarks
            .iter()
            .take(LIMIT)
            .map(|bookmark| {
                Row::link(
                    favorite(&bookmark.name, &bookmark.location),
                    Intent::Bookmark(bookmark.id, bookmark.location.clone()),
                )
            })
            .collect();
        let favorites = Group::new(
            text!("Избранное"),
            self.bookmarks.len(),
            favorites,
            vec![Row::link(
                text!("Показать всё избранное"),
                Intent::Favorites,
            )],
        );
        let recent = self.activity.recent_files(LIMIT);
        let count = recent.as_ref().map_or(0, Vec::len);
        let recent = match recent {
            None => vec![Row::note(text!("Запись активности отключена"))],
            Some(paths) => paths
                .into_iter()
                .map(|path| Row::link(leaf(&path), Intent::Recent(path)))
                .collect(),
        };
        let recent = Group::new(
            text!("Недавние файлы"),
            count,
            recent,
            vec![Row::link(text!("Лента активности"), Intent::Activity)],
        );
        let items = self.file_shelf.menu_items();
        let shelf = items
            .iter()
            .take(LIMIT)
            .map(|path| Row::link(item_title(path), Intent::ShelfItem(path.clone())))
            .collect();
        let shelf = Group::new(
            text!("Полка файлов"),
            items.len(),
            shelf,
            vec![Row::link(text!("Показать полку файлов"), Intent::Shelf)],
        );
        let (transfers, badge) = self.transfer_menu();
        Some(Model {
            groups: [favorites, recent, shelf, transfers],
            badge,
        })
    }

    fn handle_menu_intent(&mut self, intent: Intent, ctx: &egui::Context) {
        match intent {
            Intent::Hide => {
                self.menu_bar.enabled = false;
                self.menu_bar.detach();
                return;
            }
            Intent::Focus => return,
            Intent::Quit => {
                crate::macos_about::request_quit(ctx);
                return;
            }
            _ => {}
        }
        if self.keyboard_blocked(ctx)
            || self.connection.is_some()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.tab().edit_address
            || (self.flat_active()
                && matches!(
                    intent,
                    Intent::Bookmark(..) | Intent::Recent(_) | Intent::ShelfItem(_)
                ))
        {
            // An activation must never accept a dialog or discard editing state.
            self.notice = Some((
                text!("Сначала завершите действие в главном окне.").into(),
                false,
            ));
            return;
        }
        match intent {
            Intent::Favorites => {
                self.settings.pane_layout.sidebar_visible = true;
                self.menu_bar.reveal_favorites = Some(true);
            }
            Intent::Bookmark(id, path)
                if self
                    .bookmarks
                    .iter()
                    .take(LIMIT)
                    .any(|b| b.id == id && b.location == path) =>
            {
                self.action(Action::Navigate(self.active, path), ctx);
            }
            Intent::Recent(path)
                if self
                    .activity
                    .recent_files(LIMIT)
                    .is_some_and(|files| files.contains(&path)) =>
            {
                self.reveal_search_result(Location::Local(path), ctx);
            }
            Intent::ShelfItem(path)
                if self
                    .file_shelf
                    .menu_items()
                    .iter()
                    .take(LIMIT)
                    .any(|p| p == &path) =>
            {
                self.file_shelf.show_from_menu();
                self.reveal_search_result(path, ctx);
            }
            Intent::Shelf => self.file_shelf.show_from_menu(),
            Intent::Activity => self.activity.open = true,
            Intent::History => self.show_history = true,
            Intent::Transfers => {
                self.menu_bar.reveal_queue = (!self.jobs.pending.is_empty()).then_some(true);
                if !self.jobs.is_busy() {
                    self.show_history = true;
                }
            }
            _ => {
                self.notice = Some((
                    text!("Список изменился. Откройте меню заново.").into(),
                    false,
                ))
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn poll_menu_bar(&mut self, ctx: &egui::Context) {
        if !self.menu_bar.enabled || cfg!(test) {
            return;
        }
        if self.menu_bar.native.is_none() {
            self.menu_bar.native = native::Native::install();
            if self.menu_bar.native.is_none() {
                self.menu_bar.enabled = false;
                self.notice = Some((
                    text!("Не удалось добавить значок в строку меню.").into(),
                    true,
                ));
                return;
            }
        }
        if let Some(intent) = self.menu_bar.native.as_ref().and_then(native::Native::take) {
            self.handle_menu_intent(intent, ctx);
        }
        if self.menu_bar.enabled {
            let tracking = self
                .menu_bar
                .native
                .as_ref()
                .is_some_and(native::Native::tracking);
            let Some(model) = self.menu_model(tracking) else {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            };
            if let Some(native) = &mut self.menu_bar.native {
                native.update(ctx, model);
            }
        }
    }
}

#[cfg(test)]
impl PawCommander {
    pub(super) fn menu_bar_transfer_count(&mut self) -> usize {
        self.transfer_menu().1
    }
}
