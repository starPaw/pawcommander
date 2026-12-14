use super::actions::Action;
use super::state::{FolderViewChange, PaneOrientation};
use super::PawCommander;
use crate::icons;
use crate::icons::Icon;
use crate::shortcuts::Command;
use crate::theme::{paint_focus, Palette};
use eframe::egui;
use eframe::egui::{Sense, Vec2};

impl PawCommander {
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let ctx = &ui.ctx().clone();
        let colors = Palette::from_ctx(ctx);
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(colors.surface)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    if cfg!(target_os = "macos") {
                        // Keep the native close, minimize and zoom controls clear.
                        ui.add_space((88.0 / ctx.zoom_factor() - 12.0).max(0.0));
                    }
                    let tab = self.tab();
                    let writable = !tab.path.is_archive();
                    #[cfg(target_os = "macos")]
                    let writable = writable && !self.flat_active();
                    for (icon, tip, enabled, action) in [
                        (
                            Icon::Back,
                            Command::Back,
                            tab.history_index > 0,
                            Action::Back,
                        ),
                        (
                            Icon::Forward,
                            Command::Forward,
                            tab.history_index + 1 < tab.history.len(),
                            Action::Forward,
                        ),
                        (
                            Icon::Up,
                            Command::Parent,
                            tab.path.parent().is_some(),
                            Action::Up,
                        ),
                        (Icon::Refresh, Command::Refresh, true, Action::Refresh),
                    ] {
                        let tip = self.settings.shortcuts.hint(ctx, tip, tip.label());
                        if ui
                            .add_enabled_ui(enabled, |ui| icons::button(ui, icon, "", false))
                            .inner
                            .on_hover_text(tip)
                            .clicked()
                        {
                            actions.push(action);
                        }
                    }
                    ui.separator();
                    for (icon, tip, enabled, action) in [
                        (
                            Icon::NewFolder,
                            self.settings.shortcuts.hint(
                                ctx,
                                Command::NewFolder,
                                Command::NewFolder.label(),
                            ),
                            writable && !self.conflict_open(),
                            Action::NewFolder,
                        ),
                        (
                            Icon::Copy,
                            crate::i18n::text!("Копировать · ⌘/Ctrl+C").into(),
                            writable && !self.tab().selected.is_empty(),
                            Action::Copy(false),
                        ),
                        (
                            Icon::Paste,
                            crate::i18n::text!("Вставить · ⌘/Ctrl+V").into(),
                            writable && !self.conflict_open(),
                            Action::Paste(false),
                        ),
                    ] {
                        if ui
                            .add_enabled_ui(enabled, |ui| icons::button(ui, icon, "", false))
                            .inner
                            .on_hover_text(tip)
                            .clicked()
                        {
                            actions.push(action);
                        }
                    }
                    let compact = ctx.content_rect().width() < 850.0;
                    let linked_button = cfg!(target_os = "macos") && self.settings.split;
                    let reserved = if compact { 192.0 } else { 300.0 }
                        + if linked_button { 37.0 } else { 0.0 };
                    let room = ui.available_width() - reserved;
                    let search_width = room.clamp(icons::TOOLBAR_BUTTON_SIZE, 440.0);
                    let gap = (room - search_width) * 0.5;
                    if gap > 5.0 {
                        drag_space(ui, gap - 5.0);
                    }
                    let search_label = if search_width >= 150.0 {
                        crate::i18n::text!("Поиск файлов…")
                    } else if search_width >= 95.0 {
                        crate::i18n::text!("Поиск…")
                    } else {
                        ""
                    };
                    let search_enabled = !self.keyboard_blocked(ctx);
                    let search = ui
                        .add_enabled_ui(search_enabled, |ui| {
                            icons::button_width(
                                ui,
                                Icon::Search,
                                search_label,
                                self.search.visible,
                                search_width,
                            )
                        })
                        .inner;
                    if search_width >= 260.0 {
                        let keys = self.settings.shortcuts.keys(ctx, Command::Search);
                        if !keys.is_empty() {
                            let rect = search.rect.shrink2(egui::vec2(10.0, 0.0));
                            ui.painter().with_clip_rect(rect).text(
                                rect.right_center(),
                                egui::Align2::RIGHT_CENTER,
                                keys,
                                egui::FontId::proportional(11.0),
                                colors.muted,
                            );
                        }
                    }
                    if search
                        .on_hover_text(self.settings.shortcuts.hint(
                            ctx,
                            Command::Search,
                            Command::Search.label(),
                        ))
                        .clicked()
                    {
                        self.open_search();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.settings_menu(ui, actions);
                        if icons::button(ui, Icon::Info, "", self.settings.preview)
                            .on_hover_text(self.settings.shortcuts.hint(
                                ctx,
                                Command::Preview,
                                Command::Preview.label(),
                            ))
                            .clicked()
                        {
                            self.settings.preview = !self.settings.preview;
                        }
                        let split_icon = match self.settings.pane_layout.orientation {
                            PaneOrientation::SideBySide => Icon::Split,
                            PaneOrientation::Stacked => Icon::SplitStacked,
                        };
                        if icons::button(ui, split_icon, "", self.settings.split)
                            .on_hover_text(self.settings.shortcuts.hint(
                                ctx,
                                Command::Split,
                                Command::Split.label(),
                            ))
                            .clicked()
                        {
                            self.toggle_split();
                        }
                        #[cfg(target_os = "macos")]
                        if self.settings.split {
                            let linked = self.linked_navigation.is_some();
                            let label = if linked {
                                crate::i18n::text!("Разъединить навигацию панелей")
                            } else {
                                Command::LinkNavigation.label()
                            };
                            let hint =
                                self.settings
                                    .shortcuts
                                    .hint(ctx, Command::LinkNavigation, label);
                            if ui
                                .add_enabled_ui(self.can_link_navigation(), |ui| {
                                    icons::button(ui, Icon::LinkNavigation, "", linked)
                                })
                                .inner
                                .on_hover_text(hint)
                                .clicked()
                            {
                                self.toggle_link_navigation();
                            }
                        }
                        let sidebar = self.settings.pane_layout.sidebar_visible;
                        let hint = if sidebar {
                            crate::i18n::text!("Скрыть боковую панель")
                        } else {
                            crate::i18n::text!("Показать боковую панель")
                        };
                        if icons::button(ui, Icon::Sidebar, "", sidebar)
                            .on_hover_text(hint)
                            .clicked()
                        {
                            self.settings.pane_layout.sidebar_visible = !sidebar;
                        }
                        ui.separator();
                        if ui
                            .add_enabled_ui(self.jobs.current.is_none(), |ui| {
                                icons::button(
                                    ui,
                                    Icon::Server,
                                    if compact { "" } else { "SFTP" },
                                    self.tab().path.remote(),
                                )
                            })
                            .inner
                            .on_hover_text(crate::i18n::text!("Подключиться по SFTP"))
                            .clicked()
                        {
                            actions.push(Action::ConnectSftp);
                        }
                        if ui.available_width() > 0.0 {
                            drag_space(ui, ui.available_width());
                        }
                    });
                });
            });
    }

    fn settings_menu(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        let menu = ui.scope_id().with("settings_menu");
        let label = if ctx.content_rect().width() >= 850.0 {
            crate::i18n::text!("Настройки")
        } else {
            ""
        };
        let button = icons::button(
            ui,
            Icon::Settings,
            label,
            egui::Popup::is_id_open(&ctx, menu),
        )
        .on_hover_text(crate::i18n::text!("Настройки"));
        if self.focus_toolbar && !self.settings_window.open {
            button.request_focus();
            paint_focus(ui, &button, 8);
            self.focus_toolbar = false;
        }
        let focus_entry = menu.with("focus_entry");
        if button.clicked() && !egui::Popup::is_id_open(&ctx, menu) {
            ui.data_mut(|data| data.insert_temp(focus_entry, true));
        }
        let popup = egui::Popup::menu(&button).id(menu).show(|ui| {
            ui.set_min_width(230.0);
            ui.spacing_mut().button_padding.x = 8.0;
            let command_button = |ui: &mut egui::Ui, command: Command| {
                let keys = self.settings.shortcuts.keys(&ctx, command);
                let item = ui.add_enabled(
                    !self.conflict_open(),
                    egui::Button::new(command.label()).shortcut_text(keys),
                );
                paint_focus(ui, &item, 5);
                item
            };
            let settings = command_button(ui, Command::Settings);
            if !ui.is_sizing_pass()
                && ui
                    .data_mut(|data| data.remove_temp::<bool>(focus_entry))
                    .is_some()
            {
                settings.request_focus();
            }
            ui.separator();
            let mut hidden = self.folder_view(self.active).hidden;
            let toggle = ui.checkbox(&mut hidden, crate::i18n::text!("Скрытые файлы"));
            paint_focus(ui, &toggle, 5);
            let palette = command_button(ui, Command::Palette);
            #[cfg(target_os = "macos")]
            if command_button(ui, Command::Help).clicked() {
                self.open_help(Some(button.id), &ctx);
                ui.close();
                return;
            }
            if settings.clicked() {
                self.open_settings(&ctx, Some(button.id));
                ui.close();
            } else if toggle.changed() {
                actions
                    .push(self.folder_view_action(self.active, FolderViewChange::Hidden(hidden)));
                ui.close();
            } else if palette.clicked() {
                self.open_command_palette(&ctx, Some(button.id), String::new());
                ui.close();
            }
        });
        let open = egui::Popup::is_id_open(&ctx, menu);
        if popup.is_some() && !open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            button.request_focus();
        }
        ctx.accesskit_node_builder(button.id, |node| node.set_expanded(open));
    }
}

fn drag_space(ui: &mut egui::Ui, width: f32) {
    let (_, drag) =
        ui.allocate_exact_size(Vec2::new(width, icons::TOOLBAR_BUTTON_SIZE), Sense::drag());
    if cfg!(target_os = "macos") && drag.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}
