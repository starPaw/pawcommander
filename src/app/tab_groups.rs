//! Group IDs are local to a pane. A group never owns a Tab or controls its lifetime.
mod editor;
mod strip;
#[cfg(test)]
mod tests;

use super::dialogs::Dialog;
use super::tabs::{Pane, Tab};
use super::PawCommander;
use crate::name_match::normalize;
pub(super) use editor::Editor;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
pub(super) use strip::Strip;

const MAX_NAME: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Color {
    Teal,
    Purple,
    Peach,
    Green,
    Yellow,
    #[default]
    #[serde(other)]
    Blue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Group {
    id: u64,
    name: String,
    #[serde(default)]
    color: Color,
    #[serde(default)]
    collapsed: bool,
}

impl Group {
    fn valid_name(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.chars().count() <= MAX_NAME
            && !self.name.chars().any(char::is_control)
    }
}

#[derive(Clone)]
pub(super) enum Operation {
    Edit(u64),
    RemoveTab(u64),
    Toggle(u64),
    Ungroup(u64),
}

impl PawCommander {
    pub(super) fn tab_group_action(&mut self, pane: usize, op: Operation, ctx: &egui::Context) {
        if self.dialog.is_some() || self.conflict_open() {
            return;
        }
        let target = &mut self.panes[pane];
        match op {
            Operation::Edit(id) => {
                let Some(editor) = Editor::new(pane, target, id) else {
                    return;
                };
                self.remember_dialog_file_focus(ctx);
                self.dialog = Some(Dialog::TabGroups(Box::new(editor)));
                self.dialog_focus = true;
            }
            Operation::RemoveTab(id) => {
                if let Some(tab) = target.tabs.iter_mut().find(|t| t.id == id) {
                    tab.group = None;
                    target.arrange_groups();
                }
            }
            Operation::Toggle(id) => {
                if let Some(group) = target.groups.iter_mut().find(|g| g.id == id) {
                    group.collapsed = !group.collapsed;
                }
            }
            Operation::Ungroup(id) => {
                target.groups.retain(|group| group.id != id);
                target.arrange_groups();
            }
        }
        ctx.request_repaint();
    }
}

impl Pane {
    pub(super) fn group(&self, tab: &Tab) -> Option<&Group> {
        let id = tab.group?;
        self.groups.iter().find(|group| group.id == id)
    }

    pub(super) fn restore_groups(&mut self, groups: Vec<Group>) {
        let used: HashSet<_> = self.tabs.iter().filter_map(|tab| tab.group).collect();
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        self.groups = groups
            .into_iter()
            .filter(|group| {
                used.contains(&group.id)
                    && group.valid_name()
                    && ids.insert(group.id)
                    && names.insert(normalize(group.name.trim()).into_owned())
            })
            .map(|mut group| {
                group.name = group.name.trim().to_owned();
                group
            })
            .collect();
        self.arrange_groups();
    }

    /// Keep a stable order within each pin partition, based on the first member.
    /// Use the selected tab's runtime ID because grouping may change its position.
    pub(super) fn arrange_groups(&mut self) {
        let used: HashSet<_> = self.tabs.iter().filter_map(|tab| tab.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
        let known: HashSet<_> = self.groups.iter().map(|g| g.id).collect();
        for closed in &mut self.closed_tabs {
            closed.group = closed.group.filter(|id| known.contains(id));
        }
        if self.groups.is_empty() {
            for tab in &mut self.tabs {
                tab.group = None;
            }
            return;
        }
        let mut first = HashMap::new();
        let mut order = HashMap::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.group = tab.group.filter(|id| known.contains(id));
            let rank = tab
                .group
                .map_or(index, |id| *first.entry((tab.pinned, id)).or_insert(index));
            order.insert(tab.id, (!tab.pinned, rank));
        }
        let active = self.tab().id;
        self.tabs.sort_by_key(|tab| order[&tab.id]);
        self.current = self.tabs.iter().position(|tab| tab.id == active).unwrap();
    }

    /// A drop between members joins the block. At its edge only an existing
    /// member stays in the group. A header is an explicit target even when folded.
    pub(super) fn group_for_drop(&self, slot: usize, tab: &Tab, same_pane: bool) -> Option<u64> {
        let member = |i: usize| {
            self.tabs
                .get(i)
                .filter(|t| t.pinned == tab.pinned)
                .and_then(|t| t.group)
        };
        let before = slot.checked_sub(1).and_then(member);
        let after = member(slot);
        if before == after {
            before
        } else if same_pane && (before == tab.group || after == tab.group) {
            tab.group
        } else {
            None
        }
    }

    pub(super) fn has_group(&self, group: u64) -> bool {
        self.groups.iter().any(|g| g.id == group)
    }
}
