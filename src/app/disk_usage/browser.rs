//! Presentation state for one completed (possibly partial) scan.
use super::{Analysis, Coverage, Kind, Node, NodeId};
use std::{cell::OnceCell, collections::HashSet};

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

// A run points into the worker's sorted children. Opening a group with millions
// of adjacent files adds one run, not a second array of file IDs or row objects.
enum Source {
    Children { parent: NodeId, first: usize },
    Header(Entry),
}

struct Run {
    start: usize,
    depth: usize,
    source: Source,
}

#[derive(Default)]
pub(super) struct Rows {
    runs: Vec<Run>,
    len: usize,
}

impl Rows {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn get(&self, analysis: &Analysis, index: usize) -> Row {
        let run = &self.runs[self.runs.partition_point(|run| run.start <= index) - 1];
        let entry = match run.source {
            Source::Children { parent, first } => {
                Entry::Node(analysis.nodes[parent].children[first + (index - run.start)])
            }
            Source::Header(entry) => entry,
        };
        Row {
            entry,
            depth: run.depth,
        }
    }

    pub fn position(&self, analysis: &Analysis, id: NodeId) -> Option<usize> {
        let parent = analysis.nodes[id].parent?;
        let index = child_index(analysis, parent, id)?;
        self.runs.iter().enumerate().find_map(|(i, run)| {
            let Source::Children {
                parent: owner,
                first,
            } = run.source
            else {
                return None;
            };
            let end = self.runs.get(i + 1).map_or(self.len, |next| next.start);
            let row = run.start + index.checked_sub(first)?;
            (owner == parent && row < end).then_some(row)
        })
    }

    fn push(&mut self, depth: usize, source: Source) {
        let start = self.len;
        self.len += 1;
        if let Source::Children { parent, first } = source
            && let Some(previous) = self.runs.last()
            && let Source::Children {
                parent: owner,
                first: offset,
            } = previous.source
            && owner == parent
            && previous.depth == depth
            && offset + (start - previous.start) == first
        {
            return;
        }
        self.runs.push(Run {
            start,
            depth,
            source,
        });
    }
}

pub(super) struct Column {
    pub folder: NodeId,
    rows: OnceCell<Rows>,
}

#[derive(Default)]
pub(super) struct Browser {
    pub folder: NodeId,
    pub trail: Vec<NodeId>,
    pub selected: Option<NodeId>,
    pub columns: Vec<Column>,
    tree: OnceCell<Rows>,
    files: OnceCell<Vec<NodeId>>,
    pub expanded: HashSet<NodeId>,
    pub groups: HashSet<(NodeId, Group)>,
}

fn group(analysis: &Analysis, node: &Node, total: u64) -> Option<Group> {
    if node.issue.is_some() || node.coverage != Coverage::Complete {
        return None;
    }
    if analysis.name(node).as_encoded_bytes().starts_with(b".") {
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

// The worker orders siblings by decreasing allocation, then increasing name.
fn child_index(analysis: &Analysis, parent: NodeId, child: NodeId) -> Option<usize> {
    let target = &analysis.nodes[child];
    analysis.nodes[parent]
        .children
        .binary_search_by(|&id| {
            let node = &analysis.nodes[id];
            target
                .allocated
                .cmp(&node.allocated)
                .then_with(|| analysis.name(node).cmp(analysis.name(target)))
        })
        .ok()
}

impl Browser {
    pub fn new(analysis: &Analysis) -> Self {
        let mut browser = Self::default();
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
        child_index(analysis, self.folder, self.branch(analysis, id)?)
    }

    pub fn files<'a>(&'a self, analysis: &'a Analysis) -> &'a [NodeId] {
        if self.folder == 0 {
            &analysis.files
        } else {
            self.files
                .get_or_init(|| analysis.files_in(self.folder).into_owned())
        }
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
        self.trail.clear();
        self.trail.extend(std::iter::successors(Some(id), |&id| {
            analysis.nodes[id].parent
        }));
        self.trail.reverse();
        self.files.take();
        self.tree.take();
        let mut previous = std::mem::take(&mut self.columns);
        let mut folder = Some(id);
        while let Some(parent) = folder {
            let mut column = previous
                .iter()
                .position(|c| c.folder == parent)
                .map(|index| previous.swap_remove(index))
                .unwrap_or_else(|| Column {
                    folder: parent,
                    rows: OnceCell::new(),
                });
            if let Some(child) = self.columns.last()
                && let Some(kind) = group(
                    analysis,
                    &analysis.nodes[child.folder],
                    analysis.nodes[parent].allocated,
                )
                && self.groups.insert((parent, kind))
            {
                column.rows.take();
            }
            self.columns.push(column);
            if self.columns.len() == 3 {
                break;
            }
            folder = analysis.nodes[parent].parent;
        }
        self.columns.reverse();
    }

    pub fn reveal(&mut self, analysis: &Analysis, file: NodeId) {
        let node = &analysis.nodes[file];
        let Some(parent) = node.parent else { return };
        self.open(analysis, parent);
        if let Some(kind) = group(analysis, node, analysis.nodes[parent].allocated)
            && self.groups.insert((parent, kind))
        {
            self.columns.last_mut().unwrap().rows.take();
        }
        self.selected = Some(file);
    }

    pub fn toggle(&mut self, entry: Entry) {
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
                if let Some(column) = self.columns.iter_mut().find(|c| c.folder == parent) {
                    column.rows.take();
                }
            }
        }
        self.tree.take();
    }

    pub fn rows<'a>(&'a self, analysis: &Analysis, column: &'a Column, tree: bool) -> &'a Rows {
        if tree && !self.expanded.is_empty() {
            self.tree
                .get_or_init(|| self.list(analysis, self.folder, true))
        } else {
            column
                .rows
                .get_or_init(|| self.list(analysis, column.folder, false))
        }
    }

    fn list(&self, analysis: &Analysis, folder: NodeId, tree: bool) -> Rows {
        let mut rows = Rows::default();
        let mut stack = vec![Frame::new(folder, 0)];
        while let Some(frame) = stack.last_mut() {
            let Some((depth, source)) = frame.next(analysis, &self.groups) else {
                stack.pop();
                continue;
            };
            if tree && let Source::Children { parent, first } = source {
                let child = analysis.nodes[parent].children[first];
                if !analysis.nodes[child].children.is_empty() && self.expanded.contains(&child) {
                    stack.push(Frame::new(child, depth + 1));
                }
            }
            rows.push(depth, source);
        }
        rows
    }
}

#[derive(Default)]
struct Total {
    count: usize,
    bytes: u64,
    first: usize,
}

// The first pass yields ordinary rows and counts both groups. Only expanded
// groups require a second pass. The stack holds one cursor per open ancestor.
struct Frame {
    parent: NodeId,
    depth: usize,
    at: usize,
    showing: Option<Group>,
    small: Total,
    hidden: Total,
}

impl Frame {
    fn new(parent: NodeId, depth: usize) -> Self {
        Self {
            parent,
            depth,
            at: 0,
            showing: None,
            small: Total::default(),
            hidden: Total::default(),
        }
    }

    fn next(
        &mut self,
        analysis: &Analysis,
        groups: &HashSet<(NodeId, Group)>,
    ) -> Option<(usize, Source)> {
        let parent = self.parent;
        let folder = &analysis.nodes[parent];
        loop {
            while let Some(&id) = folder.children.get(self.at) {
                let first = self.at;
                self.at += 1;
                let child = &analysis.nodes[id];
                let kind = group(analysis, child, folder.allocated);
                if kind == self.showing {
                    return Some((
                        self.depth + usize::from(kind.is_some()),
                        Source::Children { parent, first },
                    ));
                }
                if self.showing.is_none() {
                    let total = if kind == Some(Group::Small) {
                        &mut self.small
                    } else {
                        &mut self.hidden
                    };
                    if total.count == 0 {
                        total.first = first;
                    }
                    total.count += 1;
                    total.bytes = total.bytes.saturating_add(child.allocated);
                }
            }
            let (kind, total) = match self.showing {
                None => (Group::Small, &self.small),
                Some(Group::Small) => (Group::Hidden, &self.hidden),
                Some(Group::Hidden) => return None,
            };
            self.showing = Some(kind);
            if total.count == 0 {
                continue;
            }
            if kind == Group::Small && total.count == 1 {
                return Some((
                    self.depth,
                    Source::Children {
                        parent,
                        first: total.first,
                    },
                ));
            }
            if groups.contains(&(parent, kind)) {
                self.at = total.first;
            }
            return Some((
                self.depth,
                Source::Header(Entry::Group {
                    parent,
                    kind,
                    bytes: total.bytes,
                    count: total.count,
                }),
            ));
        }
    }
}
