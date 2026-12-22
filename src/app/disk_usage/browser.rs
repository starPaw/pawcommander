//! Presentation state for one completed (possibly partial) scan.
use super::{Analysis, Coverage, Kind, Node, NodeId};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Group {
    Hidden,
    Small,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Entry {
    Node(NodeId),
    Group {
        parent: NodeId,
        kind: Group,
        bytes: u64,
        count: usize,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub entry: Entry,
    pub depth: usize,
}

pub(super) struct Column {
    pub folder: NodeId,
    pub rows: Vec<Row>,
}

#[derive(Default)]
pub(super) struct Browser {
    pub folder: NodeId,
    pub selected: Option<NodeId>,
    pub columns: Vec<Column>,
    pub tree: Vec<Row>,
    pub files: Vec<NodeId>,
    pub expanded: HashSet<NodeId>,
    pub groups: HashSet<(NodeId, Group)>,
    // Index in the size-sorted sibling list. Avoid rescanning large folders to color each row.
    rank: Vec<usize>,
}

fn group(node: &Node, total: u64) -> Option<Group> {
    if node.issue.is_some() || node.coverage != Coverage::Complete {
        return None;
    }
    if node.path.file_name()?.as_encoded_bytes().starts_with(b".") {
        Some(Group::Hidden)
    } else if node.allocated < total / 200
        && !node.hard_link
        && matches!(node.kind, Kind::Folder | Kind::File)
    {
        Some(Group::Small)
    } else {
        None
    }
}

impl Browser {
    pub fn new(analysis: &Analysis) -> Self {
        let mut rank = vec![0; analysis.nodes.len()];
        for node in &analysis.nodes {
            for (index, &id) in node.children.iter().enumerate() {
                rank[id] = index;
            }
        }
        let mut browser = Self {
            rank,
            ..Default::default()
        };
        browser.open(analysis, 0);
        browser
    }

    pub fn branch(&self, analysis: &Analysis, mut id: NodeId) -> Option<NodeId> {
        while let Some(parent) = analysis.nodes[id].parent {
            if parent == self.folder {
                return Some(id);
            }
            id = parent;
        }
        None
    }

    pub fn color_index(&self, analysis: &Analysis, id: NodeId) -> Option<usize> {
        self.branch(analysis, id).map(|child| self.rank[child])
    }

    pub fn open(&mut self, analysis: &Analysis, id: NodeId) {
        let node = &analysis.nodes[id];
        if node.kind != Kind::Folder {
            if self.branch(analysis, id).is_none()
                && let Some(parent) = node.parent
            {
                self.open(analysis, parent);
            }
            self.selected = Some(id);
            return;
        }
        self.selected = None;
        self.folder = id;
        self.files.clear();
        self.files.extend(
            analysis
                .files
                .iter()
                .copied()
                .filter(|&file| id == 0 || analysis.nodes[file].path.starts_with(&node.path)),
        );
        let mut child = id;
        while let Some(parent) = analysis.nodes[child].parent {
            if let Some(kind) = group(&analysis.nodes[child], analysis.nodes[parent].allocated) {
                self.groups.insert((parent, kind));
            }
            child = parent;
        }
        self.refresh(analysis);
    }

    pub fn toggle(&mut self, analysis: &Analysis, entry: Entry) {
        match entry {
            Entry::Node(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
            Entry::Group { parent, kind, .. } => {
                if !self.groups.remove(&(parent, kind)) {
                    self.groups.insert((parent, kind));
                }
            }
        }
        self.refresh(analysis);
    }

    fn refresh(&mut self, analysis: &Analysis) {
        self.columns.clear();
        let mut folder = Some(self.folder);
        while let Some(id) = folder {
            let mut rows = Vec::new();
            self.list(analysis, id, 0, false, &mut rows);
            self.columns.push(Column { folder: id, rows });
            if self.columns.len() == 3 {
                break;
            }
            folder = analysis.nodes[id].parent;
        }
        self.columns.reverse();
        let mut rows = std::mem::take(&mut self.tree);
        rows.clear();
        self.list(analysis, self.folder, 0, true, &mut rows);
        self.tree = rows;
    }

    fn list(
        &self,
        analysis: &Analysis,
        parent: NodeId,
        depth: usize,
        tree: bool,
        rows: &mut Vec<Row>,
    ) {
        let node = &analysis.nodes[parent];
        let mut hidden = Vec::new();
        let mut small = Vec::new();
        let add = |id: NodeId, depth, rows: &mut Vec<Row>| {
            rows.push(Row {
                entry: Entry::Node(id),
                depth,
            });
            if tree && self.expanded.contains(&id) {
                self.list(analysis, id, depth + 1, true, rows);
            }
        };
        for &id in &node.children {
            match group(&analysis.nodes[id], node.allocated) {
                Some(Group::Hidden) => hidden.push(id),
                Some(Group::Small) => small.push(id),
                None => add(id, depth, rows),
            }
        }
        for (kind, items) in [(Group::Small, small), (Group::Hidden, hidden)] {
            if items.is_empty() {
                continue;
            }
            if kind == Group::Small && items.len() == 1 {
                add(items[0], depth, rows);
                continue;
            }
            let bytes = items.iter().fold(0u64, |sum, &id| {
                sum.saturating_add(analysis.nodes[id].allocated)
            });
            rows.push(Row {
                entry: Entry::Group {
                    parent,
                    kind,
                    bytes,
                    count: items.len(),
                },
                depth,
            });
            if self.groups.contains(&(parent, kind)) {
                for id in items {
                    add(id, depth + 1, rows);
                }
            }
        }
    }
}
