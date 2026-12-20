//! Docked search results and asynchronous validation for their actions.
use super::{index::IndexStatus, Job, Results};
#[cfg(test)]
use crate::test_ui::ContextExt as _;
#[cfg(target_os = "macos")]
use crate::tools::system_open::{Error as FileOpenError, Mode as SystemOpenMode};
use crate::{
    file_error::{AccessAction, AccessError, MutationError},
    i18n::text,
    operations::TransferError,
    vfs::{search::SftpSearchConnection, Location},
};
use eframe::egui;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    time::{Duration, Instant},
};

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(crate) struct TabTarget {
    pub pane: usize,
    pub tab: u64,
    pub location: Location,
}

pub(crate) enum ReadyAction {
    Open {
        path: Location,
        directory: bool,
        target: TabTarget,
    },
    Reveal {
        path: Location,
        target: TabTarget,
    },
    Copy {
        paths: Vec<Location>,
        destination: Location,
    },
}

enum Action {
    Open(Location, TabTarget),
    Reveal(Location, TabTarget),
    Copy(Vec<Location>, Location),
}

impl Action {
    fn paths(&self) -> &[Location] {
        match self {
            Self::Open(path, _) | Self::Reveal(path, _) => std::slice::from_ref(path),
            Self::Copy(paths, _) => paths,
        }
    }

    fn validate(self, cancel: &AtomicBool, mut checked: impl FnMut()) -> Option<Validation> {
        let mut missing = Vec::new();
        let mut error = None;
        let mut directory = false;
        let mut remote = None;
        let opening = matches!(self, Self::Open(..));
        for path in self.paths() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if path.remote() {
                if remote.is_none() {
                    match SftpSearchConnection::open(path) {
                        Ok(connection) => {
                            remote = Some(connection);
                            checked();
                        }
                        Err(cause) => {
                            error.get_or_insert(cause);
                            break;
                        }
                    }
                }
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                match remote
                    .as_ref()
                    .expect("connected")
                    .directory_at(path, opening)
                {
                    Ok(Some(is_directory)) => directory = is_directory,
                    Ok(None) => missing.push(path.clone()),
                    Err(cause) => {
                        error.get_or_insert(cause);
                        break;
                    }
                }
                checked();
                continue;
            }
            let Some(local) = path.local() else {
                error.get_or_insert_with(|| MutationError::ReadOnlyArchive(path.clone()).into());
                break;
            };
            let check_error =
                |cause| AccessError::new(path, AccessAction::CheckSearchResult, cause).into();
            match local.symlink_metadata() {
                Ok(metadata) if opening => {
                    if metadata.is_symlink() {
                        match local.metadata() {
                            Ok(target) => directory = target.is_dir(),
                            Err(cause) => error = Some(check_error(cause)),
                        }
                    } else {
                        directory = metadata.is_dir();
                        #[cfg(target_os = "macos")]
                        if crate::macos_application::is_bundle(local, &metadata) {
                            directory = false;
                        }
                    }
                }
                Ok(_) => {}
                Err(cause)
                    if matches!(
                        cause.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    missing.push(path.clone());
                }
                Err(cause) => {
                    error.get_or_insert_with(|| check_error(cause));
                }
            }
        }
        // A selection change must be visible to the user before copying a different group.
        if !missing.is_empty() || error.is_some() {
            return Some(Validation::Unavailable { missing, error });
        }
        Some(Validation::Ready(match self {
            Self::Open(path, target) => ReadyAction::Open {
                path,
                directory,
                target,
            },
            Self::Reveal(path, target) => ReadyAction::Reveal { path, target },
            Self::Copy(paths, destination) => ReadyAction::Copy { paths, destination },
        }))
    }
}

enum Validation {
    Ready(ReadyAction),
    Unavailable {
        missing: Vec<Location>,
        error: Option<TransferError>,
    },
}

enum CheckEvent {
    Progress(Instant),
    Finished(Instant, Box<Validation>),
}

struct Check {
    // Keep the worker slot occupied while a cancelled or timed-out call drains.
    cancel: Arc<AtomicBool>,
    last_activity: Instant,
    receiver: Receiver<CheckEvent>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Snapshot {
    results: Results,
    matching_lines: bool,
    query: String,
    index_status: Option<Rc<IndexStatus>>,
    scroll_to_top: bool,
    focused_row: Option<(egui::Id, usize)>,
    restore_row_focus: bool,
    selected: BTreeSet<Location>,
}

#[cfg(not(target_os = "macos"))]
type FileOpenError = io::Error;

struct FileLaunch {
    path: PathBuf,
    job: Job<Result<(), FileOpenError>>,
}

#[derive(Default)]
pub(crate) struct Panel {
    snapshot: Option<Snapshot>,
    check: Option<Check>,
    launch: Option<FileLaunch>,
    error: Option<String>,
}

impl Panel {
    pub(crate) fn is_open(&self) -> bool {
        self.snapshot.is_some()
    }

    pub(super) fn replace(
        &mut self,
        results: Results,
        matching_lines: bool,
        query: String,
        index_status: Option<Rc<IndexStatus>>,
    ) {
        self.close();
        self.snapshot = Some(Snapshot {
            results,
            matching_lines,
            query,
            index_status,
            scroll_to_top: true,
            focused_row: None,
            restore_row_focus: false,
            selected: BTreeSet::new(),
        });
    }

    pub(super) fn index_status(&self) -> Option<&Rc<IndexStatus>> {
        self.snapshot.as_ref()?.index_status.as_ref()
    }

    fn close(&mut self) {
        self.cancel_pending();
        if let Some(launch) = &self.launch {
            launch.job.cancel();
        }
        self.snapshot = None;
        self.error = None;
    }

    pub(crate) fn cancel_pending(&mut self) {
        if let Some(check) = &self.check {
            check.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn reject(&mut self, error: impl Into<String>, ctx: &egui::Context) {
        self.error = Some(error.into());
        ctx.request_repaint();
    }

    pub(crate) fn open_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        self.launch_file(path, ctx, |path| SystemOpenMode::Open.handoff(path));
        #[cfg(not(target_os = "macos"))]
        self.launch_file(path, ctx, |path| open::that_detached(path));
    }

    fn launch_file(
        &mut self,
        path: PathBuf,
        ctx: &egui::Context,
        launch: impl FnOnce(&Path) -> Result<(), FileOpenError> + Send + 'static,
    ) {
        if self.launch.is_some() || self.snapshot.is_none() {
            return;
        }
        let (sender, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_ctx = ctx.clone();
        let target = path.clone();
        match std::thread::Builder::new().spawn(move || {
            if !worker_cancel.load(Ordering::Relaxed) {
                let _ = sender.send(launch(&target));
            }
            drop(sender);
            worker_ctx.request_repaint();
        }) {
            Ok(_) => {
                self.launch = Some(FileLaunch {
                    path,
                    job: Job { cancel, result },
                });
                self.error = None;
                ctx.request_repaint();
            }
            Err(error) => {
                #[cfg(target_os = "macos")]
                let error = FileOpenError::StartWorker(error);
                self.reject(Self::launch_error(&path, &error), ctx);
            }
        }
    }

    fn poll_launch(&mut self, ctx: &egui::Context) {
        let Some(launch) = &self.launch else {
            return;
        };
        let result = match launch.job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                #[cfg(target_os = "macos")]
                let error = FileOpenError::WorkerStopped;
                #[cfg(not(target_os = "macos"))]
                let error = io::ErrorKind::Interrupted.into();
                Err(error)
            }
        };
        if let (false, Err(error)) = (launch.job.cancelled(), result) {
            self.error = Some(Self::launch_error(&launch.path, &error));
        }
        self.launch = None;
        ctx.request_repaint();
    }

    fn launch_error(path: &Path, error: &FileOpenError) -> String {
        #[cfg(target_os = "macos")]
        {
            crate::i18n::launch::system_open_error(SystemOpenMode::Open, path, None, error)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = path;
            crate::tr_format!("Could not open file: {e}", e = error)
        }
    }

    fn start(&mut self, action: Action, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let started = Instant::now();
        let worker_ctx = ctx.clone();
        match std::thread::Builder::new().spawn(move || {
            if let Some(validation) = action.validate(&worker_cancel, || {
                let _ = sender.send(CheckEvent::Progress(Instant::now()));
            }) {
                let _ = sender.send(CheckEvent::Finished(Instant::now(), Box::new(validation)));
            }
            drop(sender);
            worker_ctx.request_repaint();
        }) {
            Ok(_) => {
                self.check = Some(Check {
                    cancel,
                    last_activity: started,
                    receiver,
                });
                self.error = None;
                ctx.request_repaint_after(CHECK_TIMEOUT);
            }
            Err(error) => {
                self.error = Some(crate::tr_format!(
                    "Could not start checking search results: {error}",
                    error = error
                ));
            }
        }
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context) -> Option<ReadyAction> {
        self.poll_launch(ctx);
        let check = self.check.as_mut()?;
        let timeout = text!("Файловая система не ответила на проверку результатов поиска.");
        let validation = loop {
            match check.receiver.try_recv() {
                Ok(CheckEvent::Progress(at)) => {
                    if at.duration_since(check.last_activity) >= CHECK_TIMEOUT
                        && !check.cancel.swap(true, Ordering::Relaxed)
                    {
                        self.error = Some(timeout.into());
                        ctx.request_repaint();
                    }
                    check.last_activity = at;
                }
                Ok(CheckEvent::Finished(at, validation)) => {
                    break (at.duration_since(check.last_activity) < CHECK_TIMEOUT)
                        .then_some(*validation);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if !check.cancel.load(Ordering::Relaxed) {
                        let remaining = CHECK_TIMEOUT.saturating_sub(check.last_activity.elapsed());
                        if remaining.is_zero() {
                            check.cancel.store(true, Ordering::Relaxed);
                            self.error = Some(timeout.into());
                            ctx.request_repaint();
                        } else {
                            ctx.request_repaint_after(remaining);
                        }
                    }
                    return None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    break Some(Validation::Unavailable {
                        missing: Vec::new(),
                        error: Some(
                            text!("Проверка результатов поиска завершилась неожиданно.").into(),
                        ),
                    })
                }
            }
        };
        let check = self.check.take()?;
        ctx.request_repaint();
        if check.cancel.load(Ordering::Relaxed) {
            return None;
        }
        match validation {
            Some(Validation::Ready(action)) => return Some(action),
            Some(Validation::Unavailable { missing, error }) => {
                self.remove_missing(missing, error);
            }
            None => {
                self.error = Some(timeout.into());
            }
        }
        None
    }

    fn remove_missing(&mut self, missing: Vec<Location>, error: Option<TransferError>) {
        let missing: BTreeSet<_> = missing.into_iter().collect();
        if let Some(snapshot) = &mut self.snapshot {
            snapshot
                .results
                .matches
                .retain(|hit| !missing.contains(&hit.path));
            snapshot.selected.retain(|path| !missing.contains(path));
        }
        self.error = match missing.len() {
            0 => None,
            1 => {
                let path = missing.first().expect("one missing path").display();
                Some(crate::tr_format!(
                    "Search result no longer exists: {path}", path = path
                ))
            }
            count => Some(crate::tr_format!(
                "{count} items no longer exist at their original paths and were removed from the search results.", count = count
            )),
        };
        if let Some(error) = error {
            let detail = crate::i18n::file_error(&error);
            if let Some(message) = &mut self.error {
                message.push('\n');
                message.push_str(&detail);
            } else {
                self.error = Some(detail);
            }
        }
    }

    pub(super) fn resume_after_preview(&mut self) {
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.restore_row_focus = snapshot.focused_row.is_some();
        }
    }

    pub(crate) fn preview_key(&self, ctx: &egui::Context) -> Option<super::PreviewList> {
        let snapshot = self.snapshot.as_ref()?;
        let (row, index) = snapshot.focused_row?;
        let path = &snapshot.results.matches.get(index)?.path;
        if self.check.is_some()
            || snapshot.selected.len() != 1
            || !snapshot.selected.contains(path)
            || !ctx.memory(|m| m.has_focus(row))
        {
            return None;
        }
        let pressed = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                || i.consume_shortcut(&super::preview_shortcut())
        });
        if !pressed {
            return None;
        }
        snapshot.results.preview_list(path)
    }

    pub(crate) fn show(
        &mut self,
        root_ui: &mut egui::Ui,
        target: TabTarget,
        destination: Option<Location>,
        enabled: bool,
        can_copy: bool,
        follow_preview: bool,
    ) -> Option<super::PreviewList> {
        let snapshot = self.snapshot.as_mut()?;
        let mut preview = None;
        let ctx = &root_ui.ctx().clone();
        let max_height = (ctx.content_rect().height() * 0.44).max(150.0);
        let action_enabled = enabled && self.check.is_none();
        let mut close = false;
        let mut action = None;
        egui::Panel::bottom("docked_search_results")
            .resizable(true)
            .default_size(210.0_f32.min(max_height))
            .size_range(150.0..=max_height)
            .show(root_ui, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(text!("Результаты поиска"));
                        ui.label(snapshot.results.count_label(snapshot.matching_lines));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let button = ui.button(text!("Закрыть результаты поиска"));
                            if button.clicked() {
                                button.surrender_focus();
                                close = true;
                            }
                            if !snapshot.query.is_empty() {
                                ui.add(
                                    egui::Label::new(&snapshot.query)
                                        .truncate()
                                        .selectable(false),
                                )
                                .on_hover_text(&snapshot.query);
                            }
                        });
                    });
                    if let Some(status) = &snapshot.index_status {
                        let info = status.info.borrow();
                        for value in [&info.source, &info.freshness] {
                            ui.add(egui::Label::new(egui::RichText::new(value).small()).truncate())
                                .on_hover_text(value);
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        let single = (snapshot.selected.len() == 1)
                            .then(|| snapshot.selected.first())
                            .flatten();
                        if ui
                            .add_enabled(
                                action_enabled && single.is_some(),
                                egui::Button::new(text!("Быстрый просмотр")),
                            )
                            .on_hover_text(ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(
                                egui::Modifiers::NONE,
                                egui::Key::Space,
                            )))
                            .clicked()
                            && let Some(path) = single
                        {
                            preview = snapshot.results.preview_list(path);
                        }
                        if ui
                            .add_enabled(
                                action_enabled && single.is_some() && self.launch.is_none(),
                                egui::Button::new(text!("Открыть")),
                            )
                            .clicked()
                            && let Some(path) = single
                        {
                            action = Some(Action::Open(path.clone(), target.clone()));
                        }
                        if ui
                            .add_enabled(
                                action_enabled && single.is_some(),
                                egui::Button::new(text!("Показать в активной панели")),
                            )
                            .clicked()
                            && let Some(path) = single
                        {
                            action = Some(Action::Reveal(path.clone(), target.clone()));
                        }
                        let copy = ui.add_enabled(
                            action_enabled
                                && can_copy
                                && !snapshot.selected.is_empty()
                                && destination.is_some(),
                            egui::Button::new(text!("Копировать в соседнюю панель")),
                        );
                        if let Some(destination) = destination {
                            let display = destination.display();
                            let copy = copy.on_hover_text(&display);
                            if copy.clicked() {
                                action = Some(Action::Copy(
                                    snapshot.selected.iter().cloned().collect(),
                                    destination,
                                ));
                            }
                            let label =
                                crate::tr_format!("Destination: {display}", display = display);
                            ui.add(egui::Label::new(&label).truncate().selectable(false))
                                .on_hover_text(label);
                        }
                    });
                    let count = snapshot.selected.len();
                    ui.small(crate::tr_format!("Selected items: {count}", count = count));
                    if let Some(error) = &self.error {
                        let label = egui::Label::new(
                            egui::RichText::new(error).color(ui.visuals().error_fg_color),
                        );
                        #[cfg(target_os = "macos")]
                        {
                            let line_height = ui.text_style_height(&egui::TextStyle::Body);
                            let height = (ui.available_height()
                                - snapshot.row_height(ui, line_height)
                                - ui.spacing().item_spacing.y)
                                .min(64.0);
                            if height >= 2.0 * line_height {
                                egui::ScrollArea::vertical()
                                    .id_salt("search_action_error")
                                    .max_height(height)
                                    .min_scrolled_height(0.0)
                                    .show(ui, |ui| ui.add(label.wrap().selectable(true)));
                            } else {
                                ui.add(label.truncate()).on_hover_text(error);
                            }
                        }
                        #[cfg(not(target_os = "macos"))]
                        ui.add(label.truncate()).on_hover_text(error);
                    } else if self
                        .check
                        .as_ref()
                        .is_some_and(|check| !check.cancel.load(Ordering::Relaxed))
                    {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(text!("Проверка результатов поиска…"));
                        });
                    } else if self
                        .launch
                        .as_ref()
                        .is_some_and(|launch| !launch.job.cancelled())
                    {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(text!("Открытие файла…"));
                        });
                    } else {
                        let warning = snapshot.results.warning();
                        if !warning.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(warning.as_ref())
                                        .color(ui.visuals().warn_fg_color),
                                )
                                .truncate(),
                            )
                            .on_hover_text(warning.as_ref());
                        }
                    }
                    if snapshot.restore_row_focus
                        && ui.memory(|m| m.is_above_modal_layer(ui.layer_id()))
                    {
                        snapshot.restore_row_focus = false;
                        if let Some((row, _)) = snapshot.focused_row {
                            ui.memory_mut(|m| m.request_focus(row));
                        }
                    }
                    if let Some(selected) = snapshot.rows(ui)
                        && follow_preview
                        && action_enabled
                    {
                        preview = snapshot.results.preview_list(&selected);
                    }
                });
            });
        if close {
            self.close();
            ctx.request_repaint();
        } else if let Some(action) = action {
            self.start(action, ctx);
        } else {
            return preview;
        }
        None
    }
}

impl Snapshot {
    fn row_height(&self, ui: &egui::Ui, excerpt_height: f32) -> f32 {
        if self.matching_lines {
            28.0_f32.max(excerpt_height) + excerpt_height + ui.spacing().item_spacing.y
        } else {
            28.0_f32.max(excerpt_height)
        }
    }

    fn rows(&mut self, ui: &mut egui::Ui) -> Option<Location> {
        let mut cursor = None;
        let excerpt_height = ui.text_style_height(&egui::TextStyle::Body);
        let row_height = self.row_height(ui, excerpt_height);
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        #[cfg(target_os = "macos")]
        {
            scroll = scroll.min_scrolled_height(row_height);
        }
        if std::mem::take(&mut self.scroll_to_top) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, row_height, self.results.matches.len(), |ui, rows| {
            for index in rows {
                let hit = &self.results.matches[index];
                let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), row_height));
                let selected = self.selected.contains(&hit.path);
                let response = hit.row(ui, rect, selected);
                if response.clicked() {
                    response.request_focus();
                    if selected {
                        self.selected.remove(&hit.path);
                    } else {
                        self.selected.insert(hit.path.clone());
                    }
                    ui.ctx().request_repaint();
                }
                // Keyboard navigation moves focus without changing checkmarks.
                // Restoring focus to the same row must not undo viewer navigation.
                let row = (response.id, index);
                if response.clicked() || (response.has_focus() && self.focused_row != Some(row)) {
                    self.focused_row = Some(row);
                    cursor = Some(hit.path.clone());
                }
                ui.ctx().accesskit_node_builder(response.id, |node| {
                    node.set_toggled(if self.selected.contains(&hit.path) {
                        egui::accesskit::Toggled::True
                    } else {
                        egui::accesskit::Toggled::False
                    });
                });
            }
        });
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{content::LineMatch, SearchMatch};
    use std::fs;
    use std::path::Path;

    fn results(paths: &[&Path]) -> Results {
        Results {
            matches: paths
                .iter()
                .enumerate()
                .map(|(line, path)| SearchMatch {
                    path: path.to_path_buf().into(),
                    context: Some(LineMatch {
                        line: line + 1,
                        excerpt: "match".into(),
                        highlight: 0..5,
                    }),
                })
                .collect(),
            limited: false,
            warning: String::new().into(),
        }
    }

    fn check(panel: &mut Panel, started: Instant) -> mpsc::Sender<CheckEvent> {
        let (sender, receiver) = mpsc::channel();
        panel.check = Some(Check {
            cancel: Arc::new(AtomicBool::new(false)),
            last_activity: started,
            receiver,
        });
        sender
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_local_application_search_result_uses_system_open() {
        let root = tempfile::tempdir().unwrap();
        let location = Location::Local(root.path().to_owned());
        let bundle = location.join("Example.app");
        fs::create_dir(bundle.path()).unwrap();
        let target = TabTarget {
            pane: 0,
            tab: 1,
            location,
        };
        let validation =
            Action::Open(bundle.clone(), target).validate(&AtomicBool::default(), || {});
        assert!(
            matches!(validation, Some(Validation::Ready(ReadyAction::Open {
            path, directory: false, ..
        })) if path == bundle)
        );
    }

    #[test]
    fn a_missing_copy_source_removes_every_hit_and_keeps_the_other_selection() {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join("missing.txt");
        let present = root.path().join("present.txt");
        fs::write(&present, "match\nmatch\n").unwrap();
        let destination = Location::from(root.path().join("destination"));
        let mut panel = Panel::default();
        panel.replace(
            results(&[&stale, &present, &stale, &present]),
            true,
            "match".into(),
            None,
        );
        let selected = &mut panel.snapshot.as_mut().unwrap().selected;
        selected.extend([
            Location::Local(stale.clone()),
            Location::Local(present.clone()),
        ]);

        let action = Action::Copy(selected.iter().cloned().collect(), destination.clone());
        let validation = action.validate(&AtomicBool::default(), || {}).unwrap();
        check(&mut panel, Instant::now())
            .send(CheckEvent::Finished(Instant::now(), Box::new(validation)))
            .unwrap();
        assert!(panel.poll(&ctx).is_none());
        assert!(panel.error.as_ref().unwrap().contains("missing.txt"));
        let snapshot = panel.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.results.matches.len(), 2);
        assert!(snapshot
            .results
            .matches
            .iter()
            .all(|hit| hit.path.path() == present));
        assert_eq!(
            snapshot.selected,
            BTreeSet::from([Location::Local(present.clone())])
        );

        let retry = Action::Copy(
            snapshot.selected.iter().cloned().collect(),
            destination.clone(),
        );
        let Some(Validation::Ready(ReadyAction::Copy {
            paths,
            destination: captured,
        })) = retry.validate(&AtomicBool::default(), || {})
        else {
            panic!("remaining results should pass validation");
        };
        assert_eq!(paths, [Location::Local(present)]);
        assert_eq!(captured, destination);
    }

    #[test]
    fn missing_rows_are_removed_and_the_other_failure_remains_visible() {
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join("missing.txt");
        let denied = root.path().join("denied.txt");
        let mut panel = Panel::default();
        panel.replace(results(&[&stale, &denied]), false, "txt".into(), None);
        let error = AccessError::new(
            &Location::Local(denied.clone()),
            AccessAction::CheckSearchResult,
            io::Error::from(io::ErrorKind::PermissionDenied),
        );
        panel.remove_missing(vec![stale.into()], Some(error.into()));
        let message = panel.error.unwrap();
        assert!(message.contains("missing.txt") && message.contains("denied.txt"));
        let snapshot = panel.snapshot.unwrap();
        assert_eq!(snapshot.results.matches.len(), 1);
        assert_eq!(snapshot.results.matches[0].path.path(), denied);
    }

    #[test]
    fn replacing_or_closing_results_discards_a_pending_action() {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        let mut panel = Panel::default();
        panel.replace(results(&[&old]), true, "old".into(), None);
        let sender = check(&mut panel, Instant::now());
        panel.replace(results(&[&new]), true, "new".into(), None);
        sender
            .send(CheckEvent::Finished(
                Instant::now(),
                Box::new(Validation::Unavailable {
                    missing: vec![new.clone().into()],
                    error: None,
                }),
            ))
            .unwrap();
        assert!(panel.poll(&ctx).is_none());
        assert_eq!(
            panel.snapshot.as_ref().unwrap().results.matches[0]
                .path
                .path(),
            new
        );
        assert!(panel.error.is_none());

        let sender = check(&mut panel, Instant::now());
        panel.close();
        let action = ReadyAction::Copy {
            paths: vec![new.into()],
            destination: root.path().to_path_buf().into(),
        };
        sender
            .send(CheckEvent::Finished(
                Instant::now(),
                Box::new(Validation::Ready(action)),
            ))
            .unwrap();
        assert!(panel.poll(&ctx).is_none());
        assert!(panel.snapshot.is_none());
    }

    #[test]
    fn a_timed_out_worker_cannot_dispatch_after_it_finishes() {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let mut panel = Panel::default();
        let sender = check(&mut panel, Instant::now() - CHECK_TIMEOUT);
        assert!(panel.poll(&ctx).is_none());
        assert!(panel.error.is_some());
        assert!(panel.check.is_some());

        let action = ReadyAction::Copy {
            paths: vec![root.path().join("file").into()],
            destination: root.path().to_path_buf().into(),
        };
        sender
            .send(CheckEvent::Finished(
                Instant::now(),
                Box::new(Validation::Ready(action)),
            ))
            .unwrap();
        assert!(panel.poll(&ctx).is_none());
        assert!(panel.check.is_none());
    }

    #[test]
    fn remote_checks_can_finish_after_the_initial_wait_while_making_progress() {
        let ctx = egui::Context::default();
        let mut panel = Panel::default();
        let started = Instant::now() - CHECK_TIMEOUT * 2;
        let sender = check(&mut panel, started);
        for step in 1..=3 {
            sender
                .send(CheckEvent::Progress(started + CHECK_TIMEOUT / 2 * step))
                .unwrap();
        }
        let remote = Location::Sftp {
            endpoint: crate::vfs::Endpoint {
                host: "127.0.0.1".into(),
                port: 0,
                user: "fixture".into(),
                key: None,
                jump: None,
            },
            path: "/folder/file.txt".into(),
        };
        let destination = Location::Local("/destination".into());
        sender
            .send(CheckEvent::Finished(
                started + CHECK_TIMEOUT * 2,
                Box::new(Validation::Ready(ReadyAction::Copy {
                    paths: vec![remote.clone()],
                    destination: destination.clone(),
                })),
            ))
            .unwrap();
        let Some(ReadyAction::Copy {
            paths,
            destination: captured,
        }) = panel.poll(&ctx)
        else {
            panic!("the check kept making progress");
        };
        assert_eq!(paths, [remote]);
        assert_eq!(captured, destination);
    }

    #[test]
    fn file_launch_is_bounded_and_only_current_failures_are_reported() {
        fn drain(panel: &mut Panel, ctx: &egui::Context) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while panel.launch.is_some() && Instant::now() < deadline {
                panel.poll(ctx);
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(panel.launch.is_none());
        }

        fn failure(message: &str) -> FileOpenError {
            let error = io::Error::other(message);
            #[cfg(target_os = "macos")]
            let error = FileOpenError::RunCommand(error);
            error
        }

        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.txt");
        let mut panel = Panel::default();
        panel.replace(results(&[&path]), true, "old".into(), None);
        let (started, started_rx) = mpsc::channel();
        let (finish, finish_rx) = mpsc::channel();
        panel.launch_file(path.clone(), &ctx, move |_| {
            started.send(std::thread::current().id()).unwrap();
            finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Err(failure("retired launcher failure"))
        });
        assert_ne!(
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            std::thread::current().id(),
        );
        panel.close();
        panel.replace(results(&[&path]), true, "new".into(), None);
        panel.launch_file(path.clone(), &ctx, |_| {
            Err(failure("unexpected second launch"))
        });
        assert!(panel.launch.as_ref().unwrap().job.cancelled());
        finish.send(()).unwrap();
        drain(&mut panel, &ctx);
        assert!(panel.error.is_none());

        panel.launch_file(path.clone(), &ctx, |_| {
            Err(failure("active launcher failure"))
        });
        drain(&mut panel, &ctx);
        let error = panel.error.unwrap();
        assert!(error.contains("active launcher failure"));
        #[cfg(target_os = "macos")]
        assert!(error.contains(path.to_str().unwrap()));
    }

    #[test]
    fn preview_groups_line_hits_by_path_in_first_match_order() {
        let a = Path::new("one/file.txt");
        let b = Path::new("two/file.txt");
        let hits = results(&[b, b, a, b]);
        let selection = hits.preview_list(&Location::Local(a.into())).unwrap();
        assert_eq!(
            selection.files,
            [Location::Local(b.into()), Location::Local(a.into())]
        );
        assert_eq!(selection.position, 1);
        assert!(hits
            .preview_list(&Location::Local("other".into()))
            .is_none());
    }

    #[test]
    fn result_rows_expose_toggle_state_and_focus_after_accessible_click() {
        use egui::accesskit::{Action, ActionRequest, Toggled};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file.txt");
        let other = root.path().join("next.txt");
        let mut panel = Panel::default();
        panel.replace(results(&[&path, &path, &other]), true, "match".into(), None);
        let mut draw = |events| {
            let mut cursor = None;
            let update = ctx
                .run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(960.0, 600.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |root_ui| {
                        if let Some(list) = panel.show(
                            root_ui,
                            TabTarget {
                                pane: 0,
                                tab: 0,
                                location: root.path().to_path_buf().into(),
                            },
                            None,
                            true,
                            false,
                            true,
                        ) {
                            cursor = Some(list.files[list.position].clone());
                        }
                    },
                )
                .platform_output
                .accesskit_update
                .unwrap();
            (update, cursor)
        };
        let rows = |update: egui::accesskit::TreeUpdate| {
            update
                .nodes
                .into_iter()
                .filter(|(_, node)| {
                    node.label()
                        .is_some_and(|label| label.ends_with("file.txt"))
                        && node.supports_action(Action::Click)
                })
                .collect::<Vec<_>>()
        };
        let unselected = rows(draw(Vec::new()).0);
        assert_eq!(unselected.len(), 2);
        assert!(unselected
            .iter()
            .all(|(_, node)| node.toggled() == Some(Toggled::False)));
        let target = unselected[0].0;
        let (_, cursor) = draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_node: target,
            target_tree: egui::accesskit::TreeId::ROOT,
            data: None,
        })]);
        assert_eq!(cursor, Some(path.into()));
        let (update, cursor) = draw(Vec::new());
        assert!(cursor.is_none());
        assert_eq!(update.focus, target);
        let next = update
            .nodes
            .iter()
            .find(|(_, node)| {
                node.label()
                    .is_some_and(|label| label.ends_with("next.txt"))
                    && node.supports_action(Action::Click)
            })
            .unwrap()
            .0;
        let selected = rows(update);
        assert_eq!(selected.len(), 2);
        assert!(selected
            .iter()
            .all(|(_, node)| node.toggled() == Some(Toggled::True)));
        let (_, cursor) = draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_node: next,
            target_tree: egui::accesskit::TreeId::ROOT,
            data: None,
        })]);
        assert_eq!(cursor, Some(other.into()));
        assert!(draw(Vec::new()).1.is_none());
        assert_eq!(panel.snapshot.as_ref().unwrap().selected.len(), 1);
    }
}
