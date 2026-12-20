use super::state::Sort;
use crate::operations::TransferError;
use crate::vfs::{FileEntry, Location};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, Range};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

// Poll only displayed directories. Wait from completion to bound work on slow
// filesystems, and poll SFTP less frequently to limit network traffic.
pub(super) const AUTO_REFRESH_INTERVAL: Duration = Duration::from_secs(2);

pub(super) const SFTP_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectoryLoadMode {
    Progressive,
    Reload,
    Automatic,
}

#[derive(Clone)]
pub(super) enum FolderVisit {
    Unseen,
    CountOnOpen,
    SharedOpen(Rc<Cell<bool>>),
    Recorded,
}

pub(super) enum DirectoryRead {
    Batch(Vec<FileEntry>),
    Finished(Result<Option<Vec<FileEntry>>, TransferError>),
    Archive(Result<(Arc<crate::archive::Index>, Vec<FileEntry>), TransferError>),
}

pub(super) struct DirectoryLoad {
    pub(super) receiver: Receiver<DirectoryRead>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) mode: DirectoryLoadMode,
}

impl DirectoryLoad {
    pub(super) fn channel(mode: DirectoryLoadMode) -> (SyncSender<DirectoryRead>, Self) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let load = Self {
            receiver,
            cancelled: Arc::new(AtomicBool::new(false)),
            mode,
        };
        (sender, load)
    }
}

impl Drop for DirectoryLoad {
    fn drop(&mut self) {
        // The receiver also closes, unblocking a producer waiting to send.
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

pub(super) fn send_progressive_listing(
    read: impl FnOnce(&mut dyn FnMut(FileEntry)) -> Result<(), TransferError>,
    send: impl Fn(DirectoryRead) -> bool,
) {
    const BATCH_SIZE: usize = 1024;
    const BATCH_INTERVAL: Duration = Duration::from_millis(40);
    let mut batch = Vec::new();
    let mut last_batch = None;
    let result = read(&mut |entry| {
        batch.push(entry);
        // Publish the first entry immediately even if the next read stalls.
        if batch.len() == BATCH_SIZE
            || last_batch.is_none_or(|at: Instant| at.elapsed() >= BATCH_INTERVAL)
        {
            send(DirectoryRead::Batch(std::mem::take(&mut batch)));
            last_batch = Some(Instant::now());
        }
    });
    if batch.is_empty() || send(DirectoryRead::Batch(batch)) {
        send(DirectoryRead::Finished(result.map(|()| None)));
    }
}

#[derive(Default)]
pub(super) struct DirectoryEntries {
    files: Vec<FileEntry>,
    // The root stays at the front. Each subsequent slice holds one complete
    // sibling group. Its parent index always belongs to an earlier slice.
    children: Vec<(usize, Range<usize>)>,
    view: RefCell<DirectoryView>,
}

impl Deref for DirectoryEntries {
    type Target = [FileEntry];

    fn deref(&self) -> &Self::Target {
        &self.files
    }
}

#[derive(Default)]
struct DirectoryView {
    folded_names: Vec<Option<Box<str>>>,
    // Unmatched ancestors explain where a match lives. Bulk selection must
    // never turn a filtered file operation into a recursive directory operation.
    context: HashSet<usize>,
    query: Option<ViewQuery>,
    scanned: usize,
    rows: Rc<Vec<usize>>,
}

struct ViewQuery {
    hidden: bool,
    filter: String,
    sort: Sort,
    descending: bool,
}

impl ViewQuery {
    fn same_keys(&self, before: &FileEntry, after: &FileEntry) -> bool {
        // The name also determines filtering, hidden status and tie-breaking.
        before.name == after.name
            && before.is_dir == after.is_dir
            && match self.sort {
                Sort::Name => true,
                Sort::Size => before.size == after.size,
                Sort::Modified => before.modified == after.modified,
            }
    }
}

impl DirectoryEntries {
    pub(super) fn replace(&mut self, files: Vec<FileEntry>) {
        let view = self.view.get_mut();
        if self.children.is_empty()
            && let Some(query) = &view.query
            && self.files.len() == files.len()
            && self
                .files
                .iter()
                .zip(&files)
                .all(|(a, b)| query.same_keys(a, b))
        {
            // Reuse the order, but detach outstanding selection scans and weak
            // preview references. Identical sort keys can hide new file identities.
            Rc::make_mut(&mut view.rows);
        } else {
            *view = DirectoryView::default();
        }
        self.children.clear();
        self.files = files;
    }

    pub(super) fn root_len(&self) -> usize {
        self.children.first().map_or(self.len(), |(_, r)| r.start)
    }

    pub(super) fn context_only(&self, index: usize) -> bool {
        !self.children.is_empty() && self.view.borrow().context.contains(&index)
    }

    pub(super) fn exclude_context(&self, paths: &mut std::collections::BTreeSet<Location>) {
        for &i in &self.view.borrow().context {
            paths.remove(&self[i].path);
        }
    }

    pub(super) fn cached_path(&self, position: usize) -> Option<Location> {
        let view = self.view.borrow();
        Some(self[*view.rows.get(position)?].path.clone())
    }

    /// Keep a large tree's cached order when polling merely updates metadata.
    /// No other sibling group needs to move or be sorted again in this case.
    pub(super) fn refresh_group(
        &mut self,
        parent: Option<&Location>,
        files: Vec<FileEntry>,
    ) -> Result<(), Vec<FileEntry>> {
        let range = match parent {
            None => 0..self.root_len(),
            Some(path) => self
                .children
                .iter()
                .find(|(i, _)| &self.files[*i].path == path)
                .map_or(0..0, |(_, range)| range.clone()),
        };
        let view = self.view.get_mut();
        if range.len() != files.len()
            || !self.files[range.clone()].iter().zip(&files).all(|(a, b)| {
                a.path == b.path
                    && a.is_dir == b.is_dir
                    && a.is_symlink == b.is_symlink
                    && a.is_application() == b.is_application()
                    && view.query.as_ref().is_none_or(|q| q.same_keys(a, b))
            })
        {
            return Err(files);
        }
        Rc::make_mut(&mut view.rows);
        for (old, new) in self.files[range].iter_mut().zip(files) {
            *old = new;
        }
        Ok(())
    }

    /// Move the existing child lists out without cloning entries. Only paths
    /// reachable through the new parent listings will be reattached.
    pub(super) fn take_children(&mut self) -> HashMap<Location, Vec<FileEntry>> {
        let mut lists = HashMap::with_capacity(self.children.len());
        while let Some((parent, range)) = self.children.pop() {
            let entries = self.files.split_off(range.start);
            lists.insert(self.files[parent].path.clone(), entries);
        }
        *self.view.get_mut() = DirectoryView::default();
        lists
    }

    pub(super) fn attach(&mut self, parent: usize, files: Vec<FileEntry>) {
        if files.is_empty() {
            return;
        }
        let start = self.len();
        self.files.extend(files);
        self.children.push((parent, start..self.len()));
        *self.view.get_mut() = DirectoryView::default();
    }

    pub(super) fn extend(&mut self, files: Vec<FileEntry>) {
        self.files.extend(files);
    }

    pub(super) fn visible(
        &self,
        hidden: bool,
        filter: &str,
        sort: Sort,
        descending: bool,
    ) -> Rc<Vec<usize>> {
        let mut view = self.view.borrow_mut();
        let DirectoryView {
            folded_names,
            context,
            query,
            scanned,
            rows,
        } = &mut *view;
        if query.as_ref().is_none_or(|previous| {
            previous.hidden != hidden
                || previous.filter != filter
                || previous.sort != sort
                || previous.descending != descending
        }) {
            *query = Some(ViewQuery {
                hidden,
                filter: filter.into(),
                sort,
                descending,
            });
            *scanned = 0;
            context.clear();
            if let Some(rows) = Rc::get_mut(rows) {
                rows.clear();
            } else {
                *rows = Rc::default();
            }
        }
        if *scanned == self.len() {
            return rows.clone();
        }

        let filter = filter.to_lowercase();
        if sort == Sort::Name || !filter.is_empty() {
            folded_names.extend(self[folded_names.len()..].iter().map(|entry| {
                let name = &entry.name;
                if name.is_ascii() && !name.bytes().any(|byte| byte.is_ascii_uppercase()) {
                    return None;
                }
                let folded = name.to_lowercase();
                (folded != *name).then(|| folded.into_boxed_str())
            }));
        }
        let folded_name =
            |index: usize| folded_names[index].as_deref().unwrap_or(&self[index].name);
        let indices = Rc::make_mut(rows);
        let matches = |index: usize| filter.is_empty() || folded_name(index).contains(&filter);
        let shown = |index: usize| hidden || !self[index].name.starts_with('.');
        let compare = |&a: &usize, &b: &usize| {
            self[b].is_dir.cmp(&self[a].is_dir).then_with(|| {
                let order = match sort {
                    Sort::Name => folded_name(a).cmp(folded_name(b)),
                    Sort::Size => self[a].size.cmp(&self[b].size),
                    Sort::Modified => self[a].modified.cmp(&self[b].modified),
                }
                .then_with(|| self[a].name.cmp(&self[b].name));
                if descending {
                    order.reverse()
                } else {
                    order
                }
            })
        };
        if self.children.is_empty() {
            let previous_len = indices.len();
            indices.extend((*scanned..self.len()).filter(|&i| shown(i) && matches(i)));
            if indices.len() != previous_len {
                // Stable sorting preserves enumeration order for identical keys.
                indices.sort_by(compare);
            }
        } else {
            // Work from leaves up so a filter keeps the ancestors of matches.
            // Emit pre-order iteratively even for very deep directory trees.
            let mut groups = HashMap::with_capacity(self.children.len());
            let siblings = |range: Range<usize>, groups: &HashMap<usize, Vec<usize>>| {
                let mut group: Vec<_> = range
                    .filter(|&i| shown(i) && (matches(i) || groups.contains_key(&i)))
                    .collect();
                group.sort_by(compare);
                group
            };
            for (parent, range) in self.children.iter().rev() {
                let group = siblings(range.clone(), &groups);
                if !group.is_empty() {
                    if !matches(*parent) {
                        context.insert(*parent);
                    }
                    groups.insert(*parent, group);
                }
            }
            let mut stack = siblings(0..self.root_len(), &groups);
            stack.reverse();
            while let Some(index) = stack.pop() {
                indices.push(index);
                if let Some(children) = groups.remove(&index) {
                    stack.extend(children.into_iter().rev());
                }
            }
        }
        *scanned = self.len();
        rows.clone()
    }
}
