use super::{fields::Field, Location, Review, Row};
use crate::i18n::text;
use eframe::egui;

pub(super) enum Action {
    Wait,
    Adopt,
    Cancel,
}

impl Review {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        sources: &[Location],
        names: &[String],
    ) -> Action {
        self.poll(ui.ctx());
        let mut action = Action::Wait;
        let running = self.job.is_some();
        let selected = self.rows.iter().filter(|row| row.use_name).count();
        ui.strong(text!("Имена по содержанию PDF"));
        ui.small(text!("Локально читаем до трёх страниц каждого PDF. Сверьте распознанный текст с оригиналом. Другие файлы не меняются."));
        ui.small(text!(
            "Проверьте имена. Под аннотациями может оставаться скрытый текст."
        ));
        ui.horizontal_wrapped(|ui| {
            if running {
                ui.spinner();
            }
            ui.label(crate::tr_format!(
                "PDFs checked: {done}/{total} · selected: {selected}",
                done = self.rows.len(),
                total = self.total,
                selected = selected
            ));
            if running {
                if ui.button(text!("Остановить")).clicked() {
                    action = Action::Cancel;
                }
            } else if ui.button(text!("Назад к таблице")).clicked() {
                action = Action::Cancel;
            }
        });
        if self.failed {
            ui.colored_label(
                ui.visuals().error_fg_color,
                text!("Анализ PDF прерван. Предложения не применены."),
            );
        }
        ui.add_enabled_ui(!running && !self.failed, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Выбрать полные предложения")).clicked()
                {
                    for row in &mut self.rows {
                        row.use_name = row.result.as_ref().is_ok_and(|entry| entry.complete())
                            && sources[row.index].name() == names[row.index];
                    }
                }
                if ui.button(text!("Снять выбор PDF")).clicked() {
                    for row in &mut self.rows {
                        row.use_name = false;
                    }
                }
                if ui
                    .add_enabled(
                        selected != 0,
                        egui::Button::new(text!("Перенести в таблицу")),
                    )
                    .clicked()
                {
                    action = Action::Adopt;
                }
            });
        });
        ui.small(text!("Наведите на поле, чтобы увидеть исходную строку. Неполные предложения и правки в таблице выбирайте по одному."));
        let height = (ui.ctx().content_rect().height() - 410.).clamp(110., 330.);
        let line = ui
            .text_style_height(&egui::TextStyle::Body)
            .max(ui.spacing().interact_size.y);
        let row_height = (line + ui.spacing().item_spacing.y) * 3. + 5.;
        egui::ScrollArea::vertical()
            .id_salt("pdf-suggestions")
            .min_scrolled_height(height)
            .max_height(height)
            .show_rows(ui, row_height, self.rows.len(), |ui, range| {
                for index in range {
                    let row = &mut self.rows[index];
                    let source = sources[row.index].name();
                    ui.push_id(row.index, |ui| {
                        row.show(
                            ui,
                            !running && !self.failed,
                            &source,
                            &names[row.index],
                            row_height,
                        )
                    });
                }
            });
        if selected != self.rows.iter().filter(|row| row.use_name).count() {
            ui.ctx().request_repaint();
        }
        action
    }
}

impl Row {
    fn show(&mut self, ui: &mut egui::Ui, enabled: bool, source: &str, current: &str, height: f32) {
        let start = ui.cursor().min.y;
        ui.horizontal(|ui| {
            let can_pick = enabled && self.result.as_ref().is_ok_and(|value| value.name.is_some());
            ui.add_enabled(
                can_pick,
                egui::Checkbox::new(&mut self.use_name, text!("Взять имя")),
            );
            if current != source {
                ui.colored_label(ui.visuals().warn_fg_color, text!("Имя уже изменено"))
                    .on_hover_text(current.escape_debug().to_string());
            }
            ui.add(egui::Label::new(source.escape_debug().to_string()).truncate())
                .on_hover_text(source.escape_debug().to_string());
        });
        match &self.result {
            Err(error) => {
                ui.colored_label(ui.visuals().warn_fg_color, error.label());
            }
            Ok(entry) => {
                ui.horizontal(|ui| {
                    if entry.optical {
                        ui.strong("OCR");
                    }
                    if entry.clipped || entry.pages != entry.total {
                        ui.weak(crate::tr_format!(
                            "Partial: {done}/{pages}",
                            done = entry.pages,
                            pages = entry.total
                        ));
                    }
                    if entry.limited_language {
                        ui.weak(text!("Не все языки OCR доступны"));
                    }
                    let name = entry.name.as_deref().unwrap_or(text!("Нет нового имени"));
                    ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate())
                        .on_hover_text(name);
                });
                ui.horizontal(|ui| {
                    let width = (ui.available_width() / 3. - 8.).max(40.);
                    for (field, title) in entry.fields.all().into_iter().zip([
                        text!("Тип документа"),
                        text!("Дата документа"),
                        text!("Организация"),
                    ]) {
                        let (status, detail) = match field {
                            Field::Missing => (text!("Нет данных").to_owned(), None),
                            Field::Ambiguous => (text!("Несколько вариантов").to_owned(), None),
                            Field::Found(fact) => {
                                let page = crate::tr_format!("page {page}", page = fact.page);
                                (
                                    if fact.optical {
                                        format!("{page} · OCR")
                                    } else {
                                        page
                                    },
                                    Some(&fact.line),
                                )
                            }
                        };
                        let label = format!("{title} · {status}");
                        let response = ui.add_sized(
                            [width, ui.spacing().interact_size.y],
                            egui::Label::new(&label).truncate(),
                        );
                        response.on_hover_text(detail.unwrap_or(&label));
                    }
                });
            }
        }
        ui.add_space((height - (ui.cursor().min.y - start)).max(0.));
    }
}
