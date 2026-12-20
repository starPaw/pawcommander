use super::actions::{Action, ColumnNavigation};
use super::footer::human_size;
use super::tabs::Tab;
use crate::drag_drop::{DragFiles, DropTargets};
use crate::fs_ops::TransferKind;
use crate::icons;
use crate::list_columns::{Column, ColumnLayout};
use crate::theme::{paint_focus, Palette};
use crate::thumbnails::Thumbnails;
use crate::vfs::FileEntry;
use eframe::egui;
use eframe::egui::{Color32, FontId, Sense, Stroke, Vec2};

mod disclosure;
#[cfg(test)]
mod tests;

pub(super) const COMPACT_FILE_ROW_HEIGHT: f32 = 24.0;
const ICON_SLOT: f32 = 40.0;

// ScrollArea::show_rows adds the spacing between rows itself.
pub(super) fn file_row_height(grid: bool, compact: bool) -> f32 {
    if compact {
        COMPACT_FILE_ROW_HEIGHT
    } else if grid {
        98.0
    } else {
        36.0
    }
}

pub(super) struct EntryOptions<'a> {
    pub(super) columns: Option<&'a ColumnLayout>,
    pub(super) thumbnails: Option<&'a mut Thumbnails>,
    pub(super) pane: usize,
    pub(super) split: bool,
    pub(super) grid: bool,
    pub(super) folder_columns: bool,
    pub(super) compact: bool,
    pub(super) idle: bool,
    pub(super) zed_available: bool,
}

pub(super) fn paint_entry_icon(
    ui: &egui::Ui,
    entry: &FileEntry,
    icon_rect: egui::Rect,
    thumbnails: Option<&mut Thumbnails>,
    thumbnail_rect: Option<egui::Rect>,
    colors: Palette,
) {
    let application = entry.is_application();
    let image_rect = if application {
        Some(icon_rect)
    } else {
        thumbnail_rect
    };
    if let (Some(thumbnails), Some(rect)) = (thumbnails, image_rect)
        && !ui.is_sizing_pass()
        && ui.is_rect_visible(rect)
        && thumbnails.paint(ui, entry, rect)
    {
        return;
    }
    let icon = icons::file_icon(&entry.name, entry.is_dir && !application);
    icons::paint(ui, icon_rect, icon, icons::tint(icon, colors));
}

pub(super) fn entry_widget(
    ui: &mut egui::Ui,
    tab: &mut Tab,
    position: usize,
    visible: &[usize],
    options: EntryOptions<'_>,
    actions: &mut Vec<Action>,
    drop_targets: &mut DropTargets,
) {
    let index = visible[position];
    let colors = Palette::from_ctx(ui.ctx());
    let EntryOptions {
        columns,
        thumbnails,
        pane,
        split,
        grid,
        folder_columns,
        compact,
        idle,
        zed_available,
    } = options;
    let entry = &tab.entries[index];
    let is_dir = entry.is_dir;
    let application = entry.is_application();
    let path = entry.path.clone();
    #[cfg(target_os = "macos")]
    let log_available = !is_dir && !entry.is_symlink && !path.is_archive();
    #[cfg(target_os = "macos")]
    let history_available = !is_dir && !entry.is_symlink && path.local().is_some();
    #[cfg(target_os = "macos")]
    let git_status = tab.git_snapshot().and_then(|git| git.entry(&path));
    #[cfg(target_os = "macos")]
    let git_label = git_status.map(|status| status.label());
    #[cfg(not(target_os = "macos"))]
    let git_label: Option<&str> = None;
    let archive_member = path.is_archive();
    let selected = tab.selected.contains(&path);
    let list_width = columns.map_or_else(|| ui.available_width(), |columns| columns.width);
    let width = if grid { 100.0 } else { list_width };
    let size = Vec2::new(width, file_row_height(grid, compact));
    let (_, rect) = ui.allocate_space(size);
    let sense = if archive_member {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let response = ui.interact(rect, tab.entry_id(&path), sense);
    tab.rendered_rows.insert(response.id, path.clone());
    if entry.is_dir {
        drop_targets.add(
            ui,
            rect,
            pane,
            &path,
            !tab.blocking_load() && tab.error.is_none(),
        );
    }
    if response.has_focus() && (response.gained_focus() || tab.cursor.as_ref() != Some(&path)) {
        tab.cursor = Some(path.clone());
        actions.push(Action::Focus(pane));
    }
    if !grid && position.is_multiple_of(2) {
        ui.painter()
            .rect_filled(rect, 6, colors.bg.lerp_to_gamma(colors.raised, 0.22));
    }
    if selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            5,
            if selected {
                colors.selection
            } else {
                colors.raised
            },
        );
    }
    if selected {
        ui.painter().rect_stroke(
            rect,
            6,
            Stroke::new(1.0, colors.mauve.gamma_multiply(0.55)),
            egui::StrokeKind::Inside,
        );
    }
    let show_checkbox = !grid && columns.is_none_or(|layout| layout.show_selection_checkboxes);
    let checkbox_gutter = if show_checkbox { 24.0 } else { 0.0 };
    let check_rect =
        egui::Rect::from_center_size(rect.left_center() + Vec2::new(15.0, 0.0), Vec2::splat(14.0));
    if show_checkbox {
        ui.painter().rect(
            check_rect,
            3,
            if selected {
                colors.mauve
            } else {
                Color32::TRANSPARENT
            },
            Stroke::new(1.0, if selected { colors.mauve } else { colors.muted }),
            egui::StrokeKind::Inside,
        );
        if selected {
            ui.painter().add(egui::Shape::line(
                vec![
                    check_rect.min + Vec2::new(3.0, 7.0),
                    check_rect.min + Vec2::new(6.0, 10.0),
                    check_rect.min + Vec2::new(11.0, 4.0),
                ],
                Stroke::new(1.6, colors.surface),
            ));
        }
    }
    let mut gutter = checkbox_gutter;
    let mut icon_slot = ICON_SLOT;
    let mut note = None;
    if !grid && !folder_columns && !archive_member {
        let depth = tab.inline_depth(index);
        let name_width = columns
            .and_then(|layout| layout.cells(rect).next())
            .map_or(width, |(_, name)| name.width());
        (gutter, icon_slot) = disclosure::spacing(name_width, checkbox_gutter, depth);
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_level(depth));
        if let Some(status) = tab.inline_status(index) {
            note = disclosure::note(&status, colors);
            let enabled = tab.has_complete_listing && !tab.blocking_load();
            if disclosure::show(ui, &response, gutter, &entry.name, status, colors, enabled) {
                actions.push(Action::ToggleFolder(pane, tab.id, path.clone()));
            }
        }
    }
    let icon_rect = if compact || icon_slot < ICON_SLOT {
        let left = if grid { 11.0 } else { icon_slot / 2.0 + gutter };
        egui::Rect::from_center_size(rect.left_center() + Vec2::new(left, 0.0), Vec2::splat(16.0))
    } else if grid {
        egui::Rect::from_center_size(rect.center_top() + Vec2::new(0.0, 30.0), Vec2::splat(37.0))
    } else {
        egui::Rect::from_min_size(rect.min + Vec2::new(8.0 + gutter, 6.0), Vec2::splat(24.0))
    };
    let thumbnail_rect = grid.then(|| {
        if compact {
            icon_rect
        } else {
            egui::Rect::from_center_size(icon_rect.center(), Vec2::new(74.0, 46.0))
        }
    });
    paint_entry_icon(ui, entry, icon_rect, thumbnails, thumbnail_rect, colors);
    #[cfg(target_os = "macos")]
    let link_problem = entry
        .metadata
        .link_status
        .and_then(crate::i18n::link_problem);
    if entry.is_symlink {
        ui.painter().text(
            icon_rect.right_bottom(),
            egui::Align2::RIGHT_BOTTOM,
            "↗",
            FontId::proportional(12.0),
            colors.ink,
        );
    }
    #[cfg(target_os = "macos")]
    if link_problem.is_some() {
        ui.painter().circle_filled(
            icon_rect.right_top() + Vec2::new(-2.0, 2.0),
            3.0,
            colors.error,
        );
    }
    #[cfg(target_os = "macos")]
    if let Some(status) = git_status {
        let center = if grid && compact {
            rect.right_center() - Vec2::new(9.0, 0.0)
        } else if grid {
            rect.right_top() + Vec2::new(-10.0, 10.0)
        } else {
            icon_rect.right_top() + Vec2::new(-2.0, 3.0)
        };
        status.paint(ui, center, colors);
    }
    let name_color = colors.ink;
    if grid && compact {
        let clip = egui::Rect::from_min_max(
            rect.left_top() + Vec2::new(23.0, 0.0),
            rect.right_bottom() - Vec2::new(if git_label.is_some() { 17.0 } else { 3.0 }, 0.0),
        );
        ui.painter().with_clip_rect(clip).text(
            clip.left_center(),
            egui::Align2::LEFT_CENTER,
            &entry.name,
            FontId::proportional(12.0),
            name_color,
        );
    } else if grid {
        let galley = ui.painter().layout(
            entry.name.clone(),
            FontId::proportional(12.0),
            name_color,
            93.0,
        );
        let clip =
            egui::Rect::from_min_size(rect.min + Vec2::new(3.0, 55.0), Vec2::new(94.0, 36.0));
        ui.painter().with_clip_rect(clip).galley(
            egui::pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 55.0),
            galley,
            name_color,
        );
    } else if folder_columns {
        let browsable = is_dir && !application;
        let end_padding = if browsable { 19.0 } else { 4.0 };
        let clip = egui::Rect::from_min_max(
            rect.left_top() + Vec2::new(57.0, 0.0),
            rect.right_bottom() - Vec2::new(end_padding, 0.0),
        );
        if clip.is_positive() {
            ui.painter().with_clip_rect(clip).text(
                clip.left_center(),
                egui::Align2::LEFT_CENTER,
                &entry.name,
                FontId::proportional(13.0),
                name_color,
            );
        }
        if browsable && rect.width() >= 78.0 {
            ui.painter().text(
                rect.right_center() - Vec2::new(5.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                "›",
                FontId::proportional(15.0),
                colors.muted,
            );
        }
    } else {
        let fallback;
        let columns = if let Some(columns) = columns {
            columns
        } else {
            fallback = ColumnLayout::responsive(rect.width());
            &fallback
        };
        for (column, cell) in columns.cells(rect) {
            if !ui.is_rect_visible(cell) {
                continue;
            }
            let (padding, align, size, color, value) = match column {
                Column::Name => (
                    icon_slot + gutter,
                    egui::Align2::LEFT_CENTER,
                    14.0,
                    name_color,
                    std::borrow::Cow::Borrowed(entry.name.as_str()),
                ),
                Column::Size if !entry.is_dir => (
                    5.0,
                    egui::Align2::RIGHT_CENTER,
                    11.0,
                    colors.muted,
                    human_size(entry.size).into(),
                ),
                _ => (
                    5.0,
                    egui::Align2::RIGHT_CENTER,
                    11.0,
                    colors.muted,
                    column.metadata(entry).unwrap_or("—".into()),
                ),
            };
            let origin = if align == egui::Align2::LEFT_CENTER {
                cell.left_center() + Vec2::new(padding, 0.0)
            } else {
                cell.right_center() - Vec2::new(padding, 0.0)
            };
            let painter = ui.painter().with_clip_rect(cell);
            let label = painter.text(origin, align, value, FontId::proportional(size), color);
            if column == Column::Name
                && let Some((text, tint)) = note
            {
                painter.text(
                    label.right_center() + Vec2::new(8.0, 0.0),
                    align,
                    text,
                    FontId::proportional(11.0),
                    tint,
                );
            }
        }
    }
    paint_focus(ui, &response, 5);
    if idle && !archive_member && response.drag_started_by(egui::PointerButton::Primary) {
        let icon = icons::file_icon(&entry.name, entry.is_dir);
        let paths = tab.drag_paths(index, visible);
        #[cfg(target_os = "macos")]
        let promise_kinds = if tab.path.remote() {
            use crate::native_drag::PromiseKind;
            // drag_paths keeps visible order but omits descendants of dragged folders.
            let mut remaining = paths.iter().peekable();
            visible
                .iter()
                .map(|&i| &tab.entries[i])
                .filter(|entry| remaining.next_if_eq(&&entry.path).is_some())
                .map(|entry| {
                    (!entry.is_symlink).then_some(if entry.is_dir {
                        PromiseKind::Directory
                    } else {
                        PromiseKind::File
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        egui::DragAndDrop::set_payload(
            ui.ctx(),
            DragFiles {
                paths,
                icon,
                #[cfg(target_os = "macos")]
                promise_kinds,
            },
        );
        actions.push(Action::Focus(pane));
    }
    let on_checkbox = show_checkbox
        && response
            .interact_pointer_pos()
            .is_some_and(|p| check_rect.expand(4.0).contains(p));
    if response.clicked() && ui.memory(|memory| memory.allows_interaction(ui.layer_id())) {
        let pointer = response.clicked_by(egui::PointerButton::Primary);
        let modifiers = if pointer {
            ui.input(|input| {
                // A modifier can be released later in the same frame as the click.
                let mut modifiers = input
                    .events
                    .iter()
                    .rev()
                    .find_map(|event| match event {
                        egui::Event::PointerButton {
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers,
                            ..
                        } => Some(*modifiers),
                        _ => None,
                    })
                    .unwrap_or(input.modifiers);
                modifiers.command |= on_checkbox;
                modifiers
            })
        } else {
            egui::Modifiers::COMMAND
        };
        tab.choose(index, visible, modifiers);
        if !pointer {
            response.request_focus();
        }
        actions.push(Action::Focus(pane));
    }
    if response.secondary_clicked() {
        tab.column_reveal = None;
        if !selected {
            tab.selected.clear();
            tab.selected.insert(path.clone());
            tab.anchor = Some(path.clone());
        }
        actions.push(Action::Focus(pane));
    }
    let open = || {
        if folder_columns {
            tab.column_action(pane, ColumnNavigation::Open(path.clone()))
        } else {
            Action::Open(pane, path.clone())
        }
    };
    if response.double_clicked() && !on_checkbox {
        actions.push(open());
    }
    response.widget_info(|| {
        let entry = &tab.entries[index];
        let kind = if entry.is_symlink {
            crate::i18n::text!("Символическая ссылка")
        } else if application {
            crate::i18n::text!("Приложение")
        } else if entry.is_dir {
            crate::i18n::text!("Папка")
        } else {
            crate::i18n::text!("Файл")
        };
        let mut label = format!("{}, {kind}", entry.name);
        if let Some(status) = git_label {
            label.push_str(", ");
            label.push_str(status);
        }
        #[cfg(target_os = "macos")]
        if let Some(problem) = link_problem {
            label.push_str(", ");
            label.push_str(problem);
        }
        egui::WidgetInfo::selected(
            egui::Role::CheckBox,
            ui.is_enabled(),
            tab.selected.contains(&path),
            label,
        )
    });
    let tooltip = if let Some(status) = git_label {
        format!("{}\n{status}", path.display())
    } else {
        path.display()
    };
    #[cfg(target_os = "macos")]
    let tooltip = match link_problem {
        Some(problem) => format!("{tooltip}\n{problem}"),
        None => tooltip,
    };
    #[cfg(target_os = "macos")]
    let row_focus = response.id;
    response
        .on_hover_text(tooltip)
        .context_menu(|ui| {
            if (!archive_member || is_dir) && ui.button(crate::i18n::text!("Открыть")).clicked() {
                actions.push(open());
                ui.close();
            }
            if application && ui.button(crate::i18n::text!("Показать содержимое пакета")).clicked() {
                actions.push(if folder_columns {
                    tab.column_action(pane, ColumnNavigation::Browse(path.clone()))
                } else {
                    Action::Navigate(pane, path.clone())
                });
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if (archive_member || (!is_dir && path.local().is_some_and(crate::search::archives::supported)))
                && ui.button(crate::i18n::text!("Поиск в архивах")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::SearchArchives);
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if !is_dir && path.local().is_some_and(crate::vfs::image_exports::supported)
                && ui.button(crate::i18n::text!("Конвертация изображений")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::ExportImages);
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if !is_dir && path.local().is_some_and(crate::vfs::image_exports::supported)
                && ui.button(crate::i18n::text!("Копии без метаданных")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::PrivateImages);
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if !is_dir && path.local().is_some_and(crate::vfs::image_exports::supported)
                && ui.button(crate::i18n::text!("Сравнить изображения")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::CompareImages);
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if !is_dir && path.local().is_some_and(crate::vfs::image_exports::supported)
                && ui.button(crate::i18n::text!("Похожие фотографии")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::SimilarImages);
                ui.close();
            }
            let local_archive = !is_dir
                && tab.selected.len() == 1
                && tab.selected.contains(&path)
                && path.local().and_then(crate::archive::Format::from_path).is_some();
            if (archive_member || local_archive)
                && ui.add_enabled(idle, egui::Button::new(crate::i18n::text!("Проверить архив…"))).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::VerifyArchive);
                ui.close();
            }
            if archive_member {
                if ui.add_enabled(idle && !tab.selected.is_empty(), egui::Button::new(crate::i18n::text!("Распаковать…"))).clicked() {
                    actions.push(Action::Focus(pane));
                    actions.push(Action::ExtractArchive);
                    ui.close();
                }
                for (label, action, enabled) in [
                    (crate::i18n::text!("Переименовать…"), Action::Rename, tab.selected.len() == 1),
                    (crate::i18n::text!("Удалить из архива…"), Action::RemoveFromArchive, !tab.selected.is_empty()),
                    (crate::i18n::text!("Добавить из соседней панели…"), Action::AddToArchive, split),
                ] {
                    if ui.add_enabled(idle && enabled, egui::Button::new(label)).clicked() {
                        actions.push(Action::Focus(pane));
                        actions.push(action);
                        ui.close();
                    }
                }
                if ui.button(crate::i18n::text!("Копировать путь")).clicked() {
                    actions.push(Action::Focus(pane));
                    actions.push(Action::CopyPath);
                    ui.close();
                }
                return;
            }
            #[cfg(target_os = "macos")]
            if history_available && ui.button(crate::shortcuts::Command::GitFileHistory.label()).clicked() {
                actions.push(Action::GitFileHistory(pane, path.clone(), row_focus));
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if log_available && ui.button(crate::shortcuts::Command::FollowLog.label()).clicked() {
                actions.push(Action::FollowLog(pane, path.clone(), row_focus));
                ui.close();
            }
            if !is_dir && ui.add_enabled(zed_available, egui::Button::new(crate::i18n::text!("Открыть в Zed")))
                .on_disabled_hover_text(crate::i18n::text!("Zed не найден. Установите редактор и выберите Настройки → Инструменты → Проверить снова."))
                .clicked() {
                actions.push(Action::OpenInZed(pane, path.clone()));
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if !is_dir
                && let Some(path) = path.local()
                && ui.button(crate::i18n::text!("Предпросмотр с расширением…")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::PreviewWithExtension(path.to_owned(), row_focus));
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if !is_dir && ui.button(crate::i18n::text!("Открыть во внешнем редакторе")).clicked() {
                actions.push(Action::Focus(pane));
                actions.push(Action::OpenExternalEditor(path.clone()));
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if path.local().is_some()
                && ui.add_enabled(idle && !tab.selected.is_empty(), egui::Button::new(crate::i18n::text!("Поделиться или AirDrop…"))).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::Shortcut(crate::shortcuts::Command::ShareItems));
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if path.local().is_some_and(crate::preview::pdf_builder::supported)
                && ui.add_enabled(idle && !tab.selected.is_empty(), egui::Button::new(crate::i18n::text!("Конструктор PDF"))).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::Shortcut(crate::shortcuts::Command::BuildPdf));
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if path.local().is_some()
                && ui.button(crate::i18n::text!("Пользовательские действия…")).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::CustomActions);
                ui.close();
            }
            if let Some(count) = tab.selected_file_count(visible) {
                if ui.add_enabled(idle, egui::Button::new(crate::i18n::text!("Создать манифест SHA-256…"))).clicked() {
                    actions.push(Action::Focus(pane));
                    actions.push(Action::CreateChecksumManifest);
                    ui.close();
                }
                if count == 1
                    && tab.selected.contains(&path)
                    && crate::vfs::looks_like_checksum_manifest(path.path())
                    && ui.add_enabled(idle, egui::Button::new(crate::i18n::text!("Проверить манифест SHA-256"))).clicked()
                {
                    actions.push(Action::Focus(pane));
                    actions.push(Action::VerifyChecksumManifest);
                    ui.close();
                }
            }
            ui.separator();
            if split {
            ui.menu_button(crate::i18n::text!("В соседнюю панель"), |ui| {
                for (label, kind) in [(crate::i18n::text!("Копировать"), TransferKind::Copy), (crate::i18n::text!("Переместить"), TransferKind::Move)] {
                    if ui.add_enabled(idle, egui::Button::new(label)).clicked() {
                        actions.push(Action::Focus(pane));
                        actions.push(Action::Transfer(kind));
                        ui.close();
                    }
                }
            });
            }
            #[cfg(target_os = "macos")]
            if path.local().is_some()
                && ui.add_enabled(idle, egui::Button::new(crate::i18n::text!("Создать ссылку…"))).clicked()
            {
                actions.push(Action::Focus(pane));
                actions.push(Action::CreateLink);
                ui.close();
            }
            #[cfg(target_os = "macos")]
            if path.local().is_some() && ui.button(crate::i18n::text!("Теги Finder…")).clicked() {
                actions.push(Action::Focus(pane));
                actions.push(Action::FinderTags(path.clone()));
                ui.close();
            }
            for (label, action, enabled) in [
                #[cfg(target_os = "macos")]
                (crate::i18n::text!("Добавить на полку"), Action::Shortcut(crate::shortcuts::Command::AddToShelf), idle && !tab.selected.is_empty()),
                (crate::i18n::text!("Копировать"), Action::Copy(false), true),
                (crate::i18n::text!("Вырезать"), Action::Copy(true), true),
                (crate::i18n::text!("Вставить"), Action::Paste(false), idle),
                #[cfg(target_os = "macos")]
                (crate::i18n::text!("Вставить как файл"), Action::PasteAsFile(None), idle && !tab.path.is_archive()),
                (
                    crate::i18n::text!("Переименовать…"),
                    Action::Rename,
                    idle && !tab.selected.is_empty(),
                ),
                (
                    crate::i18n::text!("Создать архив…"),
                    Action::CreateArchive,
                    !tab.selected.is_empty(),
                ),
                (
                    if path.remote() {
                        crate::i18n::text!("Удалить навсегда…")
                    } else {
                        crate::i18n::text!("В корзину…")
                    },
                    Action::Trash,
                    idle,
                ),
            ]
            .into_iter()
            .chain((!path.remote() || cfg!(target_os = "macos")).then(|| {
                (
                    crate::i18n::text!("Свойства…"),
                    Action::Properties,
                    crate::properties::Properties::available(tab.selected.iter()),
                )
            }))
            .chain(path.remote().then(|| {
                (
                    crate::i18n::text!("Изменить права доступа…"),
                    Action::ChangePermissions,
                    idle && !tab.selected.is_empty(),
                )
            }))
            .chain([
                (crate::i18n::text!("Копировать путь"), Action::CopyPath, true),
                (crate::i18n::text!("Показать в системе"), Action::Reveal, !path.remote()),
            ]) {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    actions.push(Action::Focus(pane));
                    actions.push(action);
                    ui.close();
                }
            }
        });
}
