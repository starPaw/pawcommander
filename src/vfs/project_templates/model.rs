use crate::name_match::normalize;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const MAX_NODES: usize = 128;
pub(crate) const MAX_TEXT: usize = 64 * 1024;
const MAX_TREE: usize = 256 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_SAVED: usize = 16;
const MAX_LIBRARY: usize = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Template {
    pub(crate) title: String,
    pub(crate) nodes: Vec<Node>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Node {
    pub(crate) parent: usize,
    pub(crate) name: String,
    pub(crate) body: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Issue {
    Name(String),
    Duplicate(String),
    Structure,
    Text,
    Title,
    Library,
}

fn validate(name: &str) -> Result<(), Issue> {
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.len() > 255
        || name.contains(['/', '\\', ':'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err(Issue::Name(name.chars().take(96).collect()));
    }
    Ok(())
}

impl Template {
    pub(crate) fn starter() -> Self {
        Self {
            title: String::new(),
            nodes: vec![
                Node {
                    parent: 0,
                    name: "{name}".into(),
                    body: None,
                },
                Node {
                    parent: 0,
                    name: "src".into(),
                    body: None,
                },
                Node {
                    parent: 0,
                    name: "README.md".into(),
                    body: Some("# {name}\n\n{date}\n".into()),
                },
                Node {
                    parent: 0,
                    name: "notes-{date}.txt".into(),
                    body: Some("{name}\n{date}\n".into()),
                },
            ],
        }
    }

    pub(crate) fn children(&self, parent: usize) -> impl Iterator<Item = usize> + '_ {
        (parent + 1..self.nodes.len()).filter(move |&i| self.nodes[i].parent == parent)
    }

    pub(crate) fn order(&self) -> Vec<(usize, usize)> {
        fn walk(template: &Template, out: &mut Vec<(usize, usize)>, index: usize, depth: usize) {
            out.push((index, depth));
            for child in template.children(index) {
                walk(template, out, child, depth + 1);
            }
        }
        let mut order = Vec::with_capacity(self.nodes.len());
        walk(self, &mut order, 0, 0);
        order
    }

    pub(crate) fn append(&mut self, selected: usize, file: bool) -> Option<usize> {
        if self.nodes.len() >= MAX_NODES {
            return None;
        }
        let node = self.nodes.get(selected)?;
        let parent = if node.body.is_some() {
            node.parent
        } else {
            selected
        };
        self.nodes.push(Node {
            parent,
            name: String::new(),
            body: file.then(String::new),
        });
        Some(self.nodes.len() - 1)
    }

    pub(crate) fn remove(&mut self, index: usize) -> usize {
        if index == 0 || index >= self.nodes.len() {
            return 0;
        }
        let parent = self.nodes[index].parent;
        let mut remap = vec![None; self.nodes.len()];
        remap[0] = Some(0);
        let mut kept = Vec::new();
        for (i, mut node) in self.nodes.drain(..).enumerate() {
            if i != index
                && let Some(parent) = remap[node.parent]
            {
                node.parent = parent;
                remap[i] = Some(kept.len());
                kept.push(node);
            }
        }
        self.nodes = kept;
        parent
    }

    fn check(&self) -> Result<usize, Issue> {
        if self.nodes.is_empty()
            || self.nodes.len() > MAX_NODES
            || self.nodes[0].parent != 0
            || self.nodes[0].body.is_some()
        {
            return Err(Issue::Structure);
        }
        let mut keys = BTreeSet::new();
        let mut depth = [0; MAX_NODES];
        let mut size = self.title.len();
        for (i, node) in self.nodes.iter().enumerate() {
            validate(&node.name)?;
            if i > 0 {
                if node.parent >= i || self.nodes[node.parent].body.is_some() {
                    return Err(Issue::Structure);
                }
                depth[i] = depth[node.parent] + 1;
                if depth[i] > MAX_DEPTH {
                    return Err(Issue::Structure);
                }
                if !keys.insert((node.parent, normalize(&node.name).into_owned())) {
                    return Err(Issue::Duplicate(node.name.clone()));
                }
            }
            size += node.name.len();
            if let Some(text) = &node.body {
                if text.len() > MAX_TEXT || text.contains('\0') {
                    return Err(Issue::Text);
                }
                size += text.len();
            }
            if size > MAX_TREE {
                return Err(Issue::Text);
            }
        }
        Ok(size)
    }

    pub(crate) fn render(&self, name: &str, date: &str) -> Result<Self, Issue> {
        self.check()?;
        validate(name)?;
        validate(date)?;
        let mut rendered = self.clone();
        let mut remaining = MAX_TREE;
        for node in &mut rendered.nodes {
            node.name = expand(&node.name, name, date, 255)
                .ok_or_else(|| Issue::Name(node.name.clone()))?;
            if let Some(body) = &mut node.body {
                *body = expand(body, name, date, MAX_TEXT.min(remaining)).ok_or(Issue::Text)?;
                remaining -= body.len();
            }
        }
        rendered.check()?;
        Ok(rendered)
    }
}

/// One pass keeps a placeholder inside the user-supplied project name literal.
fn expand(mut input: &str, name: &str, date: &str, limit: usize) -> Option<String> {
    let mut result = String::new();
    while let Some((head, tail)) = input.split_once('{') {
        result.push_str(head);
        let (part, rest) = if let Some(rest) = tail.strip_prefix("{name}}") {
            ("{name}", rest)
        } else if let Some(rest) = tail.strip_prefix("{date}}") {
            ("{date}", rest)
        } else if let Some(rest) = tail.strip_prefix("name}") {
            (name, rest)
        } else if let Some(rest) = tail.strip_prefix("date}") {
            (date, rest)
        } else {
            ("{", tail)
        };
        result.push_str(part);
        if result.len() > limit {
            return None;
        }
        input = rest;
    }
    result.push_str(input);
    (result.len() <= limit).then_some(result)
}

#[derive(Default)]
pub(crate) struct Library {
    entries: Vec<Template>,
    damaged: bool,
    /// One in-memory editor draft. Only explicitly saved entries go to disk.
    pub(crate) draft: Option<(Template, String)>,
}

impl Library {
    pub(crate) fn load(value: Option<&str>) -> Self {
        let Some(value) = value else {
            return Self::default();
        };
        let parse = || {
            if value.len() > 8 * MAX_LIBRARY {
                return None;
            }
            let stored: Vec<Template> = ron::from_str(value).ok()?;
            let mut result = Self::default();
            for entry in stored {
                result.save(&entry, false).ok()?;
            }
            Some(result)
        };
        parse().unwrap_or_else(|| Self {
            damaged: true,
            ..Self::default()
        })
    }

    pub(crate) fn saved(&self) -> Option<String> {
        if self.damaged {
            return None;
        }
        ron::to_string(&self.entries).ok()
    }

    pub(crate) fn damaged(&self) -> bool {
        self.damaged
    }
    pub(crate) fn entries(&self) -> &[Template] {
        &self.entries
    }

    pub(crate) fn find(&self, title: &str) -> Option<usize> {
        let target = normalize(title.trim());
        self.entries
            .iter()
            .position(|entry| normalize(&entry.title) == target)
    }

    pub(crate) fn save(&mut self, template: &Template, replace: bool) -> Result<usize, Issue> {
        if self.damaged {
            return Err(Issue::Library);
        }
        let mut value = template.clone();
        value.title = value.title.trim().to_owned();
        if value.title.is_empty()
            || value.title.chars().count() > 80
            || value.title.chars().any(char::is_control)
        {
            return Err(Issue::Title);
        }
        let mut bytes = value.check()?;
        let index = self.find(&value.title).unwrap_or(self.entries.len());
        if index >= MAX_SAVED || index < self.entries.len() && !replace {
            return Err(Issue::Library);
        }
        for (i, entry) in self.entries.iter().enumerate() {
            if i != index {
                bytes += entry.check()?;
            }
        }
        if bytes > MAX_LIBRARY {
            return Err(Issue::Library);
        }
        if index == self.entries.len() {
            self.entries.push(value);
        } else {
            self.entries[index] = value;
        }
        Ok(index)
    }

    pub(crate) fn remove(&mut self, index: usize) {
        self.entries.remove(index);
    }
}

#[cfg(test)]
mod tests;
