use super::pane_view::sort_controls;
use super::state::{Density, FolderViewChange, PaneOrientation, Settings};
use super::PawCommander;
use crate::i18n::{text, Language};
use crate::icons::{self, Icon};
use crate::list_columns::Column;
use crate::name_match::normalize;
use crate::shortcuts::ShortcutEditor;
use crate::theme::{paint_focus, theme_choices, Palette, Theme};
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
    query: String,
    focus_page: bool,
    previous_focus: Option<Id>,
    tool_check: Option<Receiver<Tools>>,
}

impl SettingsWindow {
    fn header(&mut self, ui: &mut Ui) -> bool {
        let colors = Palette::from_ctx(ui.ctx());
        let can_handle_keys = ui.memory(|m| m.top_modal_layer() == Some(ui.layer_id()))
            && !egui::Popup::is_any_open(ui.ctx());
        let find = can_handle_keys
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
        let mut clear = can_handle_keys
            && !self.query.is_empty()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.available_width() >= 350.0 {
                ui.heading(text!("Настройки"));
            }
            if ui.available_width() >= 525.0 {
                ui.weak(text!("Изменения применяются сразу"));
            }
            let width = ui.available_width() - icons::COMPACT_SIZE - ui.spacing().item_spacing.x;
            ui.add_space((width - 300.0).max(0.0));
            let field = egui::Frame::new()
                .fill(colors.bg)
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(8, 2))
                .show(ui, |ui| {
                    ui.set_width(width.min(300.0) - 16.0);
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let (icon, _) = ui.allocate_exact_size(vec2(17., 17.), egui::Sense::hover());
                    icons::paint(ui, icon, Icon::Search, colors.muted);
                    let label = text!("Поиск в настройках…");
                    let mut field = egui::TextEdit::singleline(&mut self.query)
                        .id(Id::unique("settings_search"))
                        .hint_text(label)
                        .frame(egui::Frame::NONE)
                        .margin(0)
                        .desired_width(ui.available_width() - icons::COMPACT_SIZE - 5.0)
                        .show(ui);
                    let response = field.response;
                    ui.ctx()
                        .accesskit_node_builder(response.id, |node| node.set_label(label));
                    if !self.query.is_empty() {
                        clear |=
                            icons::compact_button(ui, Icon::Close, text!("Очистить поиск"), false)
                                .clicked();
                    }
                    if clear {
                        self.query.clear();
                    }
                    if find || clear {
                        self.focus_page = false;
                        response.request_focus();
                        field.state.cursor.set_char_range(Some(
                            egui::text::CCursorRange::select_all_str(&self.query),
                        ));
                        field.state.store(ui.ctx(), response.id);
                    }
                    changed = clear || response.changed();
                    response.has_focus()
                });
            ui.painter().rect_stroke(
                field.response.rect,
                8,
                egui::Stroke::new(
                    1.0,
                    if field.inner {
                        colors.blue
                    } else {
                        colors.line
                    },
                ),
                egui::StrokeKind::Inside,
            );
            if icons::compact_button(ui, Icon::Close, text!("Закрыть"), false).clicked() {
                ui.close();
            }
        });
        changed
    }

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

/// Render the same controls on their page and in search results. The actual
/// translated label is the search key, alongside values such as theme names.
struct SettingsList<'a> {
    ui: &'a mut Ui,
    page: Page,
    query: &'a str,
    heading: bool,
    found: bool,
}

fn matches(query: &str, page: Page, label: &str, values: &[&str]) -> bool {
    if query.is_empty() {
        return true;
    }
    let fields = format!("{} {label} {}", page.title(), values.join(" "));
    let normalized = normalize(&fields);
    query
        .split_whitespace()
        .all(|word| normalized.contains(word))
}

impl SettingsList<'_> {
    fn item<R>(
        &mut self,
        label: &str,
        values: &[&str],
        show: impl FnOnce(&mut Ui, &str) -> R,
    ) -> Option<R> {
        if !matches(self.query, self.page, label, values) {
            return None;
        }
        if self.heading {
            if self.found {
                self.ui.separator();
            }
            let colors = Palette::from_ctx(self.ui.ctx());
            self.ui
                .colored_label(colors.blue, egui::RichText::new(self.page.title()).strong());
            self.heading = false;
        }
        self.found = true;
        Some(
            self.ui
                .push_id((self.page, label), |ui| show(ui, label))
                .inner,
        )
    }

    fn separator(&mut self) {
        if self.query.is_empty() {
            self.ui.separator();
        }
    }

    fn link(&mut self, enabled: bool, label: &str) -> Option<Response> {
        self.item(label, &[], |ui, label| link(ui, enabled, label))
            .filter(Response::clicked)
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
        self.settings_window.query.clear();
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

        let width = (ctx.content_rect().width() - 56.0).clamp(200.0, 728.0);
        let height = (ctx.content_rect().height() - 56.0).clamp(160.0, 494.0);
        let compact = width < 565.0 || height < 325.0;
        let modal = egui::Modal::new(Id::unique("settings_window"))
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(16))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_height(height);
                let changed = self.settings_window.header(ui);
                ui.separator();
                ui.add_space(4.0);
                if !self.settings_window.query.trim().is_empty() {
                    self.settings_page(ui, changed);
                } else if compact {
                    self.settings_window.navigation(ui, true);
                    self.settings_page(ui, false);
                } else {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(180.0);
                            self.settings_window.navigation(ui, false);
                        });
                        ui.add_space(5.0);
                        ui.vertical(|ui| self.settings_page(ui, false));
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

    fn settings_page(&mut self, ui: &mut Ui, reset_scroll: bool) {
        let page = self.settings_window.page;
        let query = normalize(self.settings_window.query.trim()).into_owned();
        let colors = Palette::from_ctx(ui.ctx());
        egui::Frame::new()
            .fill(colors.bg)
            .corner_radius(10)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(query.is_empty().then_some(page));
                if reset_scroll {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let mut list = SettingsList {
                        ui,
                        page,
                        query: &query,
                        heading: false,
                        found: false,
                    };
                    for &section in Page::ALL {
                        if query.is_empty() && section != page {
                            continue;
                        }
                        list.page = section;
                        list.heading = !query.is_empty();
                        match section {
                            Page::General => self.general_settings(&mut list),
                            Page::Appearance => self.appearance_settings(&mut list),
                            Page::Panes => self.pane_settings(&mut list),
                            Page::Transfers => self.transfer_settings(&mut list),
                            Page::Tools => self.tool_settings(&mut list),
                            #[cfg(target_os = "macos")]
                            Page::Advanced => self.advanced_settings(&mut list),
                        }
                    }
                    if !list.found {
                        ui.weak(text!("Совпадений нет"));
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

    fn general_settings(&mut self, list: &mut SettingsList<'_>) {
        let languages = [
            (Language::English, "English"),
            (Language::Russian, "Русский"),
            #[cfg(target_os = "macos")]
            (Language::Czech, "Čeština"),
        ];
        list.item(
            text!("Язык"),
            &languages.map(|(_, name)| name),
            |ui, label| {
                ui.strong(label);
                ui.horizontal_wrapped(|ui| {
                    for (language, name) in languages {
                        let choice =
                            ui.selectable_value(&mut self.settings.language, language, name);
                        paint_focus(ui, &choice, 5);
                        if choice.changed() {
                            crate::i18n::set_language(language);
                            self.preview.refresh();
                            ui.ctx().request_repaint();
                        }
                    }
                });
            },
        );
        list.separator();
        #[cfg(target_os = "macos")]
        {
            list.item(
                text!("PawCommander в строке меню"),
                &[],
                |ui, _| self.menu_bar.setting(ui),
            );
            if crate::macos_application::metrics::available() {
                list.item(
                    text!("Отправлять статистику использования"),
                    &[],
                    |ui, _| {
                        crate::macos_application::metrics::setting(ui);
                    },
                );
            }
            list.item(
                text!("Быстрый просмотр в главном окне"),
                &["Quick Look"],
                |ui, label| {
                    ui.checkbox(&mut self.settings.inline_quick_look, label);
                },
            );
            list.separator();
        }
        if list.link(true, text!("Горячие клавиши")).is_some() {
            self.shortcut_editor = Some(ShortcutEditor::new(&self.settings.shortcuts));
            Self::restore_focus(list.ui.ctx(), None);
        }
        if list.link(true, text!("О PawCommander")).is_some() {
            self.show_help = true;
        }
    }

    fn appearance_settings(&mut self, list: &mut SettingsList<'_>) {
        let themes = [
            Theme::Latte,
            Theme::Frappe,
            Theme::Macchiato,
            Theme::Mocha,
            Theme::System,
        ];
        list.item(
            text!("Тема оформления"),
            &themes.map(Theme::name),
            |ui, label| {
                ui.strong(label);
                theme_choices(ui, &mut self.settings.theme, self.settings.high_contrast);
            },
        );
        list.separator();
        list.item(
            text!("Масштаб интерфейса"),
            &[],
            |ui, label| {
                ui.strong(label);
                ui.horizontal_wrapped(|ui| {
                    for scale in Settings::UI_SCALES {
                        let response = ui
                            .selectable_label(self.settings.ui_scale == scale, format!("{scale}%"));
                        paint_focus(ui, &response, 5);
                        if response.clicked() {
                            self.settings.set_ui_scale(ui.ctx(), scale);
                        }
                    }
                });
            },
        );
        list.item(
            text!("Высокая контрастность"),
            &[],
            |ui, label| {
                if ui
                    .checkbox(&mut self.settings.high_contrast, label)
                    .changed()
                {
                    self.settings
                        .theme
                        .apply(ui.ctx(), self.settings.high_contrast);
                }
            },
        );
    }

    fn pane_settings(&mut self, list: &mut SettingsList<'_>) {
        let orientations = [PaneOrientation::SideBySide, PaneOrientation::Stacked];
        list.item(
            text!("Расположение панелей"),
            &orientations.map(PaneOrientation::label),
            |ui, label| {
                ui.strong(label);
                ui.horizontal_wrapped(|ui| {
                    for orientation in orientations {
                        let response = ui.selectable_value(
                            &mut self.settings.pane_layout.orientation,
                            orientation,
                            orientation.label(),
                        );
                        paint_focus(ui, &response, 5);
                    }
                });
            },
        );
        list.separator();
        let view = self.folder_view(self.active);
        let folder = text!("Вид текущей папки");
        if list.query.is_empty() {
            list.ui.strong(folder);
        }
        list.item(
            text!("Скрытые файлы"),
            &[folder],
            |ui, label| {
                let mut hidden = view.hidden;
                if ui.checkbox(&mut hidden, label).changed() {
                    self.change_folder_view(self.active, FolderViewChange::Hidden(hidden));
                }
            },
        );
        list.item(
            text!("Плотность"),
            &[folder, Density::Standard.label(), Density::Compact.label()],
            |ui, label| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    for density in [Density::Standard, Density::Compact] {
                        let item = ui.selectable_label(view.density == density, density.label());
                        paint_focus(ui, &item, 5);
                        if item.clicked() {
                            self.change_folder_view(
                                self.active,
                                FolderViewChange::Density(density),
                            );
                        }
                    }
                });
            },
        );
        list.item(
            text!("Сортировка"),
            &[
                folder,
                Column::Name.label(),
                Column::Size.label(),
                Column::Modified.label(),
            ],
            |ui, label| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    if let Some(sort) = sort_controls(ui, view.order) {
                        self.change_folder_view(self.active, FolderViewChange::Sort(sort));
                    }
                });
            },
        );
        list.separator();
        if list.link(true, text!("Столбцы списка")).is_some() {
            self.show_list_columns = true;
            self.list_columns_focus = true;
        }
    }

    fn transfer_settings(&mut self, list: &mut SettingsList<'_>) {
        list.item(text!("Проверять копии (SHA-256)"), &[], |ui, label| {
            ui.checkbox(&mut self.settings.verify_copies, label);
            ui.weak(text!("Сверять контрольную сумму копии с оригиналом. Действует для новых заданий копирования и может замедлить передачу."));
        });
        list.separator();
        if list.link(true, text!("Скорость передачи…")).is_some() {
            self.open_transfer_limits(list.ui.ctx());
        }
        #[cfg(target_os = "macos")]
        {
            if list
                .link(!self.jobs.is_busy(), text!("Версии файлов"))
                .is_some()
            {
                self.settings_window.focus_page = true;
                self.versions.manage();
                list.ui.ctx().request_repaint();
            }
            if list.link(true, text!("Защищённые папки")).is_some() {
                self.settings_window.focus_page = true;
                self.protection.manage(self.tab().path.clone());
            }
        }
        if list
            .link(true, &crate::tr_format!("Crash recovery"))
            .is_some()
        {
            self.settings_window.focus_page = true;
            self.recovery.reopen(list.ui.ctx());
        }
    }

    #[cfg(target_os = "macos")]
    fn advanced_settings(&mut self, list: &mut SettingsList<'_>) {
        if let Some(transfer) = list.link(true, text!("Перенос настроек…")) {
            self.open_settings_transfer(transfer.id, list.ui.ctx());
        }
        if list.query.is_empty() {
            list.ui.weak(text!(
                "Файл переносит оформление, сочетания клавиш и общие настройки копирования."
            ));
        }
        list.separator();
        if let Some(report) = list.link(true, text!("Диагностический отчёт…"))
        {
            self.open_diagnostics(report.id, list.ui.ctx());
        }
        if list.query.is_empty() {
            list.ui.weak(text!(
                "Проверьте версию приложения и недавние ошибки перед сохранением отчёта."
            ));
        }
    }

    fn tool_settings(&mut self, list: &mut SettingsList<'_>) {
        #[cfg(target_os = "macos")]
        {
            if list.link(true, text!("Внешние редакторы…")).is_some() {
                self.action(
                    super::actions::Action::ConfigureExternalEditors,
                    list.ui.ctx(),
                );
            }
            if list
                .link(true, text!("Пользовательские действия…"))
                .is_some()
            {
                self.action(super::actions::Action::ManageCustomActions, list.ui.ctx());
            }
            if let Some(extensions) = list.link(true, text!("Расширения просмотра…"))
            {
                self.open_extensions(None, Some(extensions.id), list.ui.ctx());
            }
            if self.remote_editor.available() && list.link(true, text!("Правка SFTP")).is_some()
            {
                self.settings_window.open = false;
                self.remote_editor.reveal();
            }
            list.separator();
        }
        let hint = text!("Авто (FileMerge при наличии)");
        list.item(
            text!("Внешний инструмент сравнения"),
            &[hint],
            |ui, label| {
                let label = ui.strong(label);
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.diff_tool)
                        .hint_text(hint)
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
            },
        );
        list.separator();
        list.item(
            text!("Обнаружение программ"),
            &["locate", "Zed", "FileMerge", text!("Проверить снова")],
            |ui, label| {
                ui.strong(label);
                self.detected_tools(ui);
            },
        );
    }

    fn detected_tools(&mut self, ui: &mut Ui) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt;
    use egui::{Event, Key, Modifiers};

    #[test]
    fn search_settings_across_pages_and_clear_before_closing() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(folder.path().to_owned()));
        app.open_settings(&ctx, None);
        let draw = |app: &mut PawCommander, events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(500., 340.),
                )),
                events,
                ..Default::default()
            };
            ctx.run_test_ui(input, |_| app.show_settings(&ctx))
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let key = |key, modifiers| {
            [true, false]
                .map(|pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .into()
        };
        draw(&mut app, vec![]);
        draw(&mut app, key(Key::F, Modifiers::COMMAND));
        let labels = draw(&mut app, vec![Event::Text("LaTtE".into())]);
        assert!(labels.iter().any(|label| label == "Latte"));
        assert!(!labels.iter().any(|label| label == text!("Язык")));
        draw(&mut app, key(Key::F, Modifiers::COMMAND));
        let labels = draw(&mut app, vec![Event::Text("SHA-256".into())]);
        assert!(labels
            .iter()
            .any(|label| label == text!("Проверять копии (SHA-256)")));
        assert!(!app.settings.verify_copies);
        let labels = draw(&mut app, key(Key::Escape, Modifiers::NONE));
        assert!(app.settings_window.open);
        assert!(app.settings_window.query.is_empty());
        assert!(labels.iter().any(|label| label == text!("Язык")));
        draw(&mut app, key(Key::Escape, Modifiers::NONE));
        assert!(!app.settings_window.open);
    }
}
