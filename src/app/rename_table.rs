mod csv;
mod import;
mod suggestions;

use super::file_dialog::{Mode, Picker};
use crate::{
    i18n::text,
    operations::TransferError,
    vfs::{BatchRenamePreview, Location},
};
use eframe::egui;
use std::sync::Arc;

type Preview = Option<Result<BatchRenamePreview, TransferError>>;

#[derive(Default)]
pub(super) struct Table {
    visible: bool,
    names: Vec<String>,
    path: String,
    header: bool,
    picker: Option<Picker>,
    import: Option<import::Work>,
    notice: Option<Result<String, String>>,
    generation: u64,
    suggestions: Option<Box<suggestions::Review>>,
    pdf_origins: suggestions::Validation,
}

pub(super) enum Response {
    Rules,
    Table,
    Check,
}

impl Table {
    fn cell_id(generation: u64, index: usize) -> egui::Id {
        // Clearing the import notice changes the surrounding UI's automatic
        // IDs. Keep this field focused until a different set of names loads.
        egui::Id::unique(("batch-rename-cell", generation, index))
    }

    pub(super) fn proposals(&self) -> Option<Vec<String>> {
        self.visible.then(|| self.names.clone())
    }

    fn reset(&mut self, sources: &[Location], preview: Option<&BatchRenamePreview>) {
        self.pdf_origins = Default::default();
        self.names = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                preview
                    .and_then(|plan| plan.rows.get(index))
                    .and_then(|row| row.name.clone())
                    .unwrap_or_else(|| source.name())
            })
            .collect();
        self.generation = self.generation.wrapping_add(1);
        self.notice = None;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        sources: &Arc<[Location]>,
        checking: bool,
        preview: &mut Preview,
    ) -> Response {
        self.poll_import();
        if self.suggestions.is_some() {
            self.review_pdf_names(ui, sources);
            return Response::Table;
        }
        let busy = checking || self.import.is_some() || self.picker.is_some();
        let was_visible = self.visible;
        let mut seed = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.visible, false, text!("По шаблону"));
                ui.selectable_value(&mut self.visible, true, text!("Таблица имён"));
                if was_visible
                    && self.visible
                    && sources.iter().any(suggestions::local_pdf)
                    && ui.button(text!("Предложить имена PDF…")).clicked()
                {
                    self.suggestions = Some(Box::new(suggestions::Review::start(
                        ui.ctx(),
                        sources.clone(),
                    )));
                    self.notice = None;
                    *preview = None;
                    ui.ctx().request_repaint();
                }
                if !was_visible
                    && matches!(preview, Some(Ok(_)))
                    && ui.button(text!("Править результат в таблице")).clicked()
                {
                    self.visible = true;
                    seed = true;
                }
            });
        });
        if self.suggestions.is_some() {
            return Response::Table;
        }
        if was_visible != self.visible {
            if self.visible && (self.names.is_empty() || seed) {
                self.reset(
                    sources,
                    if seed {
                        preview.as_ref().and_then(|p| p.as_ref().ok())
                    } else {
                        None
                    },
                );
            }
            *preview = None;
        }
        if !self.visible {
            return Response::Rules;
        }
        ui.small(text!(
            "CSV в UTF-8. Текущее и новое имя через запятую. Имена с запятыми заключите в кавычки."
        ));
        let mut check = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label(text!("Файл CSV"));
                let field = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.path)
                            .desired_width((ui.available_width() - 220.).max(95.))
                            .hint_text(text!("Локальный путь"))
                            .char_limit(4097),
                    )
                    .labelled_by(label.id);
                if !was_visible {
                    field.request_focus();
                }
                if field.changed() {
                    *preview = None;
                    self.notice = None;
                }
                if ui.button(text!("Выбрать CSV…")).clicked() {
                    *preview = None;
                    self.notice = None;
                    match Picker::open(Mode::Open, ui.ctx()) {
                        Ok(picker) => self.picker = Some(picker),
                        Err(error) => self.notice = Some(Err(error)),
                    }
                }
                if ui
                    .add_enabled(
                        !self.path.is_empty(),
                        egui::Button::new(text!("Импорт CSV")),
                    )
                    .clicked()
                {
                    *preview = None;
                    self.start_import(ui.ctx(), sources);
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut self.header, text!("Первая строка — заголовок"))
                    .changed()
                {
                    *preview = None;
                    self.notice = None;
                }
                if ui.button(text!("Сбросить имена")).clicked() {
                    self.reset(sources, None);
                    *preview = None;
                }
            });
        });
        if self.import.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(text!("Читаем CSV…"));
                if ui.button(text!("Остановить")).clicked() {
                    self.import = None;
                }
            });
        }
        if let Some(message) = &self.notice {
            match message {
                Ok(info) => {
                    ui.weak(info);
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            }
        }
        ui.add_enabled_ui(
            !busy && self.picker.is_none() && self.import.is_none(),
            |ui| {
                self.rows(ui, sources, preview);
                ui.horizontal_wrapped(|ui| {
                    check = ui.button(text!("Проверить имена")).clicked();
                    if checking {
                        ui.spinner();
                        ui.label(text!("Проверка новых имён…"));
                    }
                    if let Some(Ok(plan)) = preview {
                        ui.strong(crate::tr_format!(
                            "{changes} changed names · {conflicts} conflicts",
                            changes = plan.changes,
                            conflicts = plan.conflicts
                        ));
                    }
                });
            },
        );
        if let Some(Err(error)) = preview {
            ui.colored_label(ui.visuals().error_fg_color, crate::i18n::file_error(error));
        }
        if check {
            Response::Check
        } else {
            Response::Table
        }
    }

    fn rows(&mut self, ui: &mut egui::Ui, sources: &[Location], preview: &mut Preview) {
        let height = (ui.ctx().content_rect().height() - 360.).clamp(72., 325.);
        let h = ui.spacing().interact_size.y.max(25.);
        let width = (ui.available_width() - ui.spacing().item_spacing.x * 2. - 16.).max(180.);
        let widths = [width * 0.31, width * 0.42, width * 0.27];
        ui.horizontal(|ui| {
            for (w, name) in widths.into_iter().zip([
                text!("Текущее имя"),
                text!("Новое имя"),
                text!("Проверка"),
            ]) {
                ui.add_sized(
                    [w, h],
                    egui::Label::new(egui::RichText::new(name).strong()).truncate(),
                );
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("rename-table")
            .max_height(height)
            .show_rows(ui, h, sources.len(), |ui, range| {
                for index in range {
                    ui.push_id((self.generation, index), |ui| {
                        ui.horizontal(|ui| {
                            let old = sources[index].name();
                            let label = ui
                                .add_sized(
                                    [widths[0], h],
                                    egui::Label::new(old.escape_debug().to_string()).truncate(),
                                )
                                .on_hover_text(old.escape_debug().to_string());
                            let value = &mut self.names[index];
                            let field = ui
                                .add_sized(
                                    [widths[1], h],
                                    egui::TextEdit::singleline(value)
                                        .id(Self::cell_id(self.generation, index))
                                        .char_limit(4097)
                                        .clip_text(true),
                                )
                                .labelled_by(label.id);
                            if field.changed() {
                                *preview = None;
                                self.notice = None;
                            }
                            field.on_hover_text(value.escape_debug().to_string());
                            let row = preview
                                .as_ref()
                                .and_then(|plan| plan.as_ref().ok())
                                .and_then(|plan| plan.rows.get(index));
                            let (status, color) =
                                if let Some(error) = row.and_then(|row| row.problem.as_ref()) {
                                    (crate::i18n::file_error(error), ui.visuals().error_fg_color)
                                } else if *value == old {
                                    (
                                        text!("Без изменений").to_owned(),
                                        ui.visuals().weak_text_color(),
                                    )
                                } else if row.is_some() {
                                    (text!("Проверено").to_owned(), ui.visuals().text_color())
                                } else {
                                    (
                                        text!("Нужна проверка").to_owned(),
                                        ui.visuals().weak_text_color(),
                                    )
                                };
                            ui.add_sized(
                                [widths[2], h],
                                egui::Label::new(egui::RichText::new(&status).color(color))
                                    .truncate(),
                            )
                            .on_hover_text(status);
                        });
                    });
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt as _;

    #[test]
    fn editing_after_csv_import_keeps_focus_when_the_notice_disappears() {
        let ctx = egui::Context::default();
        let sources: Arc<[Location]> = Arc::from([
            Location::Local("/input/a".into()),
            Location::Local("/input/b".into()),
        ]);
        let mut table = Table {
            visible: true,
            names: vec![String::new(), "other".into()],
            notice: Some(Ok("Imported".into())),
            generation: 1,
            ..Default::default()
        };
        let id = Table::cell_id(table.generation, 0);
        let draw = |table: &mut Table, events| {
            let _ = ctx.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    table.show(ui, &sources, false, &mut None);
                },
            );
        };
        draw(&mut table, vec![]);
        ctx.memory_mut(|m| m.request_focus(id));
        draw(&mut table, vec![egui::Event::Text("ручное".into())]);
        assert!(table.notice.is_none());
        draw(&mut table, vec![egui::Event::Text(", имя.txt".into())]);
        assert!(ctx.memory(|m| m.has_focus(id)));
        assert_eq!(table.names, ["ручное, имя.txt", "other"]);
        table.reset(&sources, None);
        assert_ne!(id, Table::cell_id(table.generation, 0));
    }
}
