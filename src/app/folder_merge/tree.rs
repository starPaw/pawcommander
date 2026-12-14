use crate::{
    app::footer::human_size,
    i18n::text,
    vfs::merge::{Decision, Entry, Item, MergePlan},
};
use eframe::egui;
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Filter {
    #[default]
    All,
    Conflicts,
    Selected,
}

#[derive(Default)]
pub(super) struct Tree {
    filter: Filter,
    collapsed: BTreeSet<usize>,
    visible: Vec<usize>,
    cached: Option<Filter>,
}

impl Tree {
    fn rebuild(&mut self, rows: &[Entry], filter: Filter) {
        if self.cached == Some(filter) {
            return;
        }
        self.visible.clear();
        let mut hidden: Option<&Path> = None;
        for (index, row) in rows.iter().enumerate() {
            match filter {
                Filter::All => {
                    if hidden.is_some_and(|parent| row.path.starts_with(parent)) {
                        continue;
                    }
                    hidden = self.collapsed.contains(&index).then_some(&row.path);
                }
                Filter::Conflicts if !row.decision.conflict() => continue,
                Filter::Selected if !row.selected => continue,
                _ => {}
            }
            self.visible.push(index);
        }
        self.cached = Some(filter);
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        plan: &mut MergePlan,
        height: f32,
        confirm: bool,
    ) {
        if confirm {
            ui.label(text!(
                "Проверьте относительные пути. Уже завершённые изменения сохранятся при остановке."
            ));
        } else {
            ui.label(text!("Выберите файлы и пустые папки. Нужные родительские папки будут созданы автоматически."));
            ui.small(text!(
                "Остальное останется на месте. Ссылки и конфликты типов пропускаются."
            ));
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.filter, Filter::All, text!("Всё дерево"));
                ui.selectable_value(
                    &mut self.filter,
                    Filter::Conflicts,
                    text!("Только конфликты"),
                );
                ui.selectable_value(
                    &mut self.filter,
                    Filter::Selected,
                    text!("Только выбранные"),
                );
                if ui.button(text!("Выбрать все новые")).clicked() {
                    plan.select_new();
                    self.cached = None;
                }
                if ui.button(text!("Снять выбор")).clicked() {
                    plan.clear();
                    self.cached = None;
                }
            });
        }
        let filter = if confirm {
            Filter::Selected
        } else {
            self.filter
        };
        self.rebuild(plan.entries(), filter);
        if self.visible.is_empty() {
            ui.weak(text!("В этом списке нет элементов."));
            return;
        }
        let h = ui.spacing().interact_size.y.max(22.);
        egui::ScrollArea::vertical()
            .id_salt(("merge-list", filter, confirm))
            .auto_shrink([false, false])
            .max_height(height)
            .show_rows(ui, h, self.visible.len(), |ui, range| {
                for at in range {
                    let index = self.visible[at];
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            let row = &plan.entries()[index];
                            let tree = filter == Filter::All;
                            if tree {
                                let depth = row.path.components().count().saturating_sub(1).min(9);
                                ui.add_space(depth as f32 * 12.);
                                if row.branch {
                                    let folded = self.collapsed.contains(&index);
                                    if ui.small_button(if folded { "▶" } else { "▼" }).clicked()
                                    {
                                        if folded {
                                            self.collapsed.remove(&index);
                                        } else {
                                            self.collapsed.insert(index);
                                        }
                                        self.cached = None;
                                    }
                                } else {
                                    ui.add_space(24.);
                                }
                            }
                            let name = if tree {
                                row.path.file_name().unwrap_or_default()
                            } else {
                                row.path.as_os_str()
                            };
                            let label = format!("{} · {}", action(row.decision), escaped(name));
                            let size = [(ui.available_width() * 0.55).max(64.), h];
                            let detail = plan.details(index);
                            let response = if !confirm && row.decision.selectable() {
                                let caption = if row.selected {
                                    format!("✓ {label}")
                                } else {
                                    label.clone()
                                };
                                let result = ui.add_sized(
                                    size,
                                    egui::Button::selectable(row.selected, caption).truncate(),
                                );
                                result.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::Button,
                                        ui.is_enabled(),
                                        row.selected,
                                        &label,
                                    )
                                });
                                result
                            } else {
                                ui.add_sized(size, egui::Label::new(label).truncate())
                            };
                            let toggle =
                                response.clicked() && !confirm && row.decision.selectable();
                            response.on_hover_ui(|ui| {
                                ui.label(escaped(row.path.as_os_str()));
                                ui.monospace(summary(detail, true));
                            });
                            ui.add(egui::Label::new(summary(detail, false)).truncate())
                                .on_hover_text(summary(detail, true));
                            if toggle {
                                plan.select(index, !row.selected);
                                if filter == Filter::Selected {
                                    self.cached = None;
                                }
                            }
                        })
                    });
                }
            });
    }
}

fn action(decision: Decision) -> &'static str {
    match decision {
        Decision::Add => text!("Добавить"),
        Decision::Replace => text!("Заменить"),
        Decision::SharedFolder => text!("Общая папка"),
        Decision::Parent => text!("По выбору вложений"),
        Decision::Same => text!("Совпадает"),
        Decision::DestinationOnly => text!("Только в назначении"),
        Decision::Link => text!("Пропуск ссылки"),
        Decision::Mismatch => text!("Разные типы"),
        Decision::Blocked => text!("Ветка заблокирована"),
    }
}

fn escaped(name: &std::ffi::OsStr) -> String {
    match name.to_str() {
        Some(text) => text.escape_debug().to_string(),
        None => format!("{name:?}"),
    }
}

fn summary(sides: [(Item, Option<u64>); 2], full: bool) -> String {
    use std::fmt::Write;
    let [left, right] = sides.map(|(kind, size)| match kind {
        Item::Missing => "—".into(),
        Item::Folder => text!("Папка").to_owned(),
        Item::Link => text!("Символическая ссылка").to_owned(),
        Item::File(hash) => {
            let mut s = size.map(human_size).unwrap_or_else(|| "—".into());
            s.push_str(if full { " · SHA-256 " } else { " · " });
            for byte in &hash[..if full { 32 } else { 4 }] {
                let _ = write!(s, "{byte:02x}");
            }
            s
        }
    });
    if full {
        format!("{left}\n-> {right}")
    } else {
        format!("{left} -> {right}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folding_never_hides_a_conflict_or_choice_in_filtered_review() {
        let rows = [
            Entry {
                path: "a".into(),
                decision: Decision::SharedFolder,
                branch: true,
                selected: false,
            },
            Entry {
                path: "a/f".into(),
                decision: Decision::Replace,
                branch: false,
                selected: true,
            },
            Entry {
                path: "a2".into(),
                decision: Decision::DestinationOnly,
                branch: false,
                selected: false,
            },
        ];
        let mut tree = Tree::default();
        tree.collapsed.insert(0);
        tree.rebuild(&rows, Filter::All);
        assert_eq!(tree.visible, [0, 2]);
        for filter in [Filter::Conflicts, Filter::Selected] {
            tree.rebuild(&rows, filter);
            assert_eq!(tree.visible, [1]);
        }
    }
}
