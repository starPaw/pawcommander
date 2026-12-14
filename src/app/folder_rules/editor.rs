use crate::{
    i18n::text,
    vfs::folder_rules::{downloads, Kind, Rule, MAX_RULES},
};
use eframe::egui;

fn range(ui: &mut egui::Ui, label: &str, min: &mut String, max: &mut String) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        for (hint, field) in [(text!("От"), min), (text!("До"), max)] {
            let label = ui.label(hint);
            ui.add(
                egui::TextEdit::singleline(field)
                    .char_limit(20)
                    .desired_width(104.0),
            )
            .labelled_by(label.id);
        }
    });
}

fn rule(ui: &mut egui::Ui, r: &mut Rule) {
    ui.horizontal_wrapped(|ui| {
        let mask = ui.label(text!("Маска имени"));
        ui.add(
            egui::TextEdit::singleline(&mut r.mask)
                .char_limit(255)
                .desired_width(130.0),
        )
        .labelled_by(mask.id);
        egui::ComboBox::from_id_salt("type")
            .selected_text(r.kind.label())
            .show_ui(ui, |ui| {
                for kind in Kind::ALL {
                    ui.selectable_value(&mut r.kind, kind, kind.label());
                }
            });
        let name = ui.label(text!("Подпапка"));
        ui.add(
            egui::TextEdit::singleline(&mut r.folder)
                .char_limit(240)
                .desired_width(150.0),
        )
        .labelled_by(name.id);
    });
    range(
        ui,
        text!("Размер в байтах"),
        &mut r.min_bytes,
        &mut r.max_bytes,
    );
    range(
        ui,
        text!("Полных часов с изменения"),
        &mut r.min_hours,
        &mut r.max_hours,
    );
}

pub(super) fn edit(ui: &mut egui::Ui, rules: &mut Vec<Rule>, active: &mut usize) {
    ui.label(text!("Первое совпадение побеждает. * означает любое число символов, ? означает один. Пустая граница снимает ограничение."));
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                rules.len() <= MAX_RULES - 6,
                egui::Button::new(text!("Добавить категории загрузок")),
            )
            .clicked()
        {
            *active = rules.len();
            rules.extend(downloads());
        }
        if ui
            .add_enabled(
                rules.len() < MAX_RULES,
                egui::Button::new(text!("Добавить правило")),
            )
            .clicked()
        {
            *active = rules.len();
            rules.push(Rule::default());
        }
    });
    if rules.is_empty() {
        return;
    }
    *active = (*active).min(rules.len() - 1);
    ui.horizontal_wrapped(|ui| {
        for (i, r) in rules.iter().enumerate() {
            let name = format!(
                "{}. {}{}",
                i + 1,
                if r.enabled { "" } else { "— " },
                r.kind.label()
            );
            if ui
                .selectable_label(i == *active, name)
                .on_hover_text(&r.folder)
                .clicked()
            {
                *active = i
            }
        }
    });
    ui.separator();
    let mut remove = false;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut rules[*active].enabled, text!("Правило включено"));
        if ui
            .add_enabled(*active > 0, egui::Button::new(text!("Выше")))
            .clicked()
        {
            rules.swap(*active, *active - 1);
            *active -= 1;
        }
        if ui
            .add_enabled(*active + 1 < rules.len(), egui::Button::new(text!("Ниже")))
            .clicked()
        {
            rules.swap(*active, *active + 1);
            *active += 1;
        }
        remove = ui.button(text!("Удалить правило")).clicked();
    });
    if remove {
        rules.remove(*active);
        return;
    }
    ui.push_id(*active, |ui| rule(ui, &mut rules[*active]));
}
