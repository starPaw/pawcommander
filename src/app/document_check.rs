use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    i18n::{key, text},
    shortcuts::Command,
    vfs::{
        document_check::{self, Library, Report, Row, Status, Template},
        Location,
    },
};
use eframe::egui;

#[derive(Clone, Copy)]
enum Next {
    Close,
    Select(Option<usize>),
    Delete(usize),
}
#[derive(Clone, Copy)]
enum Action {
    Navigate(Next),
    Save,
    Check,
    Edit,
    Stop,
    Confirm,
    Cancel,
}

pub(super) struct Dialog {
    folder: Location,
    library: Library,
    index: Option<usize>,
    draft: Template,
    focus: bool,
    pending: Option<Next>,
    saved: bool,
    phase: Phase<Report>,
    filter: Option<Status>,
}

fn clip(ui: &mut egui::Ui, value: String) {
    ui.add(egui::Label::new(&value).truncate())
        .on_hover_text(value);
}

fn details(ui: &mut egui::Ui, row: &Row) {
    let label = if row.title.is_empty() {
        row.pattern.clone()
    } else {
        format!("{} · {}", row.title, row.pattern)
    };
    let title = format!("{} · {} · {}", row.line, row.status.label(), label);
    let color = match row.status {
        Status::Present => ui.visuals().text_color(),
        Status::Missing | Status::Ambiguous => ui.visuals().warn_fg_color,
        Status::Unavailable => ui.visuals().error_fg_color,
    };
    ui.add(egui::Label::new(egui::RichText::new(&title).color(color).strong()).truncate())
        .on_hover_text(title);
    if !row.names.is_empty() {
        let mut files = row.names.join(" · ");
        if row.count > row.names.len() {
            files.push_str(&format!(" · +{}", row.count - row.names.len()));
        }
        clip(ui, files);
    }
    if let Some(reason) = row.reason() {
        ui.small(reason);
    }
}

impl Dialog {
    fn new(folder: Location, library: Library) -> Self {
        let index = library.selected();
        let draft = index
            .map(|id| library.items()[id].clone())
            .unwrap_or_default();
        Self {
            folder,
            library,
            index,
            draft,
            focus: index.is_none(),
            pending: None,
            saved: false,
            phase: Phase::Ready,
            filter: None,
        }
    }

    fn changed(&self) -> bool {
        if let Some(index) = self.index {
            self.draft != self.library.items()[index]
        } else {
            !self.draft.name.is_empty() || !self.draft.rules.is_empty()
        }
    }

    fn select(&mut self, index: Option<usize>) {
        self.index = index;
        self.draft = index
            .map(|id| self.library.items()[id].clone())
            .unwrap_or_default();
        self.saved = false;
        self.focus = index.is_none();
        self.phase = Phase::Ready;
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    fn editor(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if !self.library.items().is_empty() {
                let selected = self.index.map_or(text!("Новый шаблон"), |id| {
                    self.library.items()[id].name.as_str()
                });
                egui::ComboBox::from_id_salt("document-template-choice")
                    .selected_text(selected)
                    .width((ui.available_width() * 0.43).max(125.0))
                    .truncate()
                    .show_ui(ui, |ui| {
                        for (id, item) in self.library.items().iter().enumerate() {
                            if ui
                                .selectable_label(Some(id) == self.index, &item.name)
                                .clicked()
                                && Some(id) != self.index
                            {
                                action = Some(Action::Navigate(Next::Select(Some(id))));
                            }
                        }
                    });
            }
            if ui.button(text!("Новый шаблон")).clicked() {
                action = Some(Action::Navigate(Next::Select(None)));
            }
            if let Some(index) = self.index
                && ui.button(text!("Удалить шаблон")).clicked()
            {
                action = Some(Action::Navigate(Next::Delete(index)));
            }
        });
        ui.label(text!("Название шаблона"));
        let name = ui.add(
            egui::TextEdit::singleline(&mut self.draft.name)
                .char_limit(document_check::MAX_NAME + 1)
                .desired_width(ui.available_width()),
        );
        if self.focus {
            name.request_focus();
            self.focus = false;
        }
        ui.label(text!(
            "Одно требование на строку. Подпись перед | необязательна."
        ));
        ui.small(text!("Например «Счёт | invoices/*.pdf» или «ID-?.jpg». Знаки * и ? работают только в имени файла."));
        let scroll_height = (ui.ctx().content_rect().height() * 0.23).clamp(72.0, 195.0);
        let edit = egui::ScrollArea::vertical()
            .id_salt("document-check-lines")
            .min_scrolled_height(scroll_height)
            .max_height(scroll_height)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.draft.rules)
                        .desired_rows(5)
                        .desired_width(ui.available_width())
                        .char_limit(document_check::MAX_BYTES + 1),
                )
            });
        if name.lost_focus() && ui.input(|state| state.key_pressed(egui::Key::Enter)) {
            edit.inner.request_focus();
        }
        if name.changed() || edit.inner.changed() {
            self.saved = false;
            self.phase = Phase::Ready;
        }
        let valid = self.draft.validate_rules();
        let save = self.library.validate(self.index, &self.draft);
        let problem = if !self.draft.rules.is_empty() && valid.is_err() {
            valid.err()
        } else if !self.draft.name.is_empty() && !self.draft.rules.is_empty() {
            save.err()
        } else {
            None
        };
        if let Some(problem) = problem {
            ui.colored_label(ui.visuals().warn_fg_color, problem.message());
        } else if self.saved {
            ui.label(text!("Шаблон сохранён"));
        }
        if let Phase::Failed(error) = &self.phase {
            ui.colored_label(
                ui.visuals().error_fg_color,
                error.message(Command::DocumentCheck.label()),
            );
        } else if matches!(self.phase, Phase::Stopped) {
            ui.label(text!("Проверка остановлена"));
        }
        ui.small(text!("Сохраняются только шаблоны в профиле. Проверка не меняет документы и не открывает ссылки."));
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Закрыть")).clicked() {
                action = Some(Action::Navigate(Next::Close));
            }
            if ui
                .add_enabled(
                    self.changed() && save.is_ok(),
                    egui::Button::new(text!("Сохранить шаблон")),
                )
                .clicked()
            {
                action = Some(Action::Save);
            }
            if ui
                .add_enabled(valid.is_ok(), egui::Button::new(text!("Проверить папку")))
                .clicked()
            {
                action = Some(Action::Check);
            }
        });
        action
    }

    fn render(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        ui.set_width((ui.ctx().content_rect().width() - 48.0).clamp(285.0, 805.0));
        ui.heading(Command::DocumentCheck.label());
        clip(ui, self.folder.display().escape_debug().to_string());
        if let Some(pending) = self.pending {
            if let Next::Delete(index) = pending {
                ui.label(text!(
                    "Удалить этот шаблон из профиля? Документы останутся без изменений."
                ));
                clip(ui, self.library.items()[index].name.clone());
            } else {
                ui.label(text!("Отбросить несохранённые изменения шаблона?"));
            }
            let mut action = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Продолжить редактирование")).clicked() {
                    action = Some(Action::Cancel);
                }
                let confirm = if matches!(pending, Next::Delete(_)) {
                    text!("Удалить шаблон")
                } else {
                    text!("Отбросить изменения")
                };
                if ui.button(confirm).clicked() {
                    action = Some(Action::Confirm);
                }
            });
            return action;
        }
        if let Phase::Running(worker) = &mut self.phase {
            show_progress_with_stop(
                ui,
                worker,
                key!("Проверяем комплект документов…"),
                key!("Остановка…"),
            );
            return ui
                .button(text!("Остановить"))
                .clicked()
                .then_some(Action::Stop);
        }
        if let Phase::Finished(report) = &self.phase {
            let mut action = None;
            if !self.draft.name.is_empty() {
                clip(ui, self.draft.name.clone());
            }
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut self.filter,
                    None,
                    format!("{} {}", text!("Все требования"), report.rows.len()),
                );
                for status in Status::ALL {
                    ui.selectable_value(
                        &mut self.filter,
                        Some(status),
                        format!("{} {}", status.label(), report.count(status)),
                    );
                }
            });
            ui.small(text!(
                "Каждое требование проверяется отдельно. Указано до пяти совпадений."
            ));
            let scroll_height = (ui.ctx().content_rect().height() * 0.41).clamp(70.0, 385.0);
            egui::ScrollArea::vertical()
                .id_salt(("document-report", self.filter.map(|s| s as u8)))
                .min_scrolled_height(scroll_height)
                .max_height(scroll_height)
                .show(ui, |ui| {
                    let mut empty = true;
                    for row in &report.rows {
                        if self.filter.is_some_and(|status| row.status != status) {
                            continue;
                        }
                        ui.separator();
                        details(ui, row);
                        empty = false;
                    }
                    if empty {
                        ui.label(text!("Нет требований с таким статусом."));
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Закрыть")).clicked() {
                    action = Some(Action::Navigate(Next::Close));
                }
                if ui.button(text!("Изменить шаблон")).clicked() {
                    action = Some(Action::Edit);
                }
                if ui.button(text!("Проверить снова")).clicked() {
                    action = Some(Action::Check);
                }
            });
            return action;
        }
        self.editor(ui)
    }

    fn navigate(&mut self, next: Next) -> ComparisonResponse {
        match next {
            Next::Close => return ComparisonResponse::Close,
            Next::Select(index) => self.select(index),
            Next::Delete(index) => {
                self.library.remove(index);
                self.select(self.library.selected());
                return ComparisonResponse::DocumentTemplatesChanged(Box::new(
                    self.library.clone(),
                ));
            }
        }
        ComparisonResponse::Open
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let modal =
            egui::Modal::new(egui::Id::unique("document-check")).show(ctx, |ui| self.render(ui));
        let action = if modal.should_close() {
            if self.pending.is_some() {
                Some(Action::Cancel)
            } else if matches!(self.phase, Phase::Running(_)) {
                Some(Action::Stop)
            } else {
                Some(Action::Navigate(Next::Close))
            }
        } else {
            modal.inner
        };
        match action {
            Some(Action::Save) => {
                if let Ok(index) = self.library.save(self.index, self.draft.clone()) {
                    self.index = Some(index);
                    self.saved = true;
                    return ComparisonResponse::DocumentTemplatesChanged(Box::new(
                        self.library.clone(),
                    ));
                }
            }
            Some(Action::Check) => {
                let folder = self.folder.clone();
                let template = self.draft.clone();
                self.filter = None;
                self.phase = Phase::start(ctx, move |progress| {
                    document_check::check(folder, template, progress)
                });
            }
            Some(Action::Edit) => self.phase = Phase::Ready,
            Some(Action::Stop) => {
                if let Phase::Running(worker) = &self.phase {
                    worker.progress.cancel.request();
                }
            }
            Some(Action::Navigate(next)) => {
                if self.changed() || matches!(next, Next::Delete(_)) {
                    self.pending = Some(next);
                } else {
                    return self.navigate(next);
                }
            }
            Some(Action::Cancel) => self.pending = None,
            Some(Action::Confirm) => {
                if let Some(next) = self.pending.take() {
                    return self.navigate(next);
                }
            }
            None => {}
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn can_check_documents(&self) -> bool {
        self.tab().path.local().is_some() && !self.flat_active() && !self.conflict_open()
    }
    pub(super) fn open_document_check(&mut self, focus: Option<egui::Id>, ctx: &egui::Context) {
        if self.comparison.is_some() || !self.can_check_documents() {
            return;
        }
        let dialog = Dialog::new(self.tab().path.clone(), self.document_templates.clone());
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::DocumentCheck(Box::new(dialog)),
            focus,
            ctx,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Storage(String);
    impl eframe::Storage for Storage {
        fn get_string(&self, key: &str) -> Option<String> {
            (key == PawCommander::DOCUMENT_TEMPLATES_KEY).then(|| self.0.clone())
        }
        fn set_string(&mut self, key: &str, value: String) {
            assert_eq!(key, PawCommander::DOCUMENT_TEMPLATES_KEY);
            self.0 = value;
        }
        fn remove_string(&mut self, key: &str) {
            assert_eq!(key, PawCommander::DOCUMENT_TEMPLATES_KEY);
            self.0.clear();
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn document_check_profile_restores_only_the_saved_template_and_keeps_drafts_private() {
        let mut storage = Storage::default();
        let mut library = Library::default();
        let template = Template {
            name: "Office".into(),
            rules: "Bill | bills/*.pdf".into(),
        };
        library.save(None, template.clone()).unwrap();
        eframe::set_value(&mut storage, PawCommander::DOCUMENT_TEMPLATES_KEY, &library);
        let saved = eframe::get_value::<Library>(&storage, PawCommander::DOCUMENT_TEMPLATES_KEY)
            .unwrap()
            .validated();
        let mut dialog = Dialog::new(Location::Local("/not-in-settings".into()), saved);
        assert_eq!(dialog.draft, template);
        assert!(!dialog.changed());
        dialog.draft.rules.push_str("\nprivate draft");
        assert!(dialog.changed());
        assert_eq!(dialog.library.items(), &[template]);
        assert!(!storage.0.contains("not-in-settings") && !storage.0.contains("private draft"));
        let ComparisonResponse::DocumentTemplatesChanged(removed) =
            dialog.navigate(Next::Delete(0))
        else {
            panic!("expected updated checklist library")
        };
        assert!(removed.items().is_empty() && dialog.index.is_none());
    }
}
