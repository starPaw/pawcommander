//! Per-tab disclosure in List view. The directory worker owns the root. A
//! separate, serial reader only visits requested branches, with a new channel
//! for every read. Dropping that channel retires even an in-flight SFTP reply.
use super::directory::{DirectoryLoad, DirectoryLoadMode, DirectoryRead};
use super::state::{FolderMode, FolderView};
use super::tabs::Tab;
use crate::vfs::{self, FileEntry, Location};
use eframe::egui;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{atomic::Ordering, mpsc};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Status<'a> {
    Closed,
    Loading,
    Open,
    Empty,
    Error(&'a str),
}

enum Branch {
    Loading,
    Ready { empty: bool },
    Error(String),
}

#[derive(Default)]
pub(super) struct InlineFolders {
    branches: BTreeMap<Location, Branch>,
    top: Option<(Location, f32)>,
    queue: VecDeque<Location>,
    reading: Option<(Location, DirectoryLoad)>,
}

fn expandable(entry: &FileEntry) -> bool {
    entry.is_dir && !entry.is_symlink && !entry.is_application() && !entry.path.is_archive()
}

impl InlineFolders {
    pub(super) fn busy(&self) -> bool {
        self.reading.is_some() || !self.queue.is_empty()
    }

    pub(super) fn requested(&self) -> bool {
        self.branches.values().any(|b| matches!(b, Branch::Loading))
    }

    fn prune(&mut self) {
        self.queue.retain(|p| self.branches.contains_key(p));
        if self
            .reading
            .as_ref()
            .is_some_and(|(path, _)| !self.branches.contains_key(path))
        {
            self.reading = None;
        }
    }

    fn read_next(&mut self, root: &Location, ctx: &egui::Context) {
        if self.reading.is_some() {
            return;
        }
        let Some(path) = self.queue.pop_front() else {
            return;
        };
        let (tx, load) = DirectoryLoad::channel(DirectoryLoadMode::Reload);
        let cancelled = load.cancelled.clone();
        let root = root.clone();
        self.reading = Some((path.clone(), load));
        let ctx = ctx.clone();
        // A spawn failure disconnects the channel and follows the same retry
        // path as an interrupted background task.
        let _ = std::thread::Builder::new()
            .name("pawcommander-list-branch".into())
            .spawn(move || {
                let cancelled = || cancelled.load(Ordering::Relaxed);
                let result = vfs::read_inline_directory(&root, &path, &cancelled);
                if !cancelled() && tx.send(DirectoryRead::Finished(result.map(Some))).is_ok() {
                    ctx.request_repaint();
                }
            });
    }
}

impl Tab {
    pub(super) fn inline_depth(&self, index: usize) -> usize {
        if index < self.entries.root_len() {
            return 0;
        }
        self.entries[index]
            .path
            .path()
            .strip_prefix(self.path.path())
            .map_or(0, |p| p.components().count().saturating_sub(1))
    }

    pub(super) fn inline_status(&self, index: usize) -> Option<Status<'_>> {
        let entry = &self.entries[index];
        if !expandable(entry) {
            return None;
        }
        Some(match self.inline.branches.get(&entry.path) {
            None => Status::Closed,
            Some(Branch::Loading) => Status::Loading,
            Some(Branch::Ready { empty: true }) => Status::Empty,
            Some(Branch::Ready { empty: false }) => Status::Open,
            Some(Branch::Error(error)) => Status::Error(error),
        })
    }

    // Reattach only complete, reachable groups. A folder replaced by a file
    // or a link also retires its outstanding jobs and its entire subtree.
    fn rebuild_inline(
        &mut self,
        root: Option<Vec<FileEntry>>,
        update: Option<(Location, Vec<FileEntry>)>,
    ) {
        // The user can scroll past a branch before a slow read completes.
        // Anchor the current top row, including its fractional offset.
        if self.inline.top.is_none()
            && let Some((1, pitch)) = self.file_scroll_geometry
            && self.scroll_offset > 0.0
        {
            let position = self.scroll_offset / pitch;
            self.inline.top = self
                .entries
                .cached_path(position as usize)
                .map(|path| (path, position.fract()));
        }
        let mut children = self.entries.take_children();
        if let Some(root) = root {
            self.entries.replace(root);
        }
        if let Some((path, files)) = update {
            children.insert(path, files);
        }
        let mut old = std::mem::take(&mut self.inline.branches);
        let mut index = 0;
        while index < self.entries.len() && !old.is_empty() {
            let entry = &self.entries[index];
            if expandable(entry)
                && let Some((path, branch)) = old.remove_entry(&entry.path)
            {
                if let Some(files) = children.remove(&path) {
                    self.entries.attach(index, files);
                }
                self.inline.branches.insert(path, branch);
            }
            index += 1;
        }
        self.inline.prune();
    }

    pub(super) fn replace_root(&mut self, files: Vec<FileEntry>, automatic: bool) {
        if self.inline.branches.is_empty() {
            self.entries.replace(files);
            return;
        }
        if let Err(files) = self.entries.refresh_group(None, files) {
            self.rebuild_inline(Some(files), None);
        }
        if !automatic {
            self.inline.reading = None;
            self.inline.queue.clear();
        }
        if !self.inline.busy() {
            self.inline
                .queue
                .extend(self.inline.branches.iter().filter_map(|(path, branch)| {
                    (!automatic || matches!(branch, Branch::Ready { .. })).then_some(path.clone())
                }));
        }
    }

    pub(super) fn poll_inline(&mut self, ctx: &egui::Context) {
        if self.blocking_load() {
            return;
        }
        self.inline.read_next(&self.path, ctx);
        let Some((path, load)) = &self.inline.reading else {
            return;
        };
        let result = match load.receiver.try_recv() {
            Ok(DirectoryRead::Finished(result)) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            _ => Err(
                crate::i18n::text!("Не удалось прочитать папку: фоновая задача завершилась").into(),
            ),
        };
        let path = path.clone();
        self.inline.reading = None;
        let (state, files) = match result {
            Ok(files) => {
                let files = files.unwrap_or_default();
                (
                    Branch::Ready {
                        empty: files.is_empty(),
                    },
                    files,
                )
            }
            Err(error) => (Branch::Error(crate::i18n::file_error(&error)), Vec::new()),
        };
        self.inline.branches.insert(path.clone(), state);
        if let Err(files) = self.entries.refresh_group(Some(&path), files) {
            self.rebuild_inline(None, Some((path, files)));
            self.reconcile_listing();
        } else {
            self.reconcile_previous_selection();
        }
        self.inline.read_next(&self.path, ctx);
        ctx.request_repaint();
    }

    pub(super) fn toggle_inline(&mut self, path: &Location, view: FolderView, ctx: &egui::Context) {
        if view.mode != FolderMode::List || !self.has_complete_listing || self.blocking_load() {
            return;
        }
        let rows = self.visible(view);
        let Some(index) = rows
            .iter()
            .copied()
            .find(|&i| self.entries[i].path == *path)
        else {
            return;
        };
        match self.inline_status(index) {
            None => return,
            Some(Status::Closed | Status::Error(_)) => {
                self.inline.branches.insert(path.clone(), Branch::Loading);
                self.inline.queue.retain(|p| p != path);
                if self.inline.reading.as_ref().is_none_or(|(p, _)| p != path) {
                    self.inline.queue.push_front(path.clone());
                }
                self.inline.read_next(&self.path, ctx);
            }
            Some(_) => {
                self.inline.branches.remove(path);
                self.rebuild_inline(None, None);
                let inside = |p: &Location| p != path && p.path().starts_with(path.path());
                if self.cursor.as_ref().is_some_and(inside) {
                    self.cursor = Some(path.clone());
                    self.scroll_to = Some(path.clone());
                    self.focus_cursor(ctx);
                }
                if self.anchor.as_ref().is_some_and(inside) {
                    self.anchor = Some(path.clone());
                }
                self.reconcile_listing();
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn restore_inline_scroll(&mut self, visible: &[usize], pitch: f32) {
        if let Some((path, fraction)) = self.inline.top.take()
            && self.scroll_to.is_none()
        {
            let offset = visible
                .iter()
                .position(|&i| self.entries[i].path == path)
                .map_or(self.scroll_offset, |i| (i as f32 + fraction) * pitch);
            self.scroll_restore = Some(offset);
        }
    }

    pub(super) fn clear_inline(&mut self) {
        if self.inline.branches.is_empty() {
            return;
        }
        self.inline = InlineFolders::default();
        self.entries.take_children();
        self.reconcile_listing();
    }

    pub(super) fn step_inline(&mut self, right: bool, view: FolderView, ctx: &egui::Context) {
        let rows = self.visible(view);
        let Some(position) = rows
            .iter()
            .position(|&i| self.cursor.as_ref() == Some(&self.entries[i].path))
        else {
            return;
        };
        let index = rows[position];
        let path = self.entries[index].path.clone();
        let status = self.inline_status(index);
        let target = if right {
            match status {
                Some(Status::Closed | Status::Error(_)) => {
                    return self.toggle_inline(&path, view, ctx)
                }
                Some(Status::Open) => rows
                    .get(position + 1)
                    .copied()
                    .filter(|&i| self.inline_depth(i) > self.inline_depth(index)),
                _ => None,
            }
        } else if matches!(status, Some(Status::Open | Status::Empty | Status::Loading)) {
            return self.toggle_inline(&path, view, ctx);
        } else {
            rows[..position]
                .iter()
                .rev()
                .copied()
                .find(|&i| self.inline_depth(i) < self.inline_depth(index))
        };
        if let Some(i) = target {
            self.select_revealed(self.entries[i].path.clone());
            self.focus_cursor(ctx);
        }
    }
}
