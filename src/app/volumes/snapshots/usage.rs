use super::{path_label, stamp};
use crate::{
    i18n::{display, text},
    volumes::catalog::snapshots::usage::{Data, Gap, Pair, Period, Trend, Value},
};
use eframe::egui;

#[derive(Default)]
pub(super) struct View {
    logical: bool,
    all_levels: bool,
}

pub(super) enum Action {
    Open,
    Choose(Period),
    Back,
    Close,
}

fn bytes(value: u128) -> String {
    format!("{} {}", display::integer(value), text!("Б"))
}

fn amount(value: Value, logical: bool) -> String {
    match value {
        Value::Missing => text!("Папка отсутствует").to_owned(),
        Value::Unknown => text!("Нет данных").to_owned(),
        Value::Present(n) => {
            let size = bytes(if logical { n.logical } else { n.allocated });
            if n.unreadable == 0 {
                size
            } else {
                format!(
                    "≥ {size} ({} {})",
                    text!("Не прочитаны"),
                    display::integer(n.unreadable)
                )
            }
        }
    }
}

fn describe(label: &str, pair: Pair, logical: bool) -> String {
    let delta = match pair.delta(logical) {
        Some(0) => bytes(0),
        Some(value) => format!(
            "{}{}",
            if value > 0 { "+" } else { "-" },
            bytes(value.unsigned_abs())
        ),
        None => text!("Неполные данные").to_owned(),
    };
    format!(
        "{label} · {delta} · {} -> {}",
        amount(pair.before, logical),
        amount(pair.after, logical)
    )
}

fn line(ui: &mut egui::Ui, label: String) {
    ui.add(egui::Label::new(&label).truncate().selectable(true))
        .on_hover_text(label);
}

impl View {
    pub(super) fn show(&mut self, ui: &mut egui::Ui, trend: &Trend) -> Action {
        let Some(end) = &trend.end.summary else {
            return Action::Back;
        };
        let mut action = Action::Open;
        ui.strong(text!("Динамика занятого места"));
        path_label(ui, &end.folder.path);
        ui.horizontal_wrapped(|ui| {
            for (period, label) in [
                (Period::Day, text!("За день")),
                (Period::Week, text!("За неделю")),
                (Period::Month, text!("За месяц")),
            ] {
                if ui.selectable_label(trend.period == period, label).clicked()
                    && trend.period != period
                {
                    action = Action::Choose(period);
                }
            }
        });
        match &trend.data {
            Ok(data) => {
                ui.label(format!("{} -> {}", stamp(data.start), stamp(end.millis)));
                self.rows(ui, data);
            }
            Err(gap) => {
                ui.label(format!(
                    "{} · {}",
                    text!("Конечный замер"),
                    stamp(end.millis)
                ));
                if *gap == Gap::NoIdentity {
                    ui.label(text!("Для сравнения нужны UUID тома, идентификатор и дата создания папки в обоих снимках."));
                } else {
                    ui.strong(format!(
                        "{} · {}",
                        text!("Нет замера за эту дату"),
                        trend.target
                    ));
                    ui.label(if *gap==Gap::OtherFolder {
                        text!("Снимок за этот день относится к другой папке или тому с тем же путём.")
                    }else{
                        text!("За нужный день нет снимка этой папки. Выберите другой период или конечный замер.")
                    });
                    ui.weak(text!("Сравнение использует последний снимок за нужный день. Для месяца берётся то же число прошлого месяца или его последний день."));
                }
            }
        }
        if trend.invalid != 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "{} {}",
                    text!("Пропущено повреждённых заголовков"),
                    display::integer(trend.invalid)
                ),
            );
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button(text!("Назад")).clicked() {
                action = Action::Back;
            }
            if ui.button(text!("Закрыть")).clicked() {
                action = Action::Close;
            }
        });
        action
    }

    fn rows(&mut self, ui: &mut egui::Ui, data: &Data) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.logical, false, text!("На диске"));
            ui.selectable_value(&mut self.logical, true, text!("Логический размер"));
            ui.separator();
            ui.checkbox(&mut self.all_levels, text!("Все уровни"));
        });
        if data.total.delta(self.logical).is_none() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                text!("Неполные данные. Для непрочитанных папок и их предков разница неизвестна."),
            );
        }
        line(ui, describe(text!("Вся папка"), data.total, self.logical));
        line(
            ui,
            describe(text!("Файлы в корне"), data.direct, self.logical),
        );
        ui.separator();
        let count = if self.all_levels {
            data.folders.len()
        } else {
            data.first_level.len()
        };
        if count == 0 {
            ui.label(text!("Подпапок в этих снимках нет."));
        }
        let height = (ui.ctx().content_rect().height() - 410.).clamp(54., 360.);
        egui::ScrollArea::vertical()
            .id_salt(("snapshot-usage", data.start, self.all_levels))
            .max_height(height)
            .show_rows(
                ui,
                ui.text_style_height(&egui::TextStyle::Body),
                count,
                |ui, range| {
                    for index in range {
                        let i = if self.all_levels {
                            index
                        } else {
                            data.first_level[index]
                        };
                        let (path, pair) = &data.folders[i];
                        line(
                            ui,
                            describe(&display::macos_path(path), *pair, self.logical),
                        );
                    }
                },
            );
        if data.shared_links {
            ui.small(text!("Жёсткие ссылки учитываются один раз в каждой папке. Сумма подпапок может превышать итог."));
        }
        if !self.logical {
            ui.small(text!("Общие блоки APFS могут учитываться несколько раз. Освобождаемое место может отличаться."));
        }
    }
}
