use super::pane_view::sort_controls;
use super::state::{Density, FolderViewChange, PaneOrientation, Settings};
use super::PawCommander;
use crate::i18n::{text, Language};
use crate::icons::{self, Icon};
use crate::shortcuts::ShortcutEditor;
use crate::theme::{paint_focus, theme_choices, Palette};
use crate::tools::Tools;
use eframe::egui::{self, vec2, Button, Context, Id, Response, Ui};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    General,
    Appearance,
    Panes,
    Transfers,
    Tools,
    #[cfg(target_os = "macos")]
    Advanced,
}

impl Page {
    const ALL: &[Self] = &[
        Self::General,
        Self::Appearance,
        Self::Panes,
        Self::Transfers,
        Self::Tools,
        #[cfg(target_os = "macos")]
        Self::Advanced,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::General => text!("Основные"),
            Self::Appearance => text!("Оформление"),
            Self::Panes => text!("Панели"),
            Self::Transfers => text!("Передачи"),
            Self::Tools => text!("Инструменты"),
            #[cfg(target_os = "macos")]
            Self::Advanced => text!("Дополнительно"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Image,
            Self::Panes => Icon::Split,
            Self::Transfers => Icon::Download,
            Self::Tools => Icon::Code,
            #[cfg(target_os = "macos")]
            Self::Advanced => Icon::Grid,
        }
    }
}

#[derive(Default)]
pub(super) struct SettingsWindow {
    pub(super) open: bool,
    page: Page,
    focus_page: bool,
    previous_focus: Option<Id>,
    tool_check: Option<Receiver<Tools>>,
}

impl SettingsWindow {
    fn navigation(&mut self, ui: &mut Ui, compact: bool) {
        let colors = Palette::from_ctx(ui.ctx());
        let sizing = ui.is_sizing_pass();
        let mut focus = |response: &Response| {
            if self.focus_page && !sizing {
                response.request_focus();
                self.focus_page = false;
            }
        };
        if compact {
            let menu = egui::ComboBox::from_id_salt("settings_page")
                .selected_text(self.page.title())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for &page in Page::ALL {
                        ui.selectable_value(&mut self.page, page, page.title());
                    }
                });
            focus(&menu.response);
            paint_focus(ui, &menu.response, 6);
            return;
        }

        for &page in Page::ALL {
            let selected = self.page == page;
            let color = if selected { colors.blue } else { colors.muted };
            let icon = egui::Atom::paint(vec2(18.0, 18.0), move |ui, args| {
                icons::paint(ui, args.rect, page.icon(), color);
            });
            let button = Button::selectable(selected, (icon, page.title(), egui::Atom::grow()))
                .min_size(vec2(ui.available_width(), 37.0));
            let response = ui.add(button);
            if selected {
                focus(&response);
            }
            paint_focus(ui, &response, 8);
            if response.clicked() {
                self.page = page;
                response.request_focus();
            }
        }
    }
}

fn link(ui: &mut Ui, enabled: bool, label: &str) -> Response {
    let arrow = egui::Atom::paint(vec2(15.0, 15.0), |ui, args| {
        icons::paint(
            ui,
            args.rect,
            Icon::Forward,
            Palette::from_ctx(ui.ctx()).muted,
        );
    });
    let button = Button::new(label)
        .right_text(arrow)
        .min_size(vec2(ui.available_width(), 36.0));
    let response = ui.add_enabled(enabled, button);
    paint_focus(ui, &response, 8);
    response
}

impl PawCommander {
    pub(super) fn open_settings(&mut self, ctx: &Context, previous_focus: Option<Id>) {
        self.settings_window.open = true;
        self.settings_window.previous_focus = previous_focus;
        self.settings_window.focus_page = true;
        Self::restore_focus(ctx, None);
        ctx.request_repaint();
    }

    pub(super) fn show_settings(&mut self, ctx: &Context) {
        if !self.settings_window.open {
            return;
        }
        // Give the existing editors exclusive input until they close.
        if self.shortcut_editor.is_some()
            || self.show_list_columns
            || self.dialog.is_some()
            || self.comparison.is_some()
            || self.show_help
        {
            self.settings_window.focus_page = true;
            return;
        }

        let width = (ctx.content_rect().width() - 56.0).clamp(200.0, 648.0);
        let height = (ctx.content_rect().height() - 56.0).clamp(160.0, 410.0);
        let compact = width < 565.0 || height < 325.0;
        let modal = egui::Modal::new(Id::unique("settings_window"))
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_height(height);
                ui.horizontal(|ui| {
                    ui.heading(text!("Настройки"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::compact_button(ui, Icon::Close, text!("Закрыть"), false).clicked()
                        {
                            ui.close();
                        }
                        if width >= 440.0 {
                            ui.weak(text!("Изменения применяются сразу"));
                        }
                    });
                });
                ui.separator();
                ui.add_space(4.0);
                if compact {
                    self.settings_window.navigation(ui, true);
                    self.settings_page(ui);
                } else {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(180.0);
                            self.settings_window.navigation(ui, false);
                        });
                        ui.add_space(5.0);
                        ui.vertical(|ui| self.settings_page(ui));
                    });
                }
            });
        if modal.should_close() {
            self.settings_window.open = false;
            Self::restore_focus(ctx, None);
            self.palette_focus_to_restore = self.settings_window.previous_focus.take();
            ctx.request_repaint();
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        let page = self.settings_window.page;
        let colors = Palette::from_ctx(ui.ctx());
        egui::Frame::new()
            .fill(colors.bg)
            .corner_radius(10)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(page)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        match page {
                            Page::General => self.general_settings(ui),
                            Page::Appearance => self.appearance_settings(ui),
                            Page::Panes => self.pane_settings(ui),
                            Page::Transfers => self.transfer_settings(ui),
                            Page::Tools => self.tool_settings(ui),
                            #[cfg(target_os = "macos")]
                            Page::Advanced => self.advanced_settings(ui),
                        }
                        if let Some(item) = ui
                            .memory(|m| m.focused())
                            .and_then(|id| ui.ctx().read_response(id))
                            && item.layer_id == ui.layer_id()
                            && item.gained_focus()
                            && !ui.clip_rect().contains_rect(item.rect)
                        {
                            item.scroll_to_me(None);
                        }
                    });
            });
    }

    fn general_settings(&mut self, ui: &mut Ui) {
        ui.strong(text!("Язык"));
        ui.horizontal_wrapped(|ui| {
            for (language, label) in [
                (Language::English, "English"),
                (Language::Russian, "Русский"),
                #[cfg(target_os = "macos")]
                (Language::Czech, "Čeština"),
            ] {
                let choice = ui.selectable_value(&mut self.settings.language, language, label);
                paint_focus(ui, &choice, 5);
                if choice.changed() {
                    crate::i18n::set_language(language);
                    self.preview.refresh();
                    ui.ctx().request_repaint();
                }
            }
        });
        ui.separator();
        #[cfg(target_os = "macos")]
        {
            self.menu_bar.setting(ui);
            ui.checkbox(
                &mut self.settings.inline_quick_look,
                text!("Быстрый просмотр в главном окне"),
            );
            ui.separator();
        }
        if link(ui, true, text!("Горячие клавиши")).clicked() {
            self.shortcut_editor = Some(ShortcutEditor::new(&self.settings.shortcuts));
            Self::restore_focus(ui.ctx(), None);
        }
        if link(ui, true, text!("О PawCommander")).clicked() {
            self.show_help = true;
        }
    }

    fn appearance_settings(&mut self, ui: &mut Ui) {
        ui.strong(text!("Тема оформления"));
        theme_choices(ui, &mut self.settings.theme, self.settings.high_contrast);
        ui.separator();
        ui.strong(text!("Масштаб интерфейса"));
        ui.horizontal_wrapped(|ui| {
            for scale in Settings::UI_SCALES {
                let response =
                    ui.selectable_label(self.settings.ui_scale == scale, format!("{scale}%"));
                paint_focus(ui, &response, 5);
                if response.clicked() {
                    self.settings.set_ui_scale(ui.ctx(), scale);
                }
            }
        });
        if ui
            .checkbox(
                &mut self.settings.high_contrast,
                text!("Высокая контрастность"),
            )
            .changed()
        {
            self.settings
                .theme
                .apply(ui.ctx(), self.settings.high_contrast);
        }
    }

    fn pane_settings(&mut self, ui: &mut Ui) {
        ui.strong(text!("Расположение панелей"));
        ui.horizontal_wrapped(|ui| {
            for orientation in [PaneOrientation::SideBySide, PaneOrientation::Stacked] {
                let response = ui.selectable_value(
                    &mut self.settings.pane_layout.orientation,
                    orientation,
                    orientation.label(),
                );
                paint_focus(ui, &response, 5);
            }
        });
        ui.separator();
        ui.strong(text!("Вид текущей папки"));
        let view = self.folder_view(self.active);
        let mut hidden = view.hidden;
        if ui.checkbox(&mut hidden, text!("Скрытые файлы")).changed() {
            self.change_folder_view(self.active, FolderViewChange::Hidden(hidden));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(text!("Плотность"));
            for density in [Density::Standard, Density::Compact] {
                let item = ui.selectable_label(view.density == density, density.label());
                paint_focus(ui, &item, 5);
                if item.clicked() {
                    self.change_folder_view(self.active, FolderViewChange::Density(density));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(text!("Сортировка"));
            if let Some(sort) = sort_controls(ui, view.order) {
                self.change_folder_view(self.active, FolderViewChange::Sort(sort));
            }
        });
        ui.separator();
        if link(ui, true, text!("Столбцы списка")).clicked() {
            self.show_list_columns = true;
            self.list_columns_focus = true;
        }
    }

    fn transfer_settings(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.settings.verify_copies,
            text!("Проверять копии (SHA-256)"),
        );
        ui.weak(text!("Сверять контрольную сумму копии с оригиналом. Действует для новых заданий копирования и может замедлить передачу."));
        ui.separator();
        if link(ui, true, text!("Скорость передачи…")).clicked() {
            self.open_transfer_limits(ui.ctx());
        }
        #[cfg(target_os = "macos")]
        {
            if link(ui, !self.jobs.is_busy(), text!("Версии файлов")).clicked() {
                self.settings_window.focus_page = true;
                self.versions.manage();
                ui.ctx().request_repaint();
            }
            if link(ui, true, text!("Защищённые папки")).clicked() {
                self.settings_window.focus_page = true;
                self.protection.manage(self.tab().path.clone());
            }
        }
        if link(ui, true, &crate::tr_format!("Crash recovery")).clicked() {
            self.settings_window.focus_page = true;
            self.recovery.reopen(ui.ctx());
        }
    }

    #[cfg(target_os = "macos")]
    fn advanced_settings(&mut self, ui: &mut Ui) {
        let transfer = link(ui, true, text!("Перенос настроек…"));
        if transfer.clicked() {
            self.open_settings_transfer(transfer.id, ui.ctx());
        }
        ui.weak(text!(
            "Файл переносит оформление, сочетания клавиш и общие настройки копирования."
        ));
        ui.separator();
        let report = link(ui, true, text!("Диагностический отчёт…"));
        if report.clicked() {
            self.open_diagnostics(report.id, ui.ctx());
        }
        ui.weak(text!(
            "Проверьте версию приложения и недавние ошибки перед сохранением отчёта."
        ));
    }

    fn tool_settings(&mut self, ui: &mut Ui) {
        #[cfg(target_os = "macos")]
        {
            if link(ui, true, text!("Внешние редакторы…")).clicked() {
                self.action(super::actions::Action::ConfigureExternalEditors, ui.ctx());
            }
            if link(ui, true, text!("Пользовательские действия…")).clicked()
            {
                self.action(super::actions::Action::ManageCustomActions, ui.ctx());
            }
            let extensions = link(ui, true, text!("Расширения просмотра…"));
            if extensions.clicked() {
                self.open_extensions(None, Some(extensions.id), ui.ctx());
            }
            if self.remote_editor.available() && link(ui, true, text!("Правка SFTP")).clicked()
            {
                self.settings_window.open = false;
                self.remote_editor.reveal();
            }
            ui.separator();
        }
        let label = ui.strong(text!("Внешний инструмент сравнения"));
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.diff_tool)
                .hint_text(text!("Авто (FileMerge при наличии)"))
                .desired_width(f32::INFINITY),
        )
        .labelled_by(label.id);
        let configured = self.settings.diff_tool.trim();
        if !configured.is_empty() && !std::path::Path::new(configured).is_absolute() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Укажите абсолютный путь к исполняемому файлу"),
            );
        }
        ui.separator();
        ui.strong(text!("Обнаружение программ"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for (name, path) in [
                ("locate", &self.tools.locate),
                ("Zed", &self.tools.zed),
                ("FileMerge", &self.tools.diff),
            ] {
                if let Some(path) = path {
                    ui.label(crate::tr_format!("{name}: found", name = name))
                        .on_hover_text(path.display().to_string());
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        crate::tr_format!("{name}: not found", name = name),
                    );
                }
            }
        });
        if ui
            .add_enabled(
                self.settings_window.tool_check.is_none(),
                Button::new(text!("Проверить снова")),
            )
            .clicked()
        {
            let (tx, rx) = mpsc::channel();
            self.settings_window.tool_check = Some(rx);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(Tools::detect());
                ctx.request_repaint();
            });
        }
        if self.tools.locate.is_none() {
            ui.small(text!(
                "locate: установите locate/plocate и создайте индекс средствами ОС."
            ));
        }
        if self.tools.zed.is_none() {
            ui.small(text!(
                "Zed: установите редактор; для нестандартного пути — cli: install cli binary."
            ));
        }
    }

    pub(super) fn poll_tool_check(&mut self) {
        if let Some(check) = &self.settings_window.tool_check {
            match check.try_recv() {
                Ok(tools) => self.tools = tools,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {}
            }
            self.settings_window.tool_check = None;
        }
    }
}
