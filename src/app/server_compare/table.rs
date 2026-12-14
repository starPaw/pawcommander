use super::{Report, Status};
use crate::{
    i18n::text,
    vfs::server_compare::{Difference, Problem, Value},
};
use eframe::egui;

fn status(state: Option<Status>) -> String {
    match state {
        None => text!("Чтение с сервера…"),
        Some(Status::Ready(entries)) => {
            return crate::tr_format!("Checked: {entries}", entries = entries)
        }
        Some(Status::Failed(problem)) => match problem {
            Problem::Offline => text!("Сеанс недоступен"),
            Problem::Denied => text!("Нет прав на чтение"),
            Problem::Missing => text!("Путь отсутствует"),
            Problem::Unreadable => text!("Ошибка чтения SFTP"),
            Problem::Changed => text!("Данные изменились во время чтения"),
            Problem::UnsafeParent => text!("В пути есть ссылка или не папка"),
            Problem::Unsupported => text!("Неподдерживаемый тип объекта SFTP"),
            Problem::Limit => text!("Превышен предел сравнения"),
            Problem::Stopped => text!("Сравнение серверов остановлено."),
        },
    }
    .to_owned()
}

fn difference(value: Difference) -> &'static str {
    match value {
        Difference::Same => text!("Совпадает"),
        Difference::Changed => text!("Разное содержимое"),
        Difference::Types => text!("Разные типы"),
        Difference::Partial => text!("Есть не везде"),
        Difference::AllMissing => text!("Нет на проверенных серверах"),
        Difference::Unverified => text!("Недостаточно данных"),
    }
}

pub(super) fn targets(
    ui: &mut egui::Ui,
    targets: &[String],
    state: impl Fn(usize) -> Option<Status>,
) {
    for (i, label) in targets.iter().enumerate() {
        let current = state(i);
        ui.horizontal(|ui| {
            let color = if current.is_some_and(|s| !s.comparable()) {
                ui.visuals().warn_fg_color
            } else {
                ui.visuals().text_color()
            };
            ui.colored_label(color, status(current));
            ui.add(egui::Label::new(label).truncate())
                .on_hover_text(label);
        });
    }
}

fn cell(value: Option<&Value>, state: Status) -> (String, String) {
    let label = match value {
        None if !state.comparable() => text!("Недоступно").to_owned(),
        None => text!("Путь отсутствует").to_owned(),
        Some(Value::Folder) => text!("Папка").to_owned(),
        Some(Value::Link(target)) => format!(
            "{} · {}",
            text!("Ссылка"),
            target.to_string_lossy().escape_debug()
        ),
        Some(Value::File { bytes, digest }) => {
            use std::fmt::Write as _;
            let mut hex = String::with_capacity(64);
            for byte in digest {
                write!(hex, "{byte:02x}").unwrap();
            }
            let size = crate::tr_format!("{bytes} bytes", bytes = bytes);
            return (
                format!("{size} · {}", &hex[..10]),
                format!("{size}\nSHA-256 {hex}"),
            );
        }
    };
    (label.clone(), label)
}

fn column(ui: &mut egui::Ui, width: f32, label: String, detail: String) {
    ui.add_sized([width, 20.0], egui::Label::new(label).truncate())
        .on_hover_text(detail);
}

pub(super) fn report(ui: &mut egui::Ui, height: f32, report: &Report, only: &mut bool) {
    let unavailable = report
        .states
        .iter()
        .filter(|state| !state.comparable())
        .count();
    ui.horizontal_wrapped(|ui| {
        ui.strong(crate::tr_format!(
            "Paths: {rows} · differences: {changes} · unavailable: {unavailable}",
            rows = report.rows.len(),
            changes = report.differences.len(),
            unavailable = unavailable
        ));
        if ui
            .selectable_label(*only, text!("Только различия"))
            .clicked()
        {
            *only = !*only;
        }
    });
    if unavailable != 0 {
        ui.colored_label(ui.visuals().warn_fg_color,text!("Итог учитывает только проверенные серверы. Для сравнения нужны хотя бы два ответа."));
    }
    let count = if *only {
        report.differences.len()
    } else {
        report.rows.len()
    };
    let row_height = ui.text_style_height(&egui::TextStyle::Body).max(20.0);
    let list_height =
        (height - 248.0 - report.states.len() as f32 * (row_height + 6.0)).clamp(88.0, 470.0);
    let cell_width =
        ((ui.available_width() - 300.0) / report.states.len() as f32 - 12.0).clamp(164.0, 280.0);
    egui::ScrollArea::both()
        .id_salt(("server-results", *only))
        .max_height(list_height)
        .auto_shrink([false, false])
        .show_rows(ui, row_height, count, |ui, range| {
            for index in range {
                let row = &report.rows[if *only {
                    report.differences[index]
                } else {
                    index
                }];
                ui.horizontal(|ui| {
                    let relative = if row.path.as_os_str().is_empty() {
                        ".".to_owned()
                    } else {
                        row.path.to_string_lossy().escape_debug().to_string()
                    };
                    let kind = if row.difference == Difference::Same
                        && matches!(row.cells.iter().flatten().next(), Some(Value::Folder))
                    {
                        text!("Папка на проверенных серверах")
                    } else {
                        difference(row.difference)
                    };
                    let label = format!("{kind} · {relative}");
                    column(ui, 274.0, label.clone(), label);
                    for (i, value) in row.cells.iter().enumerate() {
                        let (short, long) = cell(value.as_ref(), report.states[i]);
                        column(
                            ui,
                            cell_width,
                            format!("#{}  {}", i + 1, short),
                            format!("#{}  {}", i + 1, long),
                        );
                    }
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_cells_have_a_distinct_label_and_file_tooltips_show_the_full_hash() {
        assert_ne!(
            cell(None, Status::Ready(1)),
            cell(None, Status::Failed(Problem::Denied))
        );
        let file = Value::File {
            bytes: 42,
            digest: [0xab; 32],
        };
        let (short, long) = cell(Some(&file), Status::Ready(1));
        assert!(short.contains("ababababab") && long.ends_with(&"ab".repeat(32)));
    }
}
