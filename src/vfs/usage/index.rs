//! The scan owns one copy of each basename. Paths are assembled only for the
//! active directory, visible rows, errors and duplicate hard links.
use super::{Analysis, Coverage, Issue, Kind, NodeId};
use std::{
    borrow::Cow,
    cmp::Reverse,
    ffi::OsStr,
    ops::{Deref, Range},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

pub(crate) struct Node {
    name: Range<usize>,
    pub(crate) kind: Kind,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Children,
    pub(crate) allocated: u64,
    pub(crate) own_blocks: u64,
    pub(crate) logical: u64,
    pub(crate) hard_link: bool,
    pub(crate) issue: Option<Issue>,
    pub(crate) coverage: Coverage,
}

// Only non-empty folders need a row list and branch indexes. The first
// three ranked files are cached so displaying Tree never filters the volume.
struct Branch {
    ids: Box<[NodeId]>,
    descendants: Range<NodeId>,
    largest: [NodeId; 3],
}

#[derive(Default)]
pub(crate) struct Children(Option<Box<Branch>>);

impl Deref for Children {
    type Target = [NodeId];

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().map_or(&[], |b| &b.ids)
    }
}

impl<'a> IntoIterator for &'a Children {
    type Item = &'a NodeId;
    type IntoIter = std::slice::Iter<'a, NodeId>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Node {
    pub(super) fn new(name: Range<usize>, kind: Kind, parent: Option<NodeId>) -> Self {
        Self {
            name,
            kind,
            parent,
            children: Children::default(),
            allocated: 0,
            own_blocks: 0,
            logical: 0,
            hard_link: false,
            issue: None,
            coverage: Coverage::Unavailable,
        }
    }

    pub(super) fn close_branch(&mut self, end: usize) {
        if let Some(b) = &mut self.children.0 {
            b.descendants.end = end;
        }
    }

    #[cfg(test)]
    pub(crate) fn sample(
        kind: Kind,
        parent: Option<NodeId>,
        children: Vec<NodeId>,
        allocated: u64,
    ) -> Self {
        let mut node = Self::new(0..0, kind, parent);
        node.allocated = allocated;
        node.coverage = Coverage::Complete;
        node.children.0 = Some(Box::new(Branch {
            ids: children.into_boxed_slice(),
            descendants: 0..0,
            largest: [0; 3],
        }));
        node
    }
}

impl Analysis {
    pub(crate) fn name(&self, node: &Node) -> &OsStr {
        OsStr::from_bytes(&self.names[node.name.clone()])
    }

    pub(crate) fn path(&self, mut id: NodeId) -> PathBuf {
        let mut components = Vec::new();
        while let Some(parent) = self.nodes[id].parent {
            components.push(self.name(&self.nodes[id]));
            id = parent;
        }
        components.into_iter().rev().collect()
    }

    pub(crate) fn files_in(&self, folder: NodeId) -> Cow<'_, [NodeId]> {
        if folder == 0 {
            return Cow::Borrowed(&self.files);
        }
        let Some(branch) = &self.nodes[folder].children.0 else {
            return Cow::Borrowed(&[]);
        };
        if branch.descendants.len() == branch.ids.len() {
            // Leaf folders are already in display order. Avoid scanning the
            // entire file ranking to display a handful of local files.
            return Cow::Owned(
                branch
                    .ids
                    .iter()
                    .copied()
                    .filter(|&id| {
                        let node = &self.nodes[id];
                        node.kind == Kind::File && !node.hard_link
                    })
                    .collect(),
            );
        }
        // A depth-first walk emits every descendant in one contiguous span.
        // No path reconstruction or filesystem work is needed here.
        Cow::Owned(
            self.files
                .iter()
                .copied()
                .filter(|id| branch.descendants.contains(id))
                .collect(),
        )
    }

    pub(crate) fn largest_three(&self, folder: NodeId) -> &[NodeId] {
        let Some(branch) = &self.nodes[folder].children.0 else {
            return &[];
        };
        // Zero is the root, never a file.
        let end = branch.largest.iter().position(|&id| id == 0).unwrap_or(3);
        &branch.largest[..end]
    }

    pub(super) fn add_children(&mut self, folder: NodeId, start: NodeId) {
        let end = self.nodes.len();
        if start == end {
            return;
        }
        let mut ids: Vec<_> = (start..end).collect();
        ids.sort_unstable_by(|&a, &b| self.name(&self.nodes[a]).cmp(self.name(&self.nodes[b])));
        self.nodes[folder].children.0 = Some(Box::new(Branch {
            ids: ids.into_boxed_slice(),
            descendants: start..end,
            largest: [0; 3],
        }));
    }

    pub(super) fn index(&mut self) {
        // Preserve the lexical path tie-breaker with one iterative walk in
        // basename order and stable size sorts. This also handles deep trees.
        let nodes = &mut self.nodes;
        let mut stack = vec![0];
        while let Some(id) = stack.pop() {
            let node = &nodes[id];
            if node.kind == Kind::File && !node.hard_link {
                self.files.push(id);
            }
            stack.extend(node.children.iter().rev().copied());
            if matches!(node.issue, Some(Issue::Failure(_))) {
                self.issues += 1;
                if self.issue_examples.len() < 4 {
                    self.issue_examples.push(id);
                }
            }
        }
        drop(stack);
        for id in (0..nodes.len()).rev() {
            if let Some(mut branch) = nodes[id].children.0.take() {
                branch
                    .ids
                    .sort_by_key(|&child| Reverse(nodes[child].allocated));
                nodes[id].children.0 = Some(branch);
            }
            if let Some(parent) = nodes[id].parent {
                nodes[parent].allocated =
                    nodes[parent].allocated.saturating_add(nodes[id].allocated);
                if nodes[id].coverage != Coverage::Complete {
                    nodes[parent].coverage = Coverage::Partial;
                }
            }
        }
        if self.files.len() == nodes.len() - 1 {
            self.files.copy_from_slice(&nodes[0].children);
        } else {
            self.files.sort_by_key(|&id| Reverse(nodes[id].allocated));
        }
        for &id in &self.files {
            let mut parent = nodes[id].parent;
            while let Some(folder) = parent {
                let branch = nodes[folder]
                    .children
                    .0
                    .as_mut()
                    .expect("a parent has children");
                let Some(slot) = branch.largest.iter_mut().find(|i| **i == 0) else {
                    // This folder and all of its ancestors already have three larger files.
                    break;
                };
                *slot = id;
                parent = nodes[folder].parent;
            }
        }
    }
}
