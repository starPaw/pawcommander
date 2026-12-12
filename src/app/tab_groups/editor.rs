use super::{Color, Group, MAX_NAME};
use crate::app::tabs::Pane;
use crate::i18n::text;
use crate::name_match::normalize;
use crate::theme::Palette;
use eframe::egui;
use std::collections::HashSet;

/// A draft keeps edits across group switches. Only Save mutates the pane.
pub(in crate::app) struct Editor {
    pub(in crate::app) pane: usize,
    anchor: u64,
    groups: Vec<Group>,
    members: Vec<(u64, Option<u64>)>,
    selected: Option<u64>,
    reserved: HashSet<u64>,
    focus_name: bool,
    pub(in crate::app) submit: bool,
}

impl Editor {
    pub(super) fn new(pane: usize, target: &Pane, anchor: u64) -> Option<Self> {
        let selected = target.tabs.iter().find(|tab| tab.id == anchor)?.group;
        let mut draft = Self {
            pane,
            anchor,
            groups: target.groups.clone(),
            members: target.tabs.iter().map(|t| (t.id, t.group)).collect(),
            selected,
            reserved: target.groups.iter().map(|g| g.id).collect(),
            focus_name: true,
            submit: false,
        };
        if draft.groups.is_empty() {
            draft.create();
        }
        Some(draft)
    }

    fn create(&mut self) {
        let Some(id) = (1..=self.reserved.len() as u64 + 1).find(|id| !self.reserved.contains(id))
        else {
            return;
        };
        self.reserved.insert(id);
        self.groups.push(Group {
            id,
            name: String::new(),
            color: Color::ALL[self.groups.len() % Color::ALL.len()],
            collapsed: false,
        });
        if let Some((_, group)) = self.members.iter_mut().find(|(tab, _)| *tab == self.anchor) {
            *group = Some(id);
        }
        self.selected = Some(id);
        self.focus_name = true;
    }

    fn remove(&mut self, id: u64) {
        for (_, group) in &mut self.members {
            if *group == Some(id) {
                *group = None;
            }
        }
        self.groups.retain(|g| g.id != id);
        self.selected = None;
    }

    fn issue(&self, pane: &Pane) -> Option<&'static str> {
        if !self
            .members
            .iter()
            .map(|(id, _)| *id)
            .eq(pane.tabs.iter().map(|t| t.id))
        {
            return Some(text!("Вкладки изменились. Откройте группы заново."));
        }
        let used: HashSet<_> = self.members.iter().filter_map(|(_, id)| *id).collect();
        let mut names = HashSet::new();
        for group in self.groups.iter().filter(|g| used.contains(&g.id)) {
            if !group.valid_name() {
                return Some(text!("Укажите название для каждой группы с вкладками."));
            }
            if !names.insert(normalize(group.name.trim())) {
                return Some(text!("Это имя уже используется."));
            }
        }
        None
    }

    pub(in crate::app) fn valid(&self, pane: &Pane) -> bool {
        self.issue(pane).is_none()
    }

    pub(in crate::app) fn save(self, pane: &mut Pane) {
        if !self.valid(pane) {
            return;
        }
        for (tab, (_, group)) in pane.tabs.iter_mut().zip(self.members) {
            tab.group = group;
        }
        pane.restore_groups(self.groups);
    }

    pub(in crate::app) fn show(&mut self, ui: &mut egui::Ui, pane: &Pane) {
        self.submit = false;
        let colors = Palette::from_ctx(ui.ctx());
        let height = ui.ctx().content_rect().height();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.groups.len() < self.members.len(),
                    egui::Button::new(text!("Новая группа")),
                )
                .clicked()
            {
                self.create();
            }
            if let Some(id) = self.selected
                && ui.button(text!("Разгруппировать")).clicked()
            {
                self.remove(id);
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("group-choices")
            .max_height((height * 0.1).max(38.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for group in &self.groups {
                        let label = if group.name.trim().is_empty() {
                            text!("Без названия")
                        } else {
                            group.name.trim()
                        };
                        if ui
                            .selectable_label(self.selected == Some(group.id), label)
                            .clicked()
                        {
                            self.selected = Some(group.id);
                            self.focus_name = true;
                        }
                    }
                });
            });
        ui.separator();
        if let Some(group) = self.groups.iter_mut().find(|g| Some(g.id) == self.selected) {
            let id = group.id;
            let name = text!("Название группы");
            let label = ui.label(name);
            let field = ui
                .add(
                    egui::TextEdit::singleline(&mut group.name)
                        .id_salt(("group-name", id))
                        .return_key(None)
                        .char_limit(MAX_NAME)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
            ui.ctx()
                .accesskit_node_builder(field.id, |node| node.set_label(name));
            if self.focus_name {
                field.request_focus();
                self.focus_name = ui.is_sizing_pass();
            } else {
                self.submit = field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            ui.horizontal_wrapped(|ui| {
                for color in Color::ALL {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(11.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 5.0, color.tint(colors));
                    ui.selectable_value(&mut group.color, color, color.label());
                }
            });
            ui.checkbox(&mut group.collapsed, text!("Свернуть группу"));
            ui.label(text!("Выберите вкладки этой панели"));
            egui::ScrollArea::vertical()
                .id_salt("group-members")
                .max_height((height * 0.25).max(60.0))
                .show(ui, |ui| {
                    for (n, (tab, (_, member))) in
                        pane.tabs.iter().zip(&mut self.members).enumerate()
                    {
                        let name = crate::app::file_name(&tab.path);
                        let name = if tab.pinned {
                            crate::tr_format!("{name} (pinned)", name = name)
                        } else {
                            name
                        };
                        let current = self
                            .groups
                            .iter()
                            .find(|g| Some(g.id) == *member)
                            .map_or("", |g| g.name.trim());
                        let label = if current.is_empty() {
                            format!("{}. {name}", n + 1)
                        } else {
                            format!("{}. {name} · {current}", n + 1)
                        };
                        let mut checked = *member == Some(id);
                        if ui
                            .checkbox(&mut checked, label)
                            .on_hover_text(tab.path.display())
                            .changed()
                        {
                            *member = checked.then_some(id);
                        }
                    }
                });
        } else {
            ui.label(text!("Выберите группу или создайте новую."));
        }
        ui.weak(text!(
            "Пустые группы исчезнут при сохранении. Вкладки останутся открытыми."
        ));
        if let Some(issue) = self.issue(pane) {
            ui.colored_label(colors.error, issue);
        }
    }
}

impl Color {
    const ALL: [Self; 6] = [
        Self::Blue,
        Self::Teal,
        Self::Purple,
        Self::Peach,
        Self::Green,
        Self::Yellow,
    ];

    pub(super) fn tint(self, palette: Palette) -> egui::Color32 {
        match self {
            Self::Blue => palette.blue,
            Self::Teal => palette.teal,
            Self::Purple => palette.mauve,
            Self::Peach => palette.peach,
            Self::Green => palette.success,
            Self::Yellow => palette.yellow,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Blue => text!("Синий"),
            Self::Teal => text!("Бирюзовый"),
            Self::Purple => text!("Фиолетовый"),
            Self::Peach => text!("Персиковый"),
            Self::Green => text!("Зелёный"),
            Self::Yellow => text!("Жёлтый"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tab_groups::tests::sample;

    #[test]
    fn drafts_apply_together_preserve_active_and_never_close_tabs() {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let mut pane = sample(root.path(), &ctx);
        pane.select_tab(1);
        pane.tab_mut().filter = "work".into();
        let ids: Vec<_> = pane.tabs.iter().map(|t| t.id).collect();
        let mut draft = Editor::new(0, &pane, ids[0]).unwrap();
        assert!(!draft.valid(&pane));
        draft.groups[0].name = "  Project  ".into();
        draft.groups[0].color = Color::Purple;
        draft.groups[0].collapsed = true;
        draft.members[2].1 = draft.selected;
        assert!(draft.valid(&pane));
        assert!(pane.groups.is_empty());
        draft.save(&mut pane);
        assert_eq!(pane.groups[0].name, "Project");
        assert_eq!(pane.groups[0].color, Color::Purple);
        assert!(pane.groups[0].collapsed);
        assert_eq!(pane.tabs[0].id, ids[0]);
        assert_eq!(pane.tabs[1].id, ids[2]);
        assert_eq!(pane.tab().id, ids[1]);
        assert_eq!(pane.tab().filter, "work");
        let mut rename = Editor::new(0, &pane, ids[2]).unwrap();
        rename.groups[0].name = "New name".into();
        rename.groups[0].color = Color::Teal;
        rename.save(&mut pane);
        assert_eq!(pane.groups[0].name, "New name");
        assert_eq!(pane.groups[0].color, Color::Teal);
        let mut draft = Editor::new(0, &pane, ids[0]).unwrap();
        draft.remove(draft.selected.unwrap());
        draft.save(&mut pane);
        assert!(pane.groups.is_empty());
        assert!(pane.tabs.iter().all(|t| t.group.is_none()));
        assert_eq!(pane.tab().id, ids[1]);
        assert_eq!(pane.tabs.len(), ids.len());
        assert!(ids.iter().all(|id| pane.tabs.iter().any(|t| t.id == *id)));
        assert!(pane.closed_tabs.is_empty());
    }

    #[test]
    fn reject_canonical_duplicates_control_characters_and_stale_edits() {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let mut pane = sample(root.path(), &ctx);
        let mut draft = Editor::new(1, &pane, pane.tab().id).unwrap();
        draft.groups[0].name = "Café".into();
        draft.members[1].1 = draft.selected;
        draft.create();
        for name in ["Cafe\u{301}", "   ", "a\nb", "  CAFÉ "] {
            draft.groups[1].name = name.into();
            assert!(!draft.valid(&pane));
        }
        draft.groups[1].name = "Second".into();
        assert!(draft.valid(&pane));
        pane.tabs.swap(1, 2);
        assert!(!draft.valid(&pane));
        draft.save(&mut pane);
        assert!(pane.groups.is_empty());
        assert!(pane.tabs.iter().all(|tab| tab.group.is_none()));
    }
}
