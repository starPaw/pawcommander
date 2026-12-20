mod geometry;

use super::{footer::human_size, state::FolderView, tabs::Tab, Location, PawCommander};
#[cfg(test)]
use crate::test_ui::ContextExt as _;
use crate::{
    i18n::text,
    icons::{self, Icon},
    preview::{Fingerprint, Preview},
    shortcuts,
    theme::Palette,
    vfs::FileEntry,
};
use eframe::egui::{self, Key, Modifiers};

enum List {
    Pane,
    // Retry a missing cursor when the cached visible rows change, without
    // scanning a large directory on every repaint while a filter hides it.
    Hidden(std::rc::Weak<Vec<usize>>),
    Search {
        files: Vec<Location>,
        docked: bool,
    },
    #[cfg(target_os = "macos")]
    Flat,
}

pub(super) struct QuickLook {
    list: List,
    tab: u64,
    // Browsing inside the viewer must not change the listing's cursor.
    cursor: Option<Location>,
    file: Option<Location>,
    position: usize,
    initial: egui::Rect,
    inline: bool,
    inline_active: bool,
    editing: bool,
    wait_for_opening_space: bool,
    closing_key: Option<(egui::ViewportId, Key)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Previous,
    Next,
    Close,
}

impl QuickLook {
    fn viewport_id() -> egui::ViewportId {
        egui::ViewportId::from_hash_of("quick-look")
    }

    fn inline_id() -> egui::Id {
        egui::Id::unique("quick-look")
    }

    fn window_builder(&self, parent_focused: bool) -> egui::ViewportBuilder {
        // Keep this builder stable. Changing the requested position or size
        // after creation overrides the user's native drag/resize.
        egui::ViewportBuilder::default()
            .with_title(text!("Быстрый просмотр"))
            // AppKit moves an attached child to its parent's display when
            // reopening. Use a separate window and raise it only while the
            // file manager has focus, never above unrelated applications.
            .with_window_level(if parent_focused {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            })
            .with_active(false)
            .with_resizable(true)
            .with_position(self.initial.min)
            .with_inner_size(self.initial.size())
            .with_min_inner_size(geometry::MIN_SIZE.min(self.initial.size()))
    }

    fn take_keys(&mut self, ctx: &egui::Context, typing: bool, navigate: bool) -> Option<Action> {
        let mut action = None;
        let viewport = ctx.viewport_id();
        ctx.input_mut(|input| {
            if focus_lost(input) {
                if self
                    .closing_key
                    .is_some_and(|(window, _)| window == viewport)
                {
                    self.closing_key = None;
                }
                return;
            }
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed,
                    repeat,
                    ..
                } = *event
                else {
                    return true;
                };
                if !pressed {
                    if self.closing_key == Some((viewport, key)) {
                        self.closing_key = None;
                        action = Some(Action::Close);
                    }
                    return true;
                }
                if shortcuts::chord(key, modifiers).modifiers != Modifiers::NONE {
                    return true;
                }
                if typing {
                    return true;
                }
                match key {
                    Key::Space | Key::Escape => {
                        // Close on release so a held key cannot act in the main window.
                        if !repeat {
                            self.closing_key = Some((viewport, key));
                        }
                    }
                    Key::ArrowLeft if navigate => {
                        action.get_or_insert(Action::Previous);
                    }
                    Key::ArrowRight if navigate => {
                        action.get_or_insert(Action::Next);
                    }
                    _ => return true,
                }
                false
            });
        });
        action
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        preview: &mut Preview,
        page: &Page<'_>,
        enabled: bool,
    ) -> (Option<Action>, Option<egui::Rect>) {
        if self.inline {
            preview.set_quick_look_shortcuts(
                enabled && self.inline_active && !egui::Popup::is_any_open(ctx),
            );
            let window = egui::Window::new(text!("Быстрый просмотр"))
                .id(Self::inline_id())
                .default_rect(self.initial)
                .min_size(geometry::MIN_SIZE.min(ctx.content_rect().size()))
                .collapsible(false)
                .resizable(true)
                .enabled(enabled)
                .show(ctx, |ui| {
                    // Constrain the contents independently of their preferred
                    // width so even a wide table can't lock the resize handles.
                    let rect = ui.available_rect_before_wrap();
                    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    content.set_clip_rect(rect.intersect(ui.clip_rect()));
                    let action = self.show_content(&mut content, preview, page);
                    ui.advance_cursor_after_rect(rect);
                    action
                });
            return window.map_or((None, None), |window| {
                (window.inner.flatten(), Some(window.response.rect))
            });
        }

        let viewport = Self::viewport_id();
        let builder = self.window_builder(enabled && ctx.input(|i| i.focused));
        ctx.show_viewport_immediate(viewport, builder, |ui, _| {
            let child = ui.ctx().clone();
            #[cfg(target_os = "macos")]
            {
                // Immediate viewports bypass App::raw_input_hook.
                child.input_mut(|input| {
                    super::clipboard::macos_clipboard_events(&mut input.events);
                });
            }
            let focused =
                enabled && child.input(|i| i.focused) && !egui::Popup::is_any_open(&child);
            preview.set_quick_look_shortcuts(focused);
            let keys = self.take_keys(
                &child,
                !focused || preview.text_input(&child),
                !preview.seek_focused(&child),
            );
            let buttons = egui::CentralPanel::default()
                .show(ui, |ui| {
                    if !enabled {
                        ui.disable();
                    }
                    self.show_content(ui, preview, page)
                })
                .inner;
            let action = if child.input(|input| input.viewport().close_requested()) {
                Some(Action::Close)
            } else {
                keys.or(buttons)
            };
            (action, geometry::native_rect(&child))
        })
    }

    fn show_content(
        &self,
        ui: &mut egui::Ui,
        preview: &mut Preview,
        page: &Page<'_>,
    ) -> Option<Action> {
        let palette = Palette::from_ctx(ui.ctx());
        let action = egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 6))
            .fill(palette.surface)
            .corner_radius(10)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let previous = navigation_button(ui, Action::Previous, page.previous.is_some());
                    let next = navigation_button(ui, Action::Next, page.next.is_some());
                    ui.separator();
                    let Some(file) = &self.file else {
                        return ui
                            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                navigation_button(ui, Action::Close, true)
                            })
                            .inner;
                    };
                    let name = file.name();
                    let icon = icons::file_icon(&name, false);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
                    icons::paint(ui, rect, icon, icons::tint(icon, palette));
                    let close = ui
                        .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let close = navigation_button(ui, Action::Close, true);
                            if let Some(entry) = page.entry
                                && ui.available_width() > 270.0
                            {
                                ui.colored_label(palette.muted, human_size(entry.size));
                                ui.add_space(6.0);
                            }
                            let title = egui::RichText::new(name).size(16.0).strong();
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(title).truncate())
                                        .on_hover_text(file.display());
                                },
                            );
                            close
                        })
                        .inner;
                    close.or(previous).or(next)
                })
                .inner
            })
            .inner;
        if let Some(entry) = page.entry {
            preview.show_quick_look(ui, &entry.path, Fingerprint::from(entry));
        } else if let Some(file) = &self.file {
            preview.show_result(ui, file);
        } else {
            preview.clear_file(ui.ctx());
            ui.centered_and_justified(|ui| {
                ui.label(text!("Выберите файл для быстрого просмотра."))
            });
        }
        action
    }
}

fn navigation_button(ui: &mut egui::Ui, action: Action, enabled: bool) -> Option<Action> {
    let (icon, label, key) = match action {
        Action::Previous => (Icon::Back, text!("Предыдущий файл"), Key::ArrowLeft),
        Action::Next => (Icon::Forward, text!("Следующий файл"), Key::ArrowRight),
        Action::Close => (Icon::Close, text!("Закрыть"), Key::Escape),
    };
    let shortcut = ui
        .ctx()
        .format_shortcut(&egui::KeyboardShortcut::new(Modifiers::NONE, key));
    let button = ui
        .add_enabled_ui(enabled, |ui| {
            icons::compact_button(ui, icon, &format!("{label}  {shortcut}"), false)
        })
        .inner;
    if button.has_focus() {
        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                button.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
    }
    button.clicked().then_some(action)
}

fn focus_lost(input: &egui::InputState) -> bool {
    !input.focused
        || input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::WindowFocused(false)))
}

#[derive(Default)]
struct Page<'a> {
    entry: Option<&'a FileEntry>,
    previous: Option<(Location, usize)>,
    next: Option<(Location, usize)>,
}

impl QuickLook {
    fn follow(&mut self, cursor: Option<&Location>) {
        if self.cursor.as_ref() != cursor {
            self.cursor = cursor.cloned();
            self.file.clone_from(&self.cursor);
        }
    }

    fn sync_selection(&mut self, app: &PawCommander, ctx: &egui::Context) {
        let tab = app.tab();
        let clicked = tab.cursor.as_ref().is_some_and(|path| {
            ctx.input(|i| i.pointer.any_click())
                && ctx
                    .read_response(tab.entry_id(path))
                    .is_some_and(|r| r.clicked())
        });
        if let List::Search { files, docked } = &mut self.list {
            if *docked
                && app.search.panel.is_open()
                && self.tab == tab.id
                && !clicked
                && app.file_row_focus(ctx).is_none()
            {
                return;
            }
            if !*docked && app.search.visible {
                let selected = app.search.preview_cursor();
                if self.cursor.as_ref() != selected {
                    self.cursor = selected.cloned();
                    self.file.clone_from(&self.cursor);
                    if let Some(list) = app.search.selected_preview() {
                        self.position = list.position;
                        *files = list.files;
                    }
                }
                return;
            }
        }
        #[cfg(target_os = "macos")]
        if app.flat_active() {
            if !matches!(self.list, List::Flat) {
                self.list = List::Flat;
                self.cursor = None;
                self.file = None;
            }
            self.follow(app.flat_files.preview_cursor().as_ref());
            return;
        }
        if let List::Hidden(rows) = &self.list
            && self.tab == tab.id
            && self.cursor == tab.cursor
            && !clicked
            && rows.strong_count() > 0
        {
            return;
        }
        if !matches!(self.list, List::Pane) || self.tab != tab.id || clicked {
            self.tab = tab.id;
            self.list = List::Pane;
            self.cursor.clone_from(&tab.cursor);
            self.file.clone_from(&self.cursor);
        } else {
            self.follow(tab.cursor.as_ref());
        }
    }

    fn page<'a>(
        &mut self,
        tab: &'a Tab,
        view: FolderView,
        #[cfg(target_os = "macos")] flat: &super::flat_files::FlatFiles,
    ) -> Page<'a> {
        let Some(file) = self.file.as_ref() else {
            return Page::default();
        };
        match &self.list {
            List::Hidden(_) => Page::default(),
            List::Pane => {
                let visible = tab.visible(view);
                let is_current = |&index: &usize| tab.entries[index].path == *file;
                let row = if visible.get(self.position).is_some_and(is_current) {
                    Some(self.position)
                } else {
                    visible.iter().position(is_current)
                };
                let Some(row) = row else {
                    if self.file == self.cursor {
                        self.list = List::Hidden(std::rc::Rc::downgrade(&visible));
                    }
                    self.file = None;
                    return Page::default();
                };
                self.position = row;
                let current = &tab.entries[visible[row]];
                if current.is_dir {
                    self.file = None;
                    return Page::default();
                }
                let file_at = |row: usize| {
                    let entry = &tab.entries[visible[row]];
                    (!entry.is_dir).then(|| (entry.path.clone(), row))
                };
                // Only expanded folders can put directories between files.
                let start = if tab.entries.root_len() == tab.entries.len() {
                    row.saturating_sub(1)
                } else {
                    0
                };
                Page {
                    entry: Some(current),
                    previous: (start..row).rev().find_map(file_at),
                    next: (row + 1..visible.len()).find_map(file_at),
                }
            }
            List::Search { files, .. } => {
                let file_at = |row| files.get(row).cloned().map(|file| (file, row));
                Page {
                    entry: None,
                    previous: self.position.checked_sub(1).and_then(file_at),
                    next: file_at(self.position + 1),
                }
            }
            #[cfg(target_os = "macos")]
            List::Flat => {
                let Some(position) = flat.preview_position(file) else {
                    self.file = None;
                    return Page::default();
                };
                self.position = position;
                let file_at = |row| flat.preview_file(row).map(|file| (file, row));
                Page {
                    entry: None,
                    previous: position.checked_sub(1).and_then(file_at),
                    next: file_at(position + 1),
                }
            }
        }
    }
}

impl PawCommander {
    pub(super) fn quick_look_entry(&self, focused: Option<&Location>) -> Option<&FileEntry> {
        let tab = self.tab();
        let visible = tab.visible(self.folder_view(self.active));
        let entries = || visible.iter().map(|&index| &tab.entries[index]);
        if let Some(path) = focused.or(tab.cursor.as_ref()) {
            if let Some(entry) = entries().find(|entry| &entry.path == path) {
                return (!entry.is_dir).then_some(entry);
            }
            if focused.is_some() {
                return None;
            }
        }
        entries().find(|entry| !entry.is_dir && tab.selected.contains(&entry.path))
    }

    pub(super) fn open_quick_look(&mut self, ctx: &egui::Context) {
        if ctx.input(focus_lost) {
            return;
        }
        let focused = self
            .file_row_focus(ctx)
            .filter(|(pane, _)| *pane == self.active);
        let Some(entry) = self.quick_look_entry(focused.map(|(_, path)| path)) else {
            return;
        };
        let file = entry.path.clone();
        self.tab_mut().cursor = Some(file.clone());
        self.start_quick_look(file, 0, List::Pane, ctx);
    }

    pub(super) fn open_search_preview(
        &mut self,
        list: crate::search::PreviewList,
        ctx: &egui::Context,
    ) {
        let file = list.files[list.position].clone();
        self.start_quick_look(
            file,
            list.position,
            List::Search {
                files: list.files,
                docked: !self.search.visible,
            },
            ctx,
        );
    }

    #[cfg(target_os = "macos")]
    pub(super) fn open_result_preview(&mut self, file: Location, ctx: &egui::Context) {
        if let Some(position) = self.flat_files.preview_position(&file) {
            self.start_quick_look(file, position, List::Flat, ctx);
        }
    }

    fn start_quick_look(
        &mut self,
        file: Location,
        position: usize,
        list: List,
        ctx: &egui::Context,
    ) {
        let tab = self.tab().id;
        if let Some(viewer) = self.quick_look.as_mut() {
            viewer.tab = tab;
            viewer.list = list;
            viewer.cursor = Some(file.clone());
            viewer.file = Some(file);
            viewer.position = position;
            ctx.request_repaint();
            return;
        }
        let inline = ctx.embed_viewports();
        #[cfg(target_os = "macos")]
        let inline = inline || self.settings.inline_quick_look;
        self.quick_look = Some(QuickLook {
            list,
            tab,
            cursor: Some(file.clone()),
            file: Some(file),
            position,
            initial: geometry::initial(
                ctx,
                &self.settings,
                self.active,
                inline,
                self.tab().file_list_id(),
            ),
            inline,
            inline_active: false,
            editing: false,
            wait_for_opening_space: ctx.input(|input| input.key_down(Key::Space)),
            closing_key: None,
        });
        ctx.request_repaint();
    }

    pub(super) fn inline_keyboard(&self) -> bool {
        self.quick_look.as_ref().is_some_and(|q| q.inline_active)
    }

    pub(super) fn route_quick_look_focus(&mut self, ctx: &egui::Context, input: &egui::RawInput) {
        let Some(viewer) = self.quick_look.as_mut() else {
            return;
        };
        // Escape releases a text edit before the UI pass. A focused button
        // or search result, on the other hand, should allow Escape and Space.
        viewer.editing = ctx.text_edit_focused();
        if !viewer.inline {
            return;
        };
        let layer = egui::LayerId::new(egui::Order::Middle, QuickLook::inline_id());
        if let Some(pos) = input.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton {
                pos, pressed: true, ..
            } => Some(*pos),
            _ => None,
        }) {
            viewer.inline_active = ctx.layer_id_at(pos) == Some(layer);
        } else if let Some(id) = ctx.memory(|m| m.focused())
            && let Some(response) = ctx.read_response(id)
        {
            viewer.inline_active = response.layer_id == layer;
        }
    }

    // Consume viewer keys before pane shortcuts, including the Escape that
    // would otherwise clear selection or dismiss the flat list.
    pub(super) fn quick_look_keys(&mut self, ctx: &egui::Context) -> Option<Action> {
        let viewer = self.quick_look.as_ref()?;
        if viewer.wait_for_opening_space
            || self.viewer_blocked(ctx)
            || egui::Popup::is_any_open(ctx)
        {
            return None;
        }
        let preview = self.quick_look_preview.as_ref();
        let navigate = viewer.inline_active && !preview.is_some_and(|p| p.seek_focused(ctx));
        let typing =
            viewer.editing || (viewer.inline_active && preview.is_some_and(|p| p.text_input(ctx)));
        self.quick_look.as_mut()?.take_keys(ctx, typing, navigate)
    }

    fn viewer_blocked(&self, ctx: &egui::Context) -> bool {
        self.dialog_blocks_keyboard(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || (self.search.visible && !self.search_preview_open())
    }

    pub(super) fn search_preview_open(&self) -> bool {
        self.quick_look
            .as_ref()
            .is_some_and(|q| matches!(q.list, List::Search { docked: false, .. }))
    }

    pub(super) fn show_quick_look(&mut self, ctx: &egui::Context, keys: Option<Action>) {
        if self.quick_look.is_none() {
            return;
        }
        let enabled = !self.viewer_blocked(ctx);
        let mut viewer = self.quick_look.take().unwrap();
        if viewer.wait_for_opening_space {
            if ctx.input(focus_lost) {
                return;
            }
            // Create the window after key-up so an opening hold cannot reach it as a close.
            if ctx.input(|input| input.key_down(Key::Space)) {
                self.quick_look = Some(viewer);
                return;
            }
            viewer.wait_for_opening_space = false;
        }
        viewer.sync_selection(self, ctx);
        let page = viewer.page(
            self.panes[self.active].tab(),
            self.folder_view(self.active),
            #[cfg(target_os = "macos")]
            &self.flat_files,
        );
        let preview = self
            .quick_look_preview
            .get_or_insert_with(Preview::new_quick_look);
        let (buttons, rect) = viewer.show(ctx, preview, &page, enabled);
        if let Some(rect) = rect {
            geometry::remember(&mut self.settings, viewer.inline, rect);
        }
        if keys == Some(Action::Close) || buttons == Some(Action::Close) {
            preview.clear(ctx);
            if !viewer.inline {
                ctx.send_viewport_cmd_to(QuickLook::viewport_id(), egui::ViewportCommand::Close);
            }
            if matches!(viewer.list, List::Search { .. }) {
                self.search.resume_after_preview();
            } else if viewer.inline_active {
                // No cursor or scroll writes on close. A scrolled-away row
                // stays offscreen until the user actually navigates again.
                let id = self
                    .tab()
                    .cursor
                    .as_ref()
                    .map(|path| self.tab().entry_id(path))
                    .filter(|id| self.tab().rendered_rows.contains_key(id));
                Self::restore_focus(ctx, id);
            }
            ctx.request_repaint();
            return;
        }
        let target = match keys.or(buttons) {
            Some(Action::Previous) => page.previous,
            Some(Action::Next) => page.next,
            _ => None,
        };
        if let Some((file, row)) = target {
            viewer.file = Some(file);
            viewer.position = row;
            ctx.request_repaint();
        }
        self.quick_look = Some(viewer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{expand_inline, wait_for_directory};
    use eframe::App;
    use egui::Event;

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    fn tap(key_code: Key) -> Vec<Event> {
        vec![
            key(key_code, true, Modifiers::NONE),
            key(key_code, false, Modifiers::NONE),
        ]
    }

    fn render(
        app: &mut PawCommander,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        events: Vec<Event>,
    ) {
        let mut input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 860.0),
            )),
            ..Default::default()
        };
        app.raw_input_hook(ctx, &mut input);
        let _ = ctx.run_test_ui(input, |ui| {
            app.logic(ui.ctx(), frame);
            app.ui(ui, frame);
        });
    }

    fn click(pos: egui::Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    fn focus_viewer(app: &mut PawCommander, ctx: &egui::Context, frame: &mut eframe::Frame) {
        render(app, ctx, frame, vec![]);
        let rect = app.settings.inline_quick_look_rect.unwrap();
        render(
            app,
            ctx,
            frame,
            click(rect.center_top() + egui::vec2(0., 12.)),
        );
        assert!(app.inline_keyboard());
    }

    #[test]
    fn quick_look_follows_clicks_keys_and_panes_without_moving_or_restoring_old_selection() {
        for grid in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let location = Location::from(root.path().to_path_buf());
            let [a, b, c] = ["a.txt", "b.pdf", "c.png"].map(|name| location.join(name));
            for file in [&a, &b, &c] {
                std::fs::write(file.path(), b"fixture").unwrap();
            }
            let folder = location.join("folder");
            std::fs::create_dir(folder.path()).unwrap();
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let mut frame = eframe::Frame::_new_kittest();
            let mut app = PawCommander::new(&cc, Some(root.path().into()));
            app.settings.grid = grid;
            app.settings.split = true;
            app.settings.preview = false;
            app.panes[1].tab_mut().navigate(location, &ctx);
            wait_for_directory(app.panes[1].tab_mut());
            app.panes[1].tab_mut().select_revealed(a.clone());
            wait_for_directory(app.tab_mut());
            app.tab_mut().select_revealed(a.clone());
            let current = |app: &PawCommander| app.quick_look.as_ref().unwrap().file.clone();
            let draw = |app: &mut PawCommander, frame: &mut eframe::Frame, events| {
                render(app, &ctx, frame, events)
            };
            draw(&mut app, &mut frame, vec![]);
            app.tab().focus_cursor(&ctx);
            draw(&mut app, &mut frame, tap(Key::Space));
            draw(&mut app, &mut frame, vec![]);
            assert_eq!(current(&app), Some(a.clone()));
            assert!(app.tab().focused_cursor(&ctx).is_some());
            let original = app.settings.inline_quick_look_rect;
            let row = |app: &PawCommander, path| {
                ctx.read_response(app.tab().entry_id(path)).unwrap().rect
            };
            let pos = row(&app, &b).center();
            assert!(!original.unwrap().contains(pos));
            draw(&mut app, &mut frame, click(pos));
            assert_eq!(current(&app), Some(b.clone()));
            assert_eq!(app.selected(), std::slice::from_ref(&b));
            draw(
                &mut app,
                &mut frame,
                vec![
                    key(Key::ArrowDown, true, Modifiers::SHIFT),
                    key(Key::ArrowDown, false, Modifiers::SHIFT),
                ],
            );
            assert_eq!(current(&app), Some(c.clone()));
            assert_eq!(app.selected(), [b.clone(), c.clone()]);
            draw(&mut app, &mut frame, tap(Key::Space));
            assert!(app.quick_look.is_none());
            assert_eq!(app.tab().cursor.as_ref(), Some(&c));
            assert_eq!(app.selected(), [b.clone(), c.clone()]);
            draw(&mut app, &mut frame, tap(Key::Space));
            let folder_pos = row(&app, &folder).center();
            draw(&mut app, &mut frame, click(folder_pos));
            assert_eq!(current(&app), None);
            draw(&mut app, &mut frame, tap(Key::ArrowDown));
            assert_eq!(current(&app), Some(a.clone()));
            draw(&mut app, &mut frame, tap(Key::ArrowDown));
            assert_eq!(current(&app), Some(b.clone()));
            draw(&mut app, &mut frame, tap(Key::Tab));
            assert_eq!(app.active, 1);
            assert_eq!(current(&app), Some(a.clone()));
            assert_eq!(app.settings.inline_quick_look_rect, original);
            draw(&mut app, &mut frame, tap(Key::Escape));
            assert!(app.quick_look.is_none());
            assert_eq!(app.active, 1);
            assert_eq!(app.selected(), [a]);
        }
    }

    #[test]
    fn quick_look_yields_to_fields_and_modal_dialogs_and_closes_once_on_key_up() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("test note.txt");
        std::fs::write(&file, "fixture").unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        wait_for_directory(app.tab_mut());
        app.tab_mut().select_revealed(file.clone().into());
        let mut draw = |app: &mut PawCommander, events| render(app, &ctx, &mut frame, events);
        draw(&mut app, vec![]);
        draw(&mut app, tap(Key::Space));
        app.tab_mut().focus_filter = true;
        draw(&mut app, vec![]);
        let mut events = tap(Key::Space);
        events.insert(1, Event::Text(" ".into()));
        draw(&mut app, events);
        assert_eq!(app.tab().filter, " ");
        draw(&mut app, tap(Key::Escape));
        assert!(app.quick_look.is_some());
        app.open_settings(&ctx, None);
        draw(&mut app, vec![]);
        draw(&mut app, tap(Key::Escape));
        assert!(!app.settings_window.open);
        assert!(app.quick_look.is_some());
        draw(&mut app, vec![]);
        app.tab().focus_cursor(&ctx);
        assert!(app.file_row_focus(&ctx).is_some());
        assert!(!app.viewer_blocked(&ctx));
        for _ in 0..3 {
            draw(&mut app, vec![key(Key::Space, true, Modifiers::NONE)]);
            assert_eq!(
                app.quick_look.as_ref().unwrap().closing_key,
                Some((egui::ViewportId::ROOT, Key::Space))
            );
        }
        draw(&mut app, vec![key(Key::Space, false, Modifiers::NONE)]);
        assert!(app.quick_look.is_none());
        assert_eq!(app.selected(), [Location::Local(file)]);
    }

    #[test]
    fn quick_look_preserves_preview_text_field_keys() {
        let directory = tempfile::tempdir().unwrap();
        let location = Location::from(directory.path().to_path_buf());
        let mut quick_look = QuickLook {
            list: List::Pane,
            tab: 0,
            cursor: Some(location.clone()),
            file: Some(location),
            position: 0,
            initial: egui::Rect::ZERO,
            inline: false,
            inline_active: false,
            editing: false,
            wait_for_opening_space: false,
            closing_key: None,
        };
        let ctx = egui::Context::default();
        let mut query = String::from("a");
        let id = egui::Id::unique("preview-search-test");
        let _ = ctx.run_test_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut query).id(id))
                    .request_focus();
            });
        });
        for key_code in [Key::Space, Key::ArrowLeft, Key::ArrowRight, Key::Escape] {
            let events = tap(key_code);
            let _ = ctx.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    assert_eq!(quick_look.take_keys(ctx, true, false), None);
                    assert_eq!(ctx.input(|i| i.events.len()), 2);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut query).id(id))
                            .request_focus();
                    });
                },
            );
            assert!(quick_look.closing_key.is_none());
        }
    }

    #[test]
    fn quick_look_skips_between_same_named_files_in_inline_folders() {
        let root = tempfile::tempdir().unwrap();
        let location = Location::from(root.path().to_path_buf());
        let folders = [location.join("boards"), location.join("source")];
        for folder in &folders {
            std::fs::create_dir(folder.path()).unwrap();
            std::fs::write(folder.join("same.txt").path(), folder.name()).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        wait_for_directory(app.tab_mut());
        let view = app.folder_view(app.active);
        expand_inline(app.tab_mut(), &[&folders[0], &folders[1]], 4, view, &ctx);
        let first = folders[0].join("same.txt");
        let second = folders[1].join("same.txt");
        app.tab_mut().select_revealed(first.clone());
        render(&mut app, &ctx, &mut frame, vec![]);
        render(&mut app, &ctx, &mut frame, tap(Key::Space));
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&first));
        focus_viewer(&mut app, &ctx, &mut frame);
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowRight));
        assert_eq!(
            app.quick_look.as_ref().unwrap().file.as_ref(),
            Some(&second)
        );
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowLeft));
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&first));
        render(&mut app, &ctx, &mut frame, tap(Key::Escape));
        assert_eq!(app.selected(), [first]);
    }

    #[test]
    fn quick_look_browses_visible_files_and_restores_the_originating_pane_focus() {
        let root = tempfile::tempdir().unwrap();
        let location = Location::from(root.path().to_path_buf());
        let a = location.join("a.txt");
        let b = location.join("b.txt");
        let hidden = location.join("c.csv");
        for file in [&a, &b, &hidden] {
            std::fs::write(file.path(), b"fixture").unwrap();
        }
        std::fs::create_dir(location.join("folder.txt").path()).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        app.active = 1;
        app.panes[1].tab_mut().navigate(location, &ctx);
        wait_for_directory(app.tab_mut());
        app.tab_mut().filter = ".txt".into();
        app.tab_mut().cursor = Some(b.clone());
        app.tab_mut().selected.insert(a.clone());
        app.tab_mut().anchor = Some(a.clone());
        render(&mut app, &ctx, &mut frame, vec![]);
        let origin_id = app.tab().entry_id(&b);
        ctx.memory_mut(|memory| memory.request_focus(origin_id));
        render(
            &mut app,
            &ctx,
            &mut frame,
            vec![key(Key::Space, true, Modifiers::NONE)],
        );
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&b));
        assert!(app.quick_look_preview.is_none());
        render(
            &mut app,
            &ctx,
            &mut frame,
            vec![key(Key::Space, false, Modifiers::NONE)],
        );
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&b));
        assert!(app.quick_look_preview.is_some());
        focus_viewer(&mut app, &ctx, &mut frame);
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowRight));
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&b));
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowLeft));
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&a));
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowRight));
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&b));
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowLeft));
        render(&mut app, &ctx, &mut frame, tap(Key::Escape));
        assert!(app.quick_look.is_none());
        assert_eq!(app.active, 1);
        assert!(ctx.memory(|memory| memory.has_focus(origin_id)));
        assert_eq!(app.tab().cursor.as_ref(), Some(&b));
        assert_eq!(app.tab().anchor.as_ref(), Some(&a));
        assert_eq!(app.selected(), vec![a.clone()]);

        render(&mut app, &ctx, &mut frame, tap(Key::Space));
        assert!(app.quick_look.is_some());
        render(&mut app, &ctx, &mut frame, tap(Key::Space));
        assert!(app.quick_look.is_none());
        render(
            &mut app,
            &ctx,
            &mut frame,
            vec![key(Key::Space, true, Modifiers::SHIFT)],
        );
        assert!(app.quick_look.is_none());
        assert_eq!(app.selected(), vec![a, b]);
    }

    #[test]
    fn quick_look_keeps_text_input_and_never_switches_to_an_unrelated_listing() {
        let root = tempfile::tempdir().unwrap();
        let location = Location::from(root.path().to_path_buf());
        let file = location.join("file.txt");
        let folder = location.join("folder");
        std::fs::write(file.path(), b"fixture").unwrap();
        std::fs::create_dir(folder.path()).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        wait_for_directory(app.tab_mut());
        app.tab_mut().cursor = Some(file.clone());
        app.tab_mut().focus_filter = true;
        render(&mut app, &ctx, &mut frame, vec![]);
        let focus = ctx.memory(|memory| memory.focused()).unwrap();
        let mut events = tap(Key::Space);
        events.insert(1, Event::Text(" ".into()));
        render(&mut app, &ctx, &mut frame, events);
        assert_eq!(app.tab().filter, " ");
        assert!(app.quick_look.is_none());
        ctx.memory_mut(|memory| memory.surrender_focus(focus));
        app.tab_mut().filter.clear();
        app.tab_mut().cursor = Some(folder.clone());
        app.tab_mut().focus_cursor(&ctx);
        render(&mut app, &ctx, &mut frame, tap(Key::Space));
        assert!(app.quick_look.is_none());

        let missing = location.join("missing.txt");
        app.tab_mut().selected.insert(file.clone());
        app.tab_mut().cursor = Some(missing.clone());
        assert!(app.quick_look_entry(Some(&missing)).is_none());
        assert_eq!(
            app.quick_look_entry(None).map(|entry| &entry.path),
            Some(&file)
        );

        app.tab_mut().cursor = Some(file.clone());
        app.tab_mut().focus_cursor(&ctx);
        render(
            &mut app,
            &ctx,
            &mut frame,
            vec![key(Key::Space, true, Modifiers::NONE)],
        );
        assert!(app.quick_look.is_some());
        render(
            &mut app,
            &ctx,
            &mut frame,
            vec![
                key(Key::Space, false, Modifiers::NONE),
                Event::WindowFocused(false),
            ],
        );
        assert!(app.quick_look.is_none());
        assert!(app.quick_look_preview.is_none());

        app.tab_mut().cursor = Some(file.clone());
        app.tab_mut().focus_cursor(&ctx);
        render(&mut app, &ctx, &mut frame, tap(Key::Space));
        assert!(app.quick_look.is_some());
        app.tab_mut().filter = "folder".into();
        render(&mut app, &ctx, &mut frame, vec![]);
        assert!(app.quick_look.as_ref().unwrap().file.is_none());
        app.tab_mut().filter.clear();
        render(&mut app, &ctx, &mut frame, vec![]);
        assert_eq!(app.quick_look.as_ref().unwrap().file.as_ref(), Some(&file));
        app.tab_mut().navigate(folder, &ctx);
        wait_for_directory(app.tab_mut());
        render(&mut app, &ctx, &mut frame, tap(Key::ArrowRight));
        assert!(app.quick_look.as_ref().unwrap().file.is_none());
        assert!(app.tab().cursor.is_none());
    }
}
