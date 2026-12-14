use super::{BranchComparison, Intent};
use crate::{
    app::{footer::human_size, git_history::show_blob_diff},
    git_compare::{Item, Kind, Page, Row, Session, Status},
    git_history::Preview,
    i18n::text,
};
use eframe::egui;

fn side_name(side: usize) -> &'static str {
    if side == 0 {
        text!("Левая версия")
    } else {
        text!("Правая версия")
    }
}

fn kind(kind: Kind) -> &'static str {
    match kind {
        Kind::File => text!("Файл"),
        Kind::Folder => text!("Папка"),
        Kind::Link => text!("Ссылка"),
        Kind::Submodule => text!("Подмодуль Git"),
    }
}

fn status(value: Status) -> &'static str {
    match value {
        Status::Added => text!("Только справа"),
        Status::Removed => text!("Только слева"),
        Status::Same => text!("Совпадает"),
        Status::Type => text!("Разные типы"),
        Status::Mode => text!("Изменён режим"),
        Status::Changed => text!("Различия"),
    }
}

fn picker(ui: &mut egui::Ui, side: usize, field: &mut String, choices: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(side_name(side));
        let input = ui.add(
            egui::TextEdit::singleline(field)
                .char_limit(1024)
                .hint_text(text!("Ветка или SHA"))
                .desired_width((ui.available_width() - 100.0).clamp(100.0, 265.0)),
        );
        ui.ctx()
            .accesskit_node_builder(input.id, |node| node.set_label(side_name(side)));
        if !choices.is_empty() {
            egui::ComboBox::from_id_salt(("revisions", side))
                .selected_text(text!("Ветки и метки"))
                .width(110.0)
                .show_ui(ui, |ui| {
                    for name in choices {
                        if ui.selectable_label(field == name, name).clicked() {
                            field.clone_from(name);
                        }
                    }
                });
        }
    });
}

fn pinned(ui: &mut egui::Ui, session: &Session) {
    ui.columns(2, |columns| {
        for (index, column) in columns.iter_mut().enumerate() {
            let id = session.commits[index].to_string();
            let label = format!("{} · {}", &id[..10], session.labels[index]);
            column
                .add(
                    egui::Label::new(egui::RichText::new(label).strong())
                        .truncate()
                        .selectable(true),
                )
                .on_hover_text(id);
        }
    });
}

fn cell(ui: &mut egui::Ui, side: usize, row: &Row, width: f32, height: f32) -> bool {
    let Some(item) = row.sides[side] else {
        ui.add_sized(
            [width, height],
            egui::Label::new(egui::RichText::new("—").weak()),
        );
        return false;
    };
    let label = format!("{} · {}", kind(item.kind), row.name);
    let response = ui.add_sized(
        [width, height],
        egui::Button::new(&label).frame(false).truncate(),
    );
    let accessible = format!("{} · {label} · {}", side_name(side), status(row.status()));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(accessible));
    response
        .on_hover_text(format!("{label}\n{:o} · {}", item.mode, item.id))
        .clicked()
}

fn rows(ui: &mut egui::Ui, session: &Session, page: &Page, height: f32) -> Option<Intent> {
    let mut choice = None;
    let active = session.levels.last()?;
    let path = session
        .levels
        .iter()
        .skip(1)
        .fold(String::new(), |mut path, level| {
            path.push('/');
            path.push_str(&level.folder.name);
            path
        });
    let display = if path.is_empty() {
        "/".to_owned()
    } else {
        path
    };
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                session.levels.len() > 1,
                egui::Button::new(text!("На уровень выше")),
            )
            .clicked()
        {
            choice = Some(Intent::Up);
        }
        let mut changed = session.changed;
        if ui
            .checkbox(&mut changed, text!("Только различия"))
            .changed()
        {
            choice = Some(Intent::Toggle);
        }
        if ui
            .add_enabled(
                active.pages.len() > 1,
                egui::Button::new(text!("Предыдущая страница")),
            )
            .clicked()
        {
            choice = Some(Intent::Previous);
        }
        ui.label(active.pages.len().to_string());
        if ui
            .add_enabled(
                page.next.is_some(),
                egui::Button::new(text!("Следующая страница")),
            )
            .clicked()
        {
            choice = Some(Intent::Next);
        }
    });
    ui.add(egui::Label::new(&display).truncate())
        .on_hover_text(display);
    if page.rows.is_empty() {
        ui.label(if page.next.is_some() {
            text!("В этой части совпадений нет. Перейдите к следующей странице.")
        } else if session.changed {
            text!("На этой странице различий нет.")
        } else {
            text!("Пустое дерево Git")
        });
        return choice;
    }
    let step = ui.spacing().interact_size.y.max(25.0);
    let gap = ui.spacing().item_spacing.x;
    let middle = (ui.available_width() * 0.22).clamp(85.0, 150.0);
    let width = ((ui.available_width() - middle - 2.0 * gap) / 2.0).max(46.0);
    let salt = (
        session.commits,
        session.changed,
        session.levels.len(),
        active.folder.name.as_str(),
        active.pages.len(),
    );
    egui::ScrollArea::vertical()
        .id_salt(salt)
        // The modal sizes itself to the loading indicator before results
        // arrive. Give the virtual rows their viewport on the first frame.
        .min_scrolled_height(height)
        .max_height(height)
        .auto_shrink([false, false])
        .show_rows(ui, step, page.rows.len(), |ui, range| {
            for index in range {
                let row = &page.rows[index];
                ui.horizontal(|ui| {
                    if cell(ui, 0, row, width, step) {
                        choice = Some(Intent::Open(index, 0));
                    }
                    let mark = row.status();
                    let color = match mark {
                        Status::Same => ui.visuals().weak_text_color(),
                        Status::Type => ui.visuals().warn_fg_color,
                        _ => ui.visuals().hyperlink_color,
                    };
                    ui.add_sized(
                        [middle, step],
                        egui::Label::new(egui::RichText::new(status(mark)).color(color)).truncate(),
                    );
                    if cell(ui, 1, row, width, step) {
                        choice = Some(Intent::Open(index, 1));
                    }
                });
            }
        });
    choice
}

fn descriptor(ui: &mut egui::Ui, item: Option<Item>, size: Option<usize>) {
    let Some(item) = item else {
        ui.weak(text!("Нет в этой версии"));
        return;
    };
    let label = format!("{} · {:o}", kind(item.kind), item.mode);
    if let Some(size) = size.filter(|_| matches!(item.kind, Kind::File | Kind::Link)) {
        ui.label(format!("{label} · {}", human_size(size as u64)));
    } else {
        ui.label(label);
    }
    let id = item.id.to_string();
    ui.add(egui::Label::new(&id).truncate().selectable(true))
        .on_hover_text(id);
}

fn detail(ui: &mut egui::Ui, row: &Row, preview: Option<&Preview>, height: f32) -> Option<Intent> {
    let mut choice = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button(text!("К деревьям")).clicked() {
            choice = Some(Intent::Back);
        }
        ui.strong(status(row.status()));
    });
    ui.add(egui::Label::new(&row.name).truncate())
        .on_hover_text(&row.name);
    ui.columns(2, |columns| {
        descriptor(&mut columns[0], row.sides[0], preview.map(|v| v.old_size));
        descriptor(&mut columns[1], row.sides[1], preview.map(|v| v.size));
    });
    if row
        .sides
        .iter()
        .flatten()
        .any(|item| item.kind == Kind::Link)
    {
        ui.label(text!(
            "Показаны данные ссылки из Git. Переход по ссылке отключён."
        ));
    }
    if row
        .sides
        .iter()
        .flatten()
        .any(|item| item.kind == Kind::Submodule)
    {
        ui.label(text!("Для подмодуля показан только SHA коммита."));
    }
    if let Some(view) = preview {
        if row.status() == Status::Type {
            ui.label(text!(
                "В сравнении строк учитываются только файлы и ссылки."
            ));
        }
        show_blob_diff(ui, view, (height - 60.0).max(70.0), "branch-diff");
    }
    choice
}

impl BranchComparison {
    pub(super) fn content(&mut self, ui: &mut egui::Ui) -> Option<Intent> {
        let mut action = None;
        let height = (ui.ctx().content_rect().height() - 300.0).clamp(95.0, 480.0);
        if self.detail.is_none() {
            let choices = self
                .view
                .as_ref()
                .map(|(session, _)| session.choices.as_slice())
                .unwrap_or_default();
            ui.columns(2, |columns| {
                for (i, column) in columns.iter_mut().enumerate() {
                    picker(column, i, &mut self.fields[i], choices);
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Сравнить версии")).clicked() {
                    action = Some(Intent::Compare);
                }
                if let Some((session, _)) = &self.view {
                    if session.labels != self.fields {
                        if ui.button(text!("Отменить ввод")).clicked() {
                            self.fields.clone_from(&session.labels);
                        }
                        ui.weak(text!("Нажмите «Сравнить версии», чтобы применить выбор."));
                    } else {
                        if ui.button(text!("Поменять стороны")).clicked() {
                            action = Some(Intent::Swap);
                        }
                        if ui.button(text!("Подставить SHA")).clicked() {
                            self.fields = session.commits.map(|id| id.to_string());
                        }
                    }
                }
            });
        }
        let Some((session, page)) = &self.view else {
            return action;
        };
        if session.busy {
            ui.label(text!(
                "В репозитории идёт операция. Показаны только сохранённые коммиты."
            ));
        }
        if session.truncated {
            ui.label(text!(
                "Список сокращён. Введите полное имя или SHA вручную."
            ));
        }
        ui.separator();
        pinned(ui, session);
        if let Some((row, preview)) = &self.detail {
            return detail(ui, row, preview.as_ref(), height);
        }
        let browsing = session.labels == self.fields;
        let nav = ui
            .add_enabled_ui(browsing, |ui| rows(ui, session, page, height))
            .inner;
        action.or(nav)
    }
}
