//! Application state and frame lifecycle. Feature handlers and widgets live in submodules.

mod actions;
#[cfg(target_os = "macos")]
pub(crate) mod activity;
mod address_bar;
#[cfg(target_os = "macos")]
mod archive_search;
mod batch_rename;
mod bookmarks;
#[cfg(target_os = "macos")]
mod card_import;
mod clipboard;
#[cfg(target_os = "macos")]
mod collections;
mod column_view;
mod comparison;
#[cfg(target_os = "macos")]
mod compatible_names;
#[cfg(target_os = "macos")]
mod custom_actions;
#[cfg(target_os = "macos")]
mod diagnostics;
mod dialogs;
mod directory;
mod directory_compare;
#[cfg(target_os = "macos")]
mod disk_usage;
#[cfg(target_os = "macos")]
mod document_check;
#[cfg(any(target_os = "windows", test))]
mod drives;
#[cfg(target_os = "macos")]
mod duplicates;
mod entry_widget;
#[cfg(target_os = "macos")]
mod export_file;
#[cfg(target_os = "macos")]
mod extensions;
#[cfg(target_os = "macos")]
mod external_editors;
mod file_compare;
#[cfg(target_os = "macos")]
mod file_dialog;
#[cfg(target_os = "macos")]
mod file_macros;
mod file_result;
#[cfg(target_os = "macos")]
mod file_shelf;
#[cfg(target_os = "macos")]
mod file_templates;
#[cfg(target_os = "macos")]
mod flat_files;
#[cfg(target_os = "macos")]
mod folder_merge;
#[cfg(target_os = "macos")]
mod folder_rules;
#[cfg(target_os = "macos")]
mod folder_sync;
mod footer;
#[cfg(target_os = "macos")]
mod git_compare;
#[cfg(target_os = "macos")]
mod git_history;
#[cfg(target_os = "macos")]
mod git_status;
#[cfg(target_os = "macos")]
mod help;
#[cfg(target_os = "macos")]
mod image_compare;
#[cfg(target_os = "macos")]
mod image_exports;
mod inline_folders;
mod jobs;
mod keyboard;
#[cfg(target_os = "macos")]
mod link_dialog;
#[cfg(target_os = "macos")]
mod linked_navigation;
#[cfg(target_os = "macos")]
mod live_log;
#[cfg(target_os = "macos")]
mod menu_bar;
#[cfg(target_os = "macos")]
mod monitor;
#[cfg(target_os = "macos")]
mod multi_copy;
#[cfg(target_os = "macos")]
mod offline_sftp;
#[cfg(target_os = "macos")]
mod pdf_builder;
#[cfg(target_os = "macos")]
mod photo_sets;
#[cfg(target_os = "macos")]
mod project_templates;
#[cfg(target_os = "macos")]
mod protection;
#[cfg(target_os = "macos")]
mod rename_table;
#[cfg(target_os = "macos")]
mod server_compare;
#[cfg(target_os = "macos")]
mod sharing;
#[cfg(target_os = "macos")]
mod similar_images;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use linked_navigation::tests::exercise_navigation;
mod pane_view;
#[cfg(target_os = "macos")]
mod paste_file;
mod permissions;
mod persistence;
mod pickers;
#[cfg(target_os = "macos")]
mod project_cleanup;
mod quick_look;
mod search;
mod selection;
#[cfg(target_os = "macos")]
mod settings_transfer;
mod settings_window;
#[cfg(target_os = "macos")]
mod sftp_access;
#[cfg(target_os = "macos")]
mod sftp_environments;
mod sidebar;
#[cfg(target_os = "macos")]
mod smb_connections;
mod state;
#[cfg(target_os = "macos")]
mod sync_events;
#[cfg(target_os = "macos")]
mod sync_profiles;
#[cfg(target_os = "macos")]
mod tab_groups;
mod tab_strip;
mod tabs;
#[cfg(target_os = "macos")]
mod time_machine;
mod toolbar;
mod transfer_limits;
#[cfg(target_os = "macos")]
mod versions;
#[cfg(target_os = "macos")]
mod volumes;
#[cfg(target_os = "macos")]
mod webdav_browser;
#[cfg(target_os = "macos")]
mod workspace_layout;

use crate::command_palette::CommandPalette;
use crate::directory_tree::DirectoryTree;
use crate::drag_drop::DropTargets;
use crate::file_clipboard::SystemClipboard;
use crate::folder_jump::FolderJump;
use crate::preview::Preview;
use crate::result_history::History;
use crate::search::panel::TabTarget;
use crate::shortcuts::{Command, ShortcutEditor};
use crate::tab_drag::TabDropTargets;
use crate::theme::Palette;
use crate::thumbnails::Thumbnails;
use crate::vfs::{FileEntry, Location};
use crate::{shortcuts, vfs as fs_ops};
use actions::{Action, ColumnNavigation};
use bookmarks::{validate_bookmark_shortcuts, Bookmark, BookmarkEditor, SavedBookmark};
use clipboard::Clipboard;
use comparison::ComparisonDialog;
use dialogs::{ConnectionJob, Dialog, SftpForm};
use directory::DirectoryEntries;
use eframe::egui;
use entry_widget::{entry_widget, EntryOptions, COMPACT_FILE_ROW_HEIGHT};
use jobs::JobQueue;
use pane_view::{list_notice, render_pane, workspace_card, PaneOptions};
pub(crate) use persistence::Startup;
#[cfg(target_os = "macos")]
pub(crate) use persistence::{find_saved_workspace, WorkspaceError};
use quick_look::QuickLook;
use state::{
    FolderMode, FolderView, FolderViewChange, FolderViews, NamedWorkspace, SavedFolderView,
    Settings, WorkspaceSession,
};
pub(crate) use state::{SavedLocation, SavedPath};
use std::time::Duration;
use tabs::{move_tab, Pane, Tab};

pub struct PawCommander {
    panes: Vec<Pane>,
    #[cfg(target_os = "macos")]
    linked_navigation: Option<linked_navigation::LinkedNavigation>,
    active: usize,
    settings: Settings,
    folder_views: FolderViews,
    directory_tree: DirectoryTree,
    #[cfg(any(target_os = "windows", test))]
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    windows_drives: drives::WindowsDrives,
    bookmarks: Vec<Bookmark>,
    bookmark_menu_open: Option<u64>,
    bookmark_editor: Option<BookmarkEditor>,
    workspaces: Vec<NamedWorkspace>,
    #[cfg(target_os = "macos")]
    sync_profiles: Vec<sync_profiles::SyncProfile>,
    #[cfg(target_os = "macos")]
    collections: crate::vfs::collections::Catalog,
    #[cfg(target_os = "macos")]
    file_templates: crate::vfs::file_templates::Library,
    #[cfg(target_os = "macos")]
    document_templates: crate::vfs::document_check::Library,
    #[cfg(target_os = "macos")]
    project_templates: crate::vfs::project_templates::Library,
    #[cfg(target_os = "macos")]
    extensions: extensions::Extensions,
    preview: Preview,
    thumbnails: Thumbnails,
    quick_look: Option<QuickLook>,
    quick_look_preview: Option<Preview>,
    properties: Option<crate::properties::Properties>,
    comparison: Option<ComparisonDialog>,
    #[cfg(target_os = "macos")]
    file_shelf: file_shelf::FileShelf,
    #[cfg(target_os = "macos")]
    folder_rules: folder_rules::FolderRules,
    #[cfg(target_os = "macos")]
    file_macros: file_macros::Library,
    #[cfg(target_os = "macos")]
    sync_events: sync_events::Events,
    #[cfg(target_os = "macos")]
    activity: activity::Feed,
    #[cfg(target_os = "macos")]
    menu_bar: menu_bar::MenuBar,
    clipboard: Option<Clipboard>,
    system_clipboard: SystemClipboard,
    dialog: Option<Dialog>,
    dialog_focus: bool,
    dialog_file_focus: Option<(u64, Location)>,
    jobs: JobQueue,
    #[cfg(target_os = "macos")]
    protection: protection::Protection,
    #[cfg(target_os = "macos")]
    versions: versions::Versions,
    notice: Option<(String, bool)>,
    history: History,
    recovery: crate::recovery::Recovery,
    show_history: bool,
    show_help: bool,
    shortcut_editor: Option<ShortcutEditor>,
    command_palette: Option<CommandPalette>,
    folder_jump: Option<FolderJump>,
    palette_release_key: Option<egui::Key>,
    palette_focus_to_restore: Option<egui::Id>,
    keyboard_had_focus: bool,
    tab_held: bool,
    pane_key_presses: Vec<(usize, egui::Event)>,
    focus_toolbar: bool,
    settings_window: settings_window::SettingsWindow,
    show_list_columns: bool,
    list_columns_focus: bool,
    sftp_form: Option<SftpForm>,
    #[cfg(target_os = "macos")]
    webdav: Option<webdav_browser::Browser>,
    connection: Option<ConnectionJob>,
    native_drag: crate::native_drag::NativeDrag,
    #[cfg(target_os = "macos")]
    sharing: Option<sharing::Sharing>,
    application_job: Option<actions::ApplicationJob>,
    #[cfg(target_os = "macos")]
    system_open_jobs: Vec<actions::SystemOpenJob>,
    #[cfg(target_os = "macos")]
    system_open_error: Option<String>,
    #[cfg(target_os = "macos")]
    smb: smb_connections::Connections,
    #[cfg(target_os = "macos")]
    volumes: volumes::VolumeBrowser,
    #[cfg(target_os = "macos")]
    embedded_terminal: Option<crate::terminal::embedded::Panel>,
    #[cfg(target_os = "macos")]
    last_linked_folder: Option<std::path::PathBuf>,
    #[cfg(target_os = "macos")]
    remote_editor: external_editors::Session,
    #[cfg(target_os = "macos")]
    offline_sftp: offline_sftp::Library,
    tools: crate::tools::Tools,
    #[cfg(target_os = "macos")]
    flat_files: flat_files::FlatFiles,
    search: crate::search::Search,
}

impl PawCommander {
    fn activity_open(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.activity.open
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn webdav_open(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.webdav.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn tab(&self) -> &Tab {
        self.panes[self.active].tab()
    }

    fn tab_mut(&mut self) -> &mut Tab {
        self.panes[self.active].tab_mut()
    }

    fn folder_view(&self, index: usize) -> FolderView {
        self.panes[index]
            .tab()
            .folder_view(&self.settings, index, &self.folder_views)
    }

    fn folder_view_action(&self, index: usize, change: FolderViewChange) -> Action {
        self.panes[index].tab().folder_view_action(index, change)
    }

    fn selected(&self) -> Vec<Location> {
        #[cfg(target_os = "macos")]
        if self.flat_active() {
            return Vec::new();
        }
        self.tab().selected_visible(self.folder_view(self.active))
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.preview.refresh();
        self.directory_tree.refresh();
        for pane in &mut self.panes {
            pane.columns.refresh();
            #[cfg(target_os = "macos")]
            pane.git_status.refresh();
            for tab in &mut pane.tabs {
                #[cfg(target_os = "macos")]
                if tab.workspace_pending {
                    continue;
                }
                tab.reload(ctx);
            }
        }
    }
}

#[cfg(target_os = "macos")]
impl PawCommander {
    fn poll_app_update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        use crate::macos_application::updates;

        if !updates::available() {
            return;
        }
        updates::poll_again(ctx);
        if !updates::pending() || self.update_waiting_for_work() {
            return;
        }
        if let Some(storage) = frame.storage_mut() {
            eframe::App::save(self, storage);
            storage.flush();
        }
        updates::install();
    }

    fn update_waiting_for_work(&mut self) -> bool {
        self.jobs.is_busy()
            || self.volumes.working()
            || self
                .webdav
                .as_mut()
                .is_some_and(webdav_browser::Browser::poll_download)
            || self.folder_rules.working()
            || self.native_drag.active()
            || self
                .comparison
                .as_ref()
                .is_some_and(ComparisonDialog::working)
    }
}

impl eframe::App for PawCommander {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
        #[cfg(target_os = "macos")]
        if crate::macos_application::updates::installing() {
            crate::macos_application::updates::poll_again(ctx);
            return;
        }
        // eframe also runs logic while hidden. Drain workers and advance the
        // queue without requiring a visible frame or painting any widgets.
        self.poll_tool_check();
        self.history.poll();
        self.recovery.poll(ctx);
        if let Some(comparison) = &mut self.comparison {
            comparison.poll();
        }
        #[cfg(target_os = "windows")]
        self.windows_drives.poll(ctx);
        self.poll(ctx);
        #[cfg(target_os = "macos")]
        self.accept_file_promises(ctx);
        #[cfg(target_os = "macos")]
        self.poll_smb(ctx);
        #[cfg(target_os = "macos")]
        self.poll_volumes(ctx);
        #[cfg(target_os = "macos")]
        self.poll_folder_rules(ctx);
        #[cfg(target_os = "macos")]
        self.poll_file_macros();
        #[cfg(target_os = "macos")]
        self.poll_sync_events(ctx);
        #[cfg(target_os = "macos")]
        self.poll_external_editors(ctx);
        #[cfg(target_os = "macos")]
        self.poll_menu_bar(ctx);
        #[cfg(target_os = "macos")]
        self.offline_sftp.poll();
        #[cfg(target_os = "macos")]
        if self
            .embedded_terminal
            .as_mut()
            .is_some_and(crate::terminal::embedded::Panel::poll)
        {
            self.embedded_terminal = None;
            ctx.request_repaint();
        }
        #[cfg(target_os = "macos")]
        self.poll_app_update(ctx, frame);
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        #[cfg(target_os = "macos")]
        let explicit_quit = close_requested
            && ctx
                .data_mut(|data| data.remove_temp::<bool>(egui::Id::unique("paw.explicit_quit")))
                .unwrap_or(false);
        #[cfg(target_os = "macos")]
        if close_requested && !explicit_quit && self.menu_bar.keeps_window_alive() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            return;
        }
        #[cfg(target_os = "macos")]
        if self
            .comparison
            .as_ref()
            .is_some_and(ComparisonDialog::changing_branches)
            && close_requested
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return;
        }
        // Hidden windows receive close requests through logic-only ticks too.
        if close_requested {
            #[cfg(target_os = "macos")]
            if self.volumes.ejecting()
                || self.volumes.stop_catalog()
                || self
                    .comparison
                    .as_ref()
                    .is_some_and(ComparisonDialog::stop_time_machine)
                || self
                    .comparison
                    .as_ref()
                    .is_some_and(ComparisonDialog::stop_pdf_builder)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }
            if self.jobs.is_busy() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.notice = Some((
                    crate::i18n::text!(
                        "Дождитесь завершения файловой операции, затем закройте окно."
                    )
                    .into(),
                    false,
                ));
            }
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        #[cfg(target_os = "macos")]
        self.native_drag.prepare_input(ctx, input);
        if let Some(accepted) = self.native_drag.finish_input(input)
            && accepted
        {
            self.notice = Some((
                crate::i18n::text!("Файлы переданы принимающему приложению").into(),
                false,
            ));
        }

        self.pane_key_presses.clear();
        if !input.focused {
            self.tab_held = false;
            self.palette_release_key = None;
            return;
        }
        #[cfg(target_os = "macos")]
        clipboard::macos_clipboard_events(&mut input.events);
        // A held key that closed the palette must not activate a control behind it.
        input.events.retain(|event| match *event {
            egui::Event::Key { key, pressed, .. } if self.palette_release_key == Some(key) => {
                if !pressed {
                    self.palette_release_key = None;
                }
                !pressed
            }
            _ => true,
        });
        #[cfg(target_os = "macos")]
        if input.viewport_id == egui::ViewportId::ROOT
            && !self.keyboard_blocked(ctx)
            && self.embedded_terminal.as_mut().is_some_and(|terminal| {
                terminal.capture(ctx, &mut input.events, |key, modifiers| {
                    let chord = shortcuts::chord(key, modifiers);
                    modifiers.mac_cmd
                        && matches!(self.settings.shortcuts.command(chord), Some(command @ (Command::Palette | Command::Settings)) if command.works_in_text_field(chord))
                })
            })
        {
            self.tab_held = false;
            return;
        }
        #[cfg(target_os = "macos")]
        if self.flat_active() {
            return;
        }
        let pane_keys = (!ctx.egui_wants_keyboard_input() || self.file_row_focus(ctx).is_some())
            && !self.keyboard_blocked(ctx);
        let mut pane = self
            .file_row_focus(ctx)
            .map_or(self.active, |(pane, _)| pane);
        let mut index = 0;
        input.events.retain_mut(|event| {
            let event_index = index;
            index += 1;
            match event {
                egui::Event::Key {
                    key: egui::Key::Tab,
                    modifiers,
                    pressed,
                    repeat,
                    ..
                } => {
                    let was_held = self.tab_held;
                    self.tab_held = *pressed;
                    if *pressed
                        && pane_keys
                        && self
                            .bound_pane_command(shortcuts::chord(egui::Key::Tab, *modifiers))
                            .is_some()
                    {
                        // egui uses raw Tab presses for focus traversal before update.
                        // Dispatch this press in order without letting it move widget focus.
                        *repeat |= was_held;
                        if !*repeat
                            && self.settings.split
                            && self.bound_pane_command(shortcuts::chord(egui::Key::Tab, *modifiers))
                                == Some(Command::OtherPane)
                        {
                            pane = 1 - pane;
                        }
                        self.pane_key_presses.push((event_index, event.clone()));
                        return false;
                    }
                }
                egui::Event::Key {
                    key:
                        key @ (egui::Key::ArrowUp
                        | egui::Key::ArrowDown
                        | egui::Key::ArrowLeft
                        | egui::Key::ArrowRight),
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } if pane_keys => {
                    let chord = shortcuts::chord(*key, *modifiers);
                    let file_navigation = match key {
                        egui::Key::ArrowUp | egui::Key::ArrowDown => matches!(
                            chord.modifiers,
                            egui::Modifiers::NONE | egui::Modifiers::SHIFT
                        ),
                        _ => {
                            matches!(
                                self.folder_view(pane).mode,
                                FolderMode::Columns | FolderMode::List
                            ) && chord.modifiers == egui::Modifiers::NONE
                        }
                    };
                    let command = self.bound_pane_command(chord);
                    if file_navigation || command.is_some() {
                        let vertical_navigation = file_navigation
                            && matches!(key, egui::Key::ArrowUp | egui::Key::ArrowDown);
                        if !vertical_navigation
                            && !*repeat
                            && self.settings.split
                            && command == Some(Command::OtherPane)
                        {
                            pane = 1 - pane;
                        }
                        // Arrow navigation moves file selection rather than geometric widget focus.
                        self.pane_key_presses.push((event_index, event.clone()));
                        return false;
                    }
                }
                egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } if pane_keys
                    && self.settings.split
                    && self.bound_pane_command(shortcuts::chord(*key, *modifiers))
                        == Some(Command::OtherPane) =>
                {
                    pane = 1 - pane;
                }
                egui::Event::WindowFocused(false) => self.tab_held = false,
                _ => {}
            }
            true
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        #[cfg(target_os = "macos")]
        if crate::macos_application::updates::installing() {
            return;
        }
        #[cfg(target_os = "macos")]
        if ctx.input(|input| input.focused) {
            crate::macos_application::metrics::record_use();
        }
        let colors = Palette::from_ctx(ctx);
        #[cfg(target_os = "macos")]
        self.follow_navigation(ctx, None);
        #[cfg(target_os = "macos")]
        self.poll_share(ctx, frame);
        self.transfer_stop_shortcut(ctx);
        // Startup findings may arrive while another dialog or picker is open.
        // Suspend those handlers so Enter cannot submit an unrelated operation.
        if self.recovery.is_open() && !self.conflict_open() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(crate::tr_format!("Close the recovery report to continue."));
            });
            self.recovery.show(ctx);
            #[cfg(target_os = "macos")]
            if let Some(action) = self.recovery.queue.request.take() {
                self.saved_queue_action(ctx, action);
            }
            #[cfg(target_os = "macos")]
            if let Some(offer) = self.recovery.take_resume_request() {
                self.resume_copy(ctx, offer);
            }
            return;
        }
        if !self.conflict_open()
            && let Some(editor) = &mut self.shortcut_editor
        {
            editor.capture(ctx);
        }
        if self.shortcut_editor.is_none() {
            self.scale_shortcuts(ctx);
        }
        let picker_keys = if (self.command_palette.is_some() || self.folder_jump.is_some())
            && !self.conflict_open()
        {
            CommandPalette::take_keys(ctx)
        } else {
            Vec::new()
        };
        let opening_palette_input = self.keyboard(ctx);
        let quick_look_focus = self.show_quick_look(ctx);
        let mut actions = vec![];
        let mut drop_targets = DropTargets::default();
        let mut tab_targets = TabDropTargets::default();
        self.toolbar(ui, &mut actions);
        self.footer(ui);
        #[cfg(target_os = "macos")]
        self.show_file_shelf(ui);
        #[cfg(target_os = "macos")]
        {
            let interactive = !self.keyboard_blocked(ctx);
            let panel_shows_folder = !self.flat_active();
            if let Some(terminal) = &mut self.embedded_terminal {
                terminal.show(ui, interactive);
                let tab = self.panes[self.active].tab();
                let change = terminal.sync_folder(
                    ctx,
                    tab.id,
                    tab.path.local().filter(|_| panel_shows_folder),
                    interactive && !tab.edit_address,
                );
                if let Some(folder) = terminal.current_folder()
                    && self.last_linked_folder.as_deref() != Some(folder)
                {
                    self.last_linked_folder = Some(folder.to_owned());
                }
                if let Some(path) = change {
                    self.tab_mut().navigate(Location::Local(path), ctx);
                }
            }
        }
        self.history.show(ctx, &mut self.show_history);
        #[cfg(target_os = "macos")]
        self.show_activity(ctx);
        if let Some(id) = self.history.retry_requested.take() {
            self.retry_transfer(ctx, &id);
        }
        if let Some(id) = self.history.undo_requested.take() {
            self.undo_operation(ctx, &id);
        }
        self.show_search_results(ui);
        self.sidebar(ui, &mut actions);
        let drop_enabled = self.drop_enabled() && !self.native_drag.active();
        let zed_available = self.tools.zed.is_some();
        let preview = self.settings.preview;
        #[cfg(target_os = "macos")]
        let preview = preview && !self.flat_files.is_open();
        if preview {
            let view = self.folder_view(self.active);
            let (first, count) = self.panes[self.active].tab_mut().preview_selection(view);
            let narrow = ctx.content_rect().width() < 900.0;
            egui::Panel::right("preview")
                .default_size(if narrow { 155.0 } else { 260.0 })
                .size_range(if narrow { 145.0..=165.0 } else { 200.0..=380.0 })
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(colors.surface))
                .show(ui, |panel_ui| {
                    let mut card = workspace_card(colors)
                        .inner_margin(12)
                        .outer_margin(egui::Margin {
                            left: 0,
                            right: 8,
                            top: 8,
                            bottom: 8,
                        })
                        .begin(panel_ui);
                    let ui = &mut card.content_ui;
                    ui.set_min_size(ui.available_size());
                    if count > 1 {
                        ui.label(crate::tr_format!("Selected items: {}", count));
                    }
                    self.preview.show(
                        ui,
                        first.map(|entry| &entry.path),
                        first.map(crate::preview::Fingerprint::from),
                    );
                    card.end(panel_ui);
                });
        }
        self.thumbnails.begin_frame();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(colors.surface).inner_margin(8))
            .show(ui, |ui| {
                let workspace = ui.available_rect_before_wrap();
                let rects = if self.settings.split {
                    self.settings.pane_layout.rects(ui, workspace)
                } else {
                    [workspace, egui::Rect::NOTHING]
                };
                let pane_count = if self.settings.split { 2 } else { 1 };
                for (index, rect) in rects.into_iter().take(pane_count).enumerate() {
                    let mut pane_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("workspace_pane", index))
                            .max_rect(rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    pane_ui.set_clip_rect(ui.clip_rect().intersect(rect));
                    #[cfg(target_os = "macos")]
                    if self.show_flat_files(index, &mut pane_ui) {
                        continue;
                    }
                    render_pane(
                        &mut pane_ui,
                        &mut self.panes[index],
                        PaneOptions {
                            index,
                            active: self.active == index,
                            settings: &self.settings,
                            folder_views: &self.folder_views,
                            idle: drop_enabled,
                            zed_available,
                            thumbnails: Some(&mut self.thumbnails),
                        },
                        &mut actions,
                        &mut drop_targets,
                        &mut tab_targets,
                    );
                }
                ui.advance_cursor_after_rect(workspace);
            });
        self.thumbnails.finish_frame(ctx);
        if self.dialog.is_none()
            && self.comparison.is_none()
            && !self.conflict_open()
            && self.sftp_form.is_none()
            && !self.webdav_open()
            && !self.show_help
            && !self.show_history
            && !self.activity_open()
            && !self.recovery.is_open()
            && self.shortcut_editor.is_none()
            && self.command_palette.is_none()
            && self.quick_look.is_none()
            && self.folder_jump.is_none()
            && !self.settings_window.open
            && !self.show_list_columns
            && !self.search.visible
        {
            for action in actions {
                self.action(action, ctx);
            }
        }
        let enabled = self.drop_enabled();
        if let Some(drop) = tab_targets.finish(ctx, enabled && !self.native_drag.active()) {
            let destination = drop.destination;
            if (self.settings.split || destination == 0) && move_tab(&mut self.panes, drop, ctx) {
                self.active = destination;
            }
        }
        if let Some(Err(error)) =
            self.native_drag
                .handoff(ctx, frame, enabled && !self.jobs.is_busy())
        {
            self.notice = Some((error, true));
        }
        if let Some(result) = drop_targets.finish(ctx, enabled) {
            match result {
                Ok(request) => self.drop_files(request, ctx),
                Err(error) => self.notice = Some((error, true)),
            }
        }
        #[cfg(target_os = "macos")]
        self.poll_flat_files(ctx);
        if let Some(action) = self.search.panel.poll(ctx) {
            self.dispatch_search_result(action, ctx);
        }
        #[cfg(target_os = "macos")]
        if self.protection.active() {
            self.protection.show(ctx, self.jobs.is_busy());
            return;
        }
        #[cfg(target_os = "macos")]
        if self.versions.open {
            self.show_versions(ctx);
            return;
        }
        if self.dialog.is_none()
            && let Some(transfer) = self.jobs.transfer_mut()
            && let Some(conflict) = &mut transfer.conflict
        {
            if conflict.show(ctx) {
                transfer.conflict = None;
                if let Some(palette) = &mut self.command_palette {
                    palette.refocus_query();
                }
                if let Some(jump) = &mut self.folder_jump {
                    jump.refocus_query();
                }
                ctx.request_repaint();
            }
            return;
        }
        self.restore_dialog_file_focus(ctx);
        if let Some(id) = quick_look_focus
            && !self.keyboard_blocked(ctx)
            && self.tab().rendered_rows.contains_key(&id)
        {
            ctx.memory_mut(|memory| memory.request_focus(id));
            ctx.request_repaint();
        }
        if let Some(id) = self.palette_focus_to_restore.take()
            && !self.keyboard_blocked(ctx)
            && !ctx.egui_wants_keyboard_input()
        {
            ctx.memory_mut(|memory| memory.request_focus(id));
            ctx.request_repaint();
        }
        let picker_keys = if let Some(events) = opening_palette_input {
            ctx.input_mut(|input| input.events = events);
            CommandPalette::take_keys(ctx)
        } else {
            picker_keys
        };
        if self.command_palette.is_some() {
            self.show_command_palette(ctx, &picker_keys);
            // Query text belongs to the palette, including when the command
            // opens another dialog later in the frame.
            ctx.input_mut(|input| input.events.clear());
        } else {
            self.show_folder_jump(ctx, &picker_keys);
        }
        self.show_settings(ctx);
        if self.show_list_columns
            && self
                .settings
                .list_columns
                .dialog(ctx, &mut self.list_columns_focus)
        {
            self.show_list_columns = false;
            self.focus_toolbar = !self.settings_window.open;
            ctx.request_repaint();
        }
        self.dialogs(ctx);
        #[cfg(target_os = "macos")]
        self.show_remote_editor(ctx);
        self.show_comparison(ctx);
        if self
            .properties
            .as_ref()
            .is_some_and(|properties| !properties.show(ctx))
        {
            self.properties = None;
        }
        self.sftp_dialog(ctx);
        #[cfg(target_os = "macos")]
        self.show_webdav(ctx);
        if self
            .shortcut_editor
            .as_mut()
            .is_some_and(|editor| editor.show(ctx, &mut self.settings.shortcuts))
        {
            self.shortcut_editor = None;
        }
        if self
            .bookmark_editor
            .as_mut()
            .is_some_and(|editor| editor.show(ctx, &mut self.bookmarks))
        {
            self.bookmark_editor = None;
        }
        if validate_bookmark_shortcuts(&mut self.bookmarks, &self.settings.shortcuts) {
            self.notice = Some((
                crate::i18n::text!("Сочетание избранного очищено: клавиша занята другой командой")
                    .into(),
                false,
            ));
        }
        if let Some(path) =
            self.search
                .show(ctx, self.tools.locate.as_deref(), self.quick_look.is_some())
        {
            self.reveal_search_result(path, ctx);
        }
        if let Some(list) = self.search.preview_requested.take()
            && self.search.visible
        {
            self.open_search_preview(list, ctx);
        }
        #[cfg(target_os = "macos")]
        if let Some(folder) = self.search.archive_requested.take() {
            self.open_archive_search(ctx, Some(&folder));
            ctx.request_repaint();
        }
        if self.jobs.current.is_some()
            || self.application_job.is_some()
            || self.connection.is_some()
            || self
                .panes
                .iter()
                .any(|p| p.tabs.iter().any(Tab::blocking_load))
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.keyboard_had_focus =
            ctx.egui_wants_keyboard_input() && self.file_row_focus(ctx).is_none();
    }
    #[cfg(target_os = "macos")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.menu_bar.detach();
        if let Some(browser) = &self.webdav {
            browser.shutdown();
        }
        if let Some(terminal) = &mut self.embedded_terminal {
            terminal.shutdown();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        #[cfg(target_os = "macos")]
        self.menu_bar.save(storage);
        #[cfg(target_os = "macos")]
        self.protection.save(storage);
        #[cfg(target_os = "macos")]
        self.recovery.queue.save(storage);
        #[cfg(target_os = "macos")]
        self.versions.save(storage);
        #[cfg(target_os = "macos")]
        sftp_access::save(storage, &self.settings.sftp_access);
        #[cfg(target_os = "macos")]
        self.offline_sftp.save(storage);
        // Leave readable paths for older builds and if the session cannot be decoded.
        let mut pinned_tab_counts = [0; 2];
        self.settings.locations = self
            .panes
            .iter()
            .enumerate()
            .map(|(i, pane)| {
                pane.tabs
                    .iter()
                    .filter(|tab| tab.path.has_utf8_paths())
                    .map(|tab| {
                        pinned_tab_counts[i] += usize::from(tab.pinned);
                        tab.path.clone()
                    })
                    .collect()
            })
            .collect();
        self.settings.pinned_tab_counts = pinned_tab_counts;
        self.settings.bookmarks = self
            .bookmarks
            .iter()
            .filter(|bookmark| bookmark.location.has_utf8_paths())
            .map(|bookmark| bookmark.location.clone())
            .collect();
        let saved_bookmarks: Vec<SavedBookmark> =
            self.bookmarks.iter().map(SavedBookmark::from).collect();
        let session = WorkspaceSession {
            panes: std::array::from_fn(|i| self.panes[i].session()),
            active: self.active,
        };
        let saved_views: Vec<_> = self
            .folder_views
            .iter()
            .map(|(location, &view)| SavedFolderView {
                location: location.into(),
                view,
            })
            .collect();
        eframe::set_value(storage, Self::SETTINGS_KEY, &self.settings);
        eframe::set_value(storage, Self::BOOKMARKS_KEY, &saved_bookmarks);
        eframe::set_value(storage, Self::SESSION_KEY, &session);
        eframe::set_value(storage, Self::WORKSPACES_KEY, &self.workspaces);
        #[cfg(target_os = "macos")]
        {
            eframe::set_value(storage, Self::SYNC_PROFILES_KEY, &self.sync_profiles);
            eframe::set_value(storage, Self::COLLECTIONS_KEY, &self.collections);
            eframe::set_value(storage, Self::FOLDER_RULES_KEY, &self.folder_rules.saved);
            eframe::set_value(storage, Self::FILE_MACROS_KEY, &self.file_macros.saved);
            eframe::set_value(storage, Self::SYNC_EVENTS_KEY, &self.sync_events.saved());
            eframe::set_value(storage, Self::FILE_TEMPLATES_KEY, &self.file_templates);
            eframe::set_value(
                storage,
                Self::DOCUMENT_TEMPLATES_KEY,
                &self.document_templates,
            );
            project_templates::save(storage, &self.project_templates);
            if let Some(path) = self.last_linked_folder.as_deref() {
                eframe::set_value(
                    storage,
                    Self::LINKED_FOLDER_KEY,
                    &state::SavedPath::from(path),
                );
            } else {
                storage.remove_string(Self::LINKED_FOLDER_KEY);
            }
            eframe::set_value(
                storage,
                Self::EXTENSIONS_KEY,
                &self.extensions.catalog.installed(),
            );
        }
        eframe::set_value(storage, Self::FOLDER_VIEWS_KEY, &saved_views);
        self.search.save(storage);
        #[cfg(target_os = "macos")]
        self.activity.save(storage);
    }
}

fn file_name(path: &Location) -> String {
    path.name()
}

#[cfg(test)]
mod tests;
