use super::bookmarks::Bookmark;
use super::dialogs::{Dialog, SftpForm};
use super::state::{is_dot_file, FileOrder, FolderMode, FolderViewChange};
use super::tabs::Tab;
use super::{file_name, PawCommander};
use crate::drag_drop::DropRequest;
use crate::fs_ops::TransferKind;
use crate::shortcuts::Command;
#[cfg(target_os = "macos")]
use crate::tools::system_open;
use crate::vfs::{ArchiveEdit, Location};
use eframe::egui;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

type ApplicationReporter<T> = Box<dyn FnOnce(T) + Send>;

#[cfg(target_os = "macos")]
pub(super) struct SystemOpenJob {
    activity: super::activity::Writer,
    mode: system_open::Mode,
    path: PathBuf,
    source: Option<Location>,
    result: mpsc::Receiver<Result<(), system_open::Error>>,
}

#[cfg(target_os = "macos")]
fn append_system_open_error(notice: &mut Option<String>, error: String) {
    if let Some(notice) = notice {
        notice.push_str("\n\n");
        notice.push_str(&error);
    } else {
        *notice = Some(error);
    }
}

pub(super) enum ApplicationJob {
    #[cfg(not(target_os = "macos"))]
    External(mpsc::Receiver<Result<String, String>>),
    #[cfg(target_os = "macos")]
    Terminal {
        folder: Location,
        result: mpsc::Receiver<Result<crate::terminal::OpenRequest, crate::terminal::OpenError>>,
    },
    #[cfg(target_os = "macos")]
    Zed {
        path: Location,
        document: bool,
        activity: super::activity::Writer,
        result: mpsc::Receiver<Result<crate::zed::OpenRequest, crate::zed::OpenError>>,
    },
    #[cfg(target_os = "macos")]
    Configured {
        details: crate::tools::launch::CommandDetails,
        result: mpsc::Receiver<Result<(), crate::tools::launch::InvocationError>>,
    },
}

fn application_result<T, E>(
    receive: &mpsc::Receiver<Result<T, E>>,
    stopped: impl FnOnce() -> E,
) -> Option<Result<T, E>> {
    match receive.try_recv() {
        Ok(result) => Some(result),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Err(stopped())),
    }
}

impl ApplicationJob {
    pub(super) fn poll_notice(&self) -> Option<(String, bool)> {
        let result = match self {
            #[cfg(not(target_os = "macos"))]
            Self::External(result) => application_result(result, || {
                crate::i18n::text!("Запуск приложения прервался.").into()
            })?,
            #[cfg(target_os = "macos")]
            Self::Terminal { folder, result } => {
                use crate::i18n::terminal;
                application_result(result, || crate::terminal::OpenError::WorkerStopped)?
                    .map(|request| terminal::open_request(request).into())
                    .map_err(|error| terminal::open_error(folder, &error))
            }
            #[cfg(target_os = "macos")]
            Self::Zed { path, result, .. } => {
                use crate::i18n::zed;
                application_result(result, || crate::zed::OpenError::WorkerStopped)?
                    .map(|request| zed::open_request(request).into())
                    .map_err(|error| zed::open_error(path, &error))
            }
            #[cfg(target_os = "macos")]
            Self::Configured { details, result } => {
                use crate::i18n::launch;
                use crate::tools::launch::InvocationError;
                application_result(result, || InvocationError::WorkerStopped)?
                    .map(|()| launch::started(details))
                    .map_err(|error| launch::invocation_error(details, &error))
            }
        };
        Some(match result {
            Ok(message) => (message, false),
            Err(error) => (error, true),
        })
    }
}

fn spawn_application<T: Send + 'static>(
    ctx: &egui::Context,
    launch: impl FnOnce(ApplicationReporter<T>) + Send + 'static,
) -> std::io::Result<mpsc::Receiver<T>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::Builder::new().spawn(move || {
        launch(Box::new(move |result| {
            let _ = tx.send(result);
            ctx.request_repaint();
        }));
    })?;
    Ok(rx)
}

#[derive(Clone)]
pub(super) enum ColumnNavigation {
    Left,
    Right,
    Open(Location),
    Browse(Location),
    Reveal(Location),
}

#[derive(Clone)]
pub(super) enum Action {
    #[cfg(target_os = "macos")]
    GitBranches(usize, u64),
    #[cfg(target_os = "macos")]
    PreviewWithExtension(std::path::PathBuf, egui::Id),
    Shortcut(Command),
    #[cfg(target_os = "macos")]
    TypeSelect(String),
    MoveSelection {
        delta: isize,
        extend: bool,
    },
    ToggleCursorSelection,
    ClearSelection,
    ToggleFolder(usize, u64, Location),
    InlineStep {
        right: bool,
    },
    ColumnStep {
        right: bool,
    },
    Focus(usize),
    SearchFilter(usize),
    FolderView {
        pane: usize,
        tab: u64,
        location: Location,
        change: FolderViewChange,
    },
    ColumnNavigation {
        pane: usize,
        tab: u64,
        location: Location,
        navigation: ColumnNavigation,
    },
    Navigate(usize, Location),
    BookmarkSlot(u8),
    Open(usize, Location),
    OpenInZed(usize, Location),
    #[cfg(target_os = "macos")]
    FollowLog(usize, Location, egui::Id),
    #[cfg(target_os = "macos")]
    GitFileHistory(usize, Location, egui::Id),
    #[cfg(target_os = "macos")]
    OpenLinkedZsh(usize),
    OpenTerminal(Location),
    OpenEmbeddedTerminal(Location),
    #[cfg(target_os = "macos")]
    SetSftpReadOnly(crate::vfs::sftp_access::Account, bool),
    #[cfg(target_os = "macos")]
    SetSftpEnvironment(
        super::sftp_environments::Route,
        Option<super::sftp_environments::Environment>,
    ),
    #[cfg(target_os = "macos")]
    ManageCustomActions,
    #[cfg(target_os = "macos")]
    CustomActions,
    #[cfg(target_os = "macos")]
    OpenExternalEditor(Location),
    #[cfg(target_os = "macos")]
    ConfigureExternalEditors,
    #[cfg(target_os = "macos")]
    OfflineSftp,
    Back,
    Forward,
    History(usize, isize),
    Up,
    Refresh,
    NewTab(usize),
    CloseTab(usize, usize),
    TogglePinTab(usize, usize),
    #[cfg(target_os = "macos")]
    TabGroup(usize, super::tab_groups::Operation),
    DuplicateTab(usize, usize),
    ReopenTab(usize),
    Copy(bool),
    Paste(bool),
    NewFolder,
    #[cfg(target_os = "macos")]
    NewFile(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    PasteAsFile(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    CreateLink,
    Rename,
    CreateArchive,
    ExtractArchive,
    VerifyArchive,
    #[cfg(target_os = "macos")]
    ExportImages,
    #[cfg(target_os = "macos")]
    CompareImages,
    #[cfg(target_os = "macos")]
    SimilarImages,
    #[cfg(target_os = "macos")]
    PrivateImages,
    #[cfg(target_os = "macos")]
    SearchArchives,
    CreateChecksumManifest,
    VerifyChecksumManifest,
    CompareFolders(Option<egui::Id>),
    CompareFiles(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    FindDuplicates(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    DiskUsage(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    ProjectCleanup(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    MountedVolumes,
    #[cfg(target_os = "macos")]
    TimeMachine,
    #[cfg(target_os = "macos")]
    OfflineCatalog,
    #[cfg(target_os = "macos")]
    FolderSnapshots,
    #[cfg(target_os = "macos")]
    FolderRules,
    #[cfg(target_os = "macos")]
    FileMacros,
    #[cfg(target_os = "macos")]
    SyncEvents,
    #[cfg(target_os = "macos")]
    Collections(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    FinderTags(Location),
    #[cfg(target_os = "macos")]
    SyncFolders(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    MergeFolders(Option<egui::Id>),
    AddToArchive,
    RemoveFromArchive,
    Trash,
    Transfer(TransferKind),
    #[cfg(target_os = "macos")]
    CompatibleNames(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    PhotoSets(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    CardImport(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    DocumentCheck(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    CopyToMany(Option<egui::Id>),
    #[cfg(target_os = "macos")]
    Distribute,
    Bookmark,
    SaveWorkspace,
    #[cfg(target_os = "macos")]
    SaveWorkspaceLayout,
    OpenWorkspace(usize),
    RenameWorkspace(usize),
    RemoveWorkspace(usize),
    Reveal,
    CopyPath,
    ConnectSftp,
    #[cfg(target_os = "macos")]
    BrowseWebDav,
    #[cfg(target_os = "macos")]
    ConnectSmb,
    #[cfg(target_os = "macos")]
    OpenSmb(usize),
    #[cfg(target_os = "macos")]
    DisconnectSmb(usize),
    Properties,
    ChangePermissions,
}

pub(super) enum SelectionChange {
    All,
    Invert,
    Restore,
    Matches(BTreeSet<Location>),
}

impl PawCommander {
    pub(super) fn change_folder_view(&mut self, index: usize, change: FolderViewChange) {
        let current = self.folder_view(index);
        let location = self.panes[index].tab().path.clone();
        // A layout can show the same folder with different views. Keep changes
        // inside that tab until it navigates away.
        #[cfg(target_os = "macos")]
        if let Some(mut view) = self.panes[index].tab().workspace_view {
            match change {
                FolderViewChange::Mode(mode) => {
                    if mode != FolderMode::List {
                        self.panes[index].tab_mut().clear_inline();
                    }
                    view.mode = mode;
                }
                FolderViewChange::Hidden(hidden) => {
                    view.hidden = hidden;
                    if !hidden {
                        self.panes[index].tab_mut().hide_dot_file_selection();
                    }
                }
                FolderViewChange::Density(density) => view.density = density,
                FolderViewChange::Sort(key) => {
                    view.order = FileOrder {
                        key,
                        descending: current.order.key == key && !current.order.descending,
                    };
                }
            }
            self.panes[index].tab_mut().workspace_view = Some(view);
            return;
        }
        let view = self.folder_views.entry(location.clone()).or_default();
        match change {
            FolderViewChange::Mode(mode) => {
                view.mode = Some(mode);
                view.grid = None;
                if mode != FolderMode::List {
                    for tab in self.panes.iter_mut().flat_map(|pane| &mut pane.tabs) {
                        #[cfg(target_os = "macos")]
                        if tab.workspace_view.is_some() {
                            continue;
                        }
                        if tab.path == location {
                            tab.clear_inline();
                        }
                    }
                }
            }
            FolderViewChange::Hidden(hidden) => {
                view.hidden = Some(hidden);
                if !hidden {
                    for tab in self.panes.iter_mut().flat_map(|pane| &mut pane.tabs) {
                        if tab.path == location {
                            tab.hide_dot_file_selection();
                        }
                    }
                }
            }
            FolderViewChange::Density(density) => view.density = Some(density),
            FolderViewChange::Sort(key) => {
                view.order = Some(FileOrder {
                    key,
                    descending: current.order.key == key && !current.order.descending,
                });
            }
        }
    }

    pub(super) fn drop_files(&mut self, request: DropRequest, ctx: &egui::Context) {
        let DropRequest {
            sources,
            destination,
            pane,
            kind,
        } = request;
        if sources.is_empty() || !self.drop_enabled() {
            return;
        }
        self.active = pane;
        self.start_transfer(
            ctx,
            if kind == TransferKind::Move {
                crate::i18n::text!("Перемещение файлов")
            } else {
                crate::i18n::text!("Копирование файлов")
            },
            sources,
            destination,
            kind,
            false,
        );
    }

    pub(super) fn open_in_zed(&mut self, path: Location, text_only: bool, ctx: &egui::Context) {
        use crate::{i18n, zed};
        #[cfg(target_os = "macos")]
        if self.block_sftp_launch(&path) {
            return;
        }

        if self.application_job.is_some() {
            return;
        }
        if path.is_archive() {
            self.notice = Some((i18n::zed::open_error(&path, &zed::OpenError::Archive), true));
            return;
        }
        let status = i18n::text!("Открытие файла в Zed…");
        #[cfg(target_os = "macos")]
        {
            let target = path.clone();
            match spawn_application(ctx, move |report| report(zed::open(&target, text_only))) {
                Ok(result) => {
                    let document = path.local().is_some()
                        && self
                            .tab()
                            .entries
                            .iter()
                            .any(|e| e.path == path && !e.is_dir);
                    self.application_job = Some(ApplicationJob::Zed {
                        document,
                        path,
                        result,
                        activity: self.activity.writer(),
                    });
                    self.notice = Some((status.into(), false));
                }
                Err(error) => {
                    self.notice = Some((
                        i18n::zed::open_error(&path, &zed::OpenError::WorkerStart(error)),
                        true,
                    ));
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        self.launch_application(ctx, status, move |report| {
            report(
                zed::open(&path, text_only)
                    .map(|request| i18n::zed::open_request(request).into())
                    .map_err(|error| i18n::zed::open_error(&path, &error)),
            );
        });
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn launch_application(
        &mut self,
        ctx: &egui::Context,
        status: &str,
        launch: impl FnOnce(ApplicationReporter<Result<String, String>>) + Send + 'static,
    ) {
        if self.application_job.is_some() {
            return;
        }
        match spawn_application(ctx, launch) {
            Ok(result) => {
                self.application_job = Some(ApplicationJob::External(result));
                self.notice = Some((status.into(), false));
            }
            Err(error) => {
                self.notice = Some((
                    crate::tr_format!("Could not start the application. {error}", error = error),
                    true,
                ));
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn launch_configured(
        &mut self,
        ctx: &egui::Context,
        status: &str,
        invocation: crate::tools::launch::Invocation,
    ) {
        use crate::i18n::launch::invocation_error;
        use crate::tools::launch::InvocationError;
        if self.application_job.is_some() {
            return;
        }
        let details = invocation.details.clone();
        match spawn_application(ctx, move |report| invocation.launch(report)) {
            Ok(result) => {
                self.application_job = Some(ApplicationJob::Configured { details, result });
                self.notice = Some((status.into(), false));
            }
            Err(error) => {
                self.notice = Some((
                    invocation_error(&details, &InvocationError::WorkerStart(error)),
                    true,
                ));
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn launch_system_open(
        &mut self,
        mode: system_open::Mode,
        path: PathBuf,
        source: Option<Location>,
        ctx: &egui::Context,
    ) {
        if self.system_open_jobs.is_empty() {
            self.system_open_error = None;
        }
        let target = path.clone();
        match spawn_application(ctx, move |report| report(mode.handoff(&target))) {
            Ok(result) => self.system_open_jobs.push(SystemOpenJob {
                activity: self.activity.writer(),
                mode,
                path,
                source,
                result,
            }),
            Err(error) => {
                let error = system_open::Error::StartWorker(error);
                let message =
                    crate::i18n::launch::system_open_error(mode, &path, source.as_ref(), &error);
                append_system_open_error(&mut self.system_open_error, message);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn poll_system_open(&mut self, ctx: &egui::Context) {
        let notice = &mut self.system_open_error;
        self.system_open_jobs.retain(|job| {
            let Some(result) =
                application_result(&job.result, || system_open::Error::WorkerStopped)
            else {
                return true;
            };
            if let Err(error) = result {
                let message = crate::i18n::launch::system_open_error(
                    job.mode,
                    &job.path,
                    job.source.as_ref(),
                    &error,
                );
                append_system_open_error(notice, message);
            } else if matches!(job.mode, system_open::Mode::Open) && job.source.is_none() {
                job.activity.opened(&job.path);
            }
            false
        });
        if !self.system_open_jobs.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    pub(super) fn action(&mut self, action: Action, ctx: &egui::Context) {
        // A refresh or a completed job may select ordinary rows behind the flat view.
        #[cfg(target_os = "macos")]
        if self.flat_active()
            && matches!(
                action,
                Action::Copy(_)
                    | Action::Paste(_)
                    | Action::NewFolder
                    | Action::NewFile(_)
                    | Action::PasteAsFile(_)
                    | Action::Rename
                    | Action::ChangePermissions
                    | Action::Trash
                    | Action::Transfer(_)
                    | Action::CreateLink
                    | Action::CreateArchive
                    | Action::ExtractArchive
                    | Action::MoveSelection { .. }
                    | Action::ToggleCursorSelection
                    | Action::InlineStep { .. }
                    | Action::TypeSelect(_)
            )
        {
            return;
        }
        if self.tab().path.is_archive()
            && matches!(
                action,
                Action::Copy(_)
                    | Action::Paste(_)
                    | Action::NewFolder
                    | Action::CreateArchive
                    | Action::Trash
                    | Action::Transfer(_)
                    | Action::Properties
                    | Action::Reveal
            )
        {
            self.notice = Some((crate::i18n::archive_read_only().into(), true));
            return;
        }
        match action {
            #[cfg(target_os = "macos")]
            Action::GitBranches(index, tab) => self.open_git_branches(index, tab, ctx),
            #[cfg(target_os = "macos")]
            Action::PreviewWithExtension(path, focus) => {
                self.open_extensions(Some(path), Some(focus), ctx)
            }
            Action::Shortcut(command) => self.run_shortcut(command, ctx),
            #[cfg(target_os = "macos")]
            Action::TypeSelect(text) => {
                let view = self.folder_view(self.active);
                let tab = self.tab_mut();
                if tab.type_select(&text, view, std::time::Instant::now()) {
                    tab.focus_cursor(ctx);
                }
            }
            Action::MoveSelection { delta, extend } => {
                let view = self.folder_view(self.active);
                self.tab_mut().move_selection(delta, view, extend);
                self.tab().focus_cursor(ctx);
            }
            Action::ToggleCursorSelection => {
                let view = self.folder_view(self.active);
                let tab = self.tab_mut();
                let visible = tab.visible(view);
                if let Some(index) = visible
                    .iter()
                    .copied()
                    .find(|&index| Some(&tab.entries[index].path) == tab.cursor.as_ref())
                {
                    tab.choose(index, &visible, egui::Modifiers::COMMAND);
                    tab.focus_cursor(ctx);
                }
            }
            Action::ClearSelection => {
                let view = self.folder_view(self.active);
                let tab = self.tab_mut();
                if !tab.selected.is_empty() {
                    tab.remember_selection(&tab.visible(view));
                }
                tab.selected.clear();
                tab.cursor = None;
                tab.anchor = None;
                tab.column_reveal = None;
                tab.filter.clear();
            }
            Action::ToggleFolder(pane, tab, path) => {
                if self.panes[pane].tab().id == tab && (pane == 0 || self.settings.split) {
                    let view = self.folder_view(pane);
                    self.active = pane;
                    self.tab_mut().toggle_inline(&path, view, ctx);
                }
            }
            Action::InlineStep { right } => {
                let view = self.folder_view(self.active);
                if view.mode == FolderMode::List {
                    self.tab_mut().step_inline(right, view, ctx);
                }
            }
            Action::ColumnStep { right } => {
                if self.folder_view(self.active).mode == FolderMode::Columns {
                    let navigation = if right {
                        ColumnNavigation::Right
                    } else {
                        ColumnNavigation::Left
                    };
                    self.navigate_columns(self.active, navigation, ctx);
                }
            }
            Action::FolderView {
                pane,
                tab,
                location,
                change,
            } => {
                let current = self.panes[pane].tab();
                if current.id == tab && current.path == location {
                    self.change_folder_view(pane, change);
                    self.active = pane;
                    ctx.request_repaint();
                }
            }
            Action::ColumnNavigation {
                pane,
                tab,
                location,
                navigation,
            } => {
                let current = self.panes[pane].tab();
                if current.id == tab
                    && current.path == location
                    && self.folder_view(pane).mode == FolderMode::Columns
                    && (self.settings.split || pane == 0)
                {
                    self.navigate_columns(pane, navigation, ctx);
                }
            }
            #[cfg(target_os = "macos")]
            Action::ConnectSmb => {
                if !self.smb.busy() {
                    self.remember_dialog_file_focus(ctx);
                    self.dialog = Some(Dialog::ConnectSmb(Box::new(self.smb.form())));
                    self.dialog_focus = true;
                }
            }
            #[cfg(target_os = "macos")]
            Action::OpenSmb(index) => self.open_smb(index, ctx),
            #[cfg(target_os = "macos")]
            Action::DisconnectSmb(index) => self.disconnect_smb(index, ctx),
            #[cfg(target_os = "macos")]
            Action::BrowseWebDav => self.open_webdav(ctx),
            Action::ConnectSftp => {
                let mut form = SftpForm::default();
                if let Location::Sftp { endpoint, path } = &self.tab().path {
                    form.host = endpoint.host.clone();
                    form.port = endpoint.port;
                    form.user = endpoint.user.clone();
                    form.key = endpoint
                        .key
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    form.path = path.display().to_string();
                }
                self.sftp_form = Some(form);
            }
            Action::Focus(i) => self.active = i,
            Action::SearchFilter(i) => {
                self.active = i;
                self.search_from_filter(ctx);
            }
            Action::Navigate(i, p) => {
                self.active = i;
                self.panes[i].tab_mut().navigate(p, ctx);
            }
            Action::BookmarkSlot(slot) => {
                if let Some(location) = self
                    .bookmarks
                    .iter()
                    .find(|bookmark| bookmark.shortcut == Some(slot))
                    .map(|bookmark| bookmark.location.clone())
                {
                    self.action(Action::Navigate(self.active, location), ctx);
                }
            }
            #[cfg(target_os = "macos")]
            Action::SaveWorkspaceLayout => {
                self.dialog = Some(Dialog::SaveWorkspaceLayout {
                    name: String::new(),
                    include_terminal: self.last_linked_folder.is_some(),
                });
                self.dialog_focus = true;
            }
            Action::SaveWorkspace => {
                self.dialog = Some(Dialog::WorkspaceName {
                    editing: None,
                    name: String::new(),
                });
                self.dialog_focus = true;
            }
            Action::OpenWorkspace(index) => {
                #[cfg(target_os = "macos")]
                if self
                    .workspaces
                    .get(index)
                    .is_some_and(|entry| entry.layout.is_some())
                {
                    self.dialog = Some(Dialog::RestoreWorkspace(index));
                    self.dialog_focus = true;
                    return;
                }
                self.open_workspace(index, ctx);
            }
            Action::RenameWorkspace(index) => {
                if let Some(workspace) = self.workspaces.get(index) {
                    self.dialog = Some(Dialog::WorkspaceName {
                        editing: Some(index),
                        name: workspace.name.clone(),
                    });
                    self.dialog_focus = true;
                }
            }
            Action::RemoveWorkspace(index) => {
                if index < self.workspaces.len() {
                    self.workspaces.remove(index);
                }
            }
            #[cfg(target_os = "macos")]
            Action::GitFileHistory(pane, path, focus) => {
                self.open_git_history(pane, path, Some(focus), ctx)
            }
            #[cfg(target_os = "macos")]
            Action::FollowLog(pane, path, focus) => {
                self.open_live_log(pane, path, Some(focus), ctx)
            }
            Action::OpenInZed(i, path) => {
                self.active = i;
                self.open_in_zed(path, false, ctx);
            }
            #[cfg(target_os = "macos")]
            Action::OpenExternalEditor(path) => self.open_external_editor(path, ctx),
            #[cfg(target_os = "macos")]
            Action::ConfigureExternalEditors => self.configure_external_editors(ctx),
            #[cfg(target_os = "macos")]
            Action::OfflineSftp => self.open_offline_sftp(ctx),
            #[cfg(target_os = "macos")]
            Action::OpenLinkedZsh(pane) => self.open_linked_zsh(pane, ctx),
            Action::OpenTerminal(folder) => {
                if !crate::terminal::available(&folder) {
                    return;
                }
                #[cfg(target_os = "macos")]
                self.open_terminal(folder, ctx);
            }
            #[cfg(target_os = "macos")]
            Action::ManageCustomActions => {
                self.remember_dialog_file_focus(ctx);
                self.dialog = Some(Dialog::EditCustomActions(Box::new(
                    super::custom_actions::Editor::new(self.settings.custom_actions.clone()),
                )));
                self.dialog_focus = true;
            }
            #[cfg(target_os = "macos")]
            Action::CustomActions => self.open_custom_action_preview(ctx),
            #[cfg(target_os = "macos")]
            Action::SetSftpReadOnly(account, read_only) => {
                self.change_sftp_access(account, read_only, ctx);
            }
            #[cfg(target_os = "macos")]
            Action::SetSftpEnvironment(route, environment) => {
                self.settings.sftp_environments.set(route, environment);
                ctx.request_repaint();
            }
            Action::OpenEmbeddedTerminal(folder) => {
                if !crate::terminal::available(&folder) {
                    return;
                }
                #[cfg(target_os = "macos")]
                self.open_embedded_terminal(folder, ctx);
            }
            Action::Open(pane, location) => self.open_entry(pane, location, ctx),
            Action::History(index, delta) => {
                self.active = index;
                self.navigate_history(index, delta, ctx);
            }
            Action::Back => self.navigate_history(self.active, -1, ctx),
            Action::Forward => self.navigate_history(self.active, 1, ctx),
            Action::Up => {
                if self.folder_view(self.active).mode == FolderMode::Columns {
                    self.navigate_columns(self.active, ColumnNavigation::Left, ctx);
                } else if let Some(parent) = self.tab().path.parent() {
                    self.tab_mut().navigate(parent, ctx);
                }
            }
            Action::Properties => {
                let selected = self.selected();
                if self.properties.is_none() && crate::properties::Properties::available(&selected)
                {
                    self.properties = Some(crate::properties::Properties::start(selected, ctx));
                }
            }
            #[cfg(target_os = "macos")]
            Action::Refresh if self.flat_active() => self.refresh_flat_files(ctx),
            Action::Refresh => {
                self.thumbnails.refresh();
                self.refresh(ctx);
            }
            Action::NewTab(i) => {
                let pane = &mut self.panes[i];
                let path = pane.tab().path.clone();
                pane.insert_selected_tab(pane.tabs.len(), Tab::new(path, ctx));
                self.active = i;
            }
            Action::CloseTab(i, t) => {
                self.panes[i].close_tab(t);
            }
            Action::TogglePinTab(i, t) => self.panes[i].toggle_pin(t),
            #[cfg(target_os = "macos")]
            Action::TabGroup(i, op) => self.tab_group_action(i, op, ctx),
            Action::DuplicateTab(i, t) => {
                let pane = &mut self.panes[i];
                let tab = Tab::new(pane.tabs[t].path.clone(), ctx);
                #[cfg(target_os = "macos")]
                let tab = {
                    let mut duplicate = tab;
                    duplicate.group = pane.tabs[t].group;
                    duplicate
                };
                let slot = (t + 1).max(pane.pinned_count());
                pane.insert_selected_tab(slot, tab);
                self.active = i;
            }
            Action::ReopenTab(i) => {
                if self.panes[i].reopen_tab(ctx) {
                    self.active = i;
                }
            }
            Action::Copy(cut) => self.copy_files(cut),
            #[cfg(target_os = "macos")]
            Action::CompatibleNames(return_focus) => self.open_compatible_names(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::PhotoSets(focus) => self.open_photo_sets(focus, ctx),
            #[cfg(target_os = "macos")]
            Action::CardImport(focus) => self.open_card_import(focus, ctx),
            #[cfg(target_os = "macos")]
            Action::DocumentCheck(focus) => self.open_document_check(focus, ctx),
            #[cfg(target_os = "macos")]
            Action::CopyToMany(focus) => self.open_multi_copy(focus, ctx),
            #[cfg(target_os = "macos")]
            Action::Distribute => self.open_copy_destinations(None, ctx, true),
            #[cfg(target_os = "macos")]
            Action::MountedVolumes => self.open_volumes(ctx),
            #[cfg(target_os = "macos")]
            Action::TimeMachine => self.open_time_machine(ctx),
            #[cfg(target_os = "macos")]
            Action::OfflineCatalog => self.open_offline_catalog(ctx),
            #[cfg(target_os = "macos")]
            Action::FolderSnapshots => self.open_folder_snapshots(ctx),
            #[cfg(target_os = "macos")]
            Action::FolderRules => self.open_folder_rules(ctx),
            #[cfg(target_os = "macos")]
            Action::FileMacros => self.open_file_macros(ctx),
            #[cfg(target_os = "macos")]
            Action::SyncEvents => self.open_sync_events(ctx),
            Action::Paste(move_here) if self.drop_enabled() => self.paste_files(move_here, ctx),
            Action::Transfer(kind) if !self.conflict_open() && self.settings.split => {
                let sources = self.selected();
                let destination = self.panes[1 - self.active].tab().path.clone();
                self.start_transfer(
                    ctx,
                    if kind == TransferKind::Move {
                        crate::i18n::text!("Перемещение в соседнюю панель")
                    } else {
                        crate::i18n::text!("Копирование в соседнюю панель")
                    },
                    sources,
                    destination,
                    kind,
                    false,
                );
            }
            #[cfg(target_os = "macos")]
            Action::NewFile(return_focus) => self.open_new_file(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::PasteAsFile(return_focus) => self.open_paste_as_file(return_focus, ctx),
            Action::NewFolder if !self.conflict_open() => {
                self.remember_dialog_file_focus(ctx);
                self.dialog = Some(Dialog::NewFolder {
                    parent: self.tab().path.clone(),
                    name: String::new(),
                });
                self.dialog_focus = true;
            }
            #[cfg(target_os = "macos")]
            Action::CreateLink if !self.conflict_open() => {
                let Some(directory) = self.tab().path.local().map(Path::to_owned) else {
                    self.notice = Some((
                        crate::i18n::text!("Создание ссылок доступно в локальных папках").into(),
                        true,
                    ));
                    return;
                };
                let target = match self.selected().as_slice() {
                    [selected] => selected.path().to_str().unwrap_or_default().to_owned(),
                    _ => String::new(),
                };
                self.remember_dialog_file_focus(ctx);
                self.dialog = Some(Dialog::CreateLink(super::link_dialog::LinkDialog::new(
                    directory, target,
                )));
                self.dialog_focus = true;
            }
            Action::Rename if !self.conflict_open() => self.open_rename_dialog(ctx),
            Action::ChangePermissions if !self.conflict_open() && self.tab().path.remote() => {
                let sources = self.selected();
                if !sources.is_empty() && sources.iter().all(Location::remote) {
                    self.remember_dialog_file_focus(ctx);
                    self.dialog = Some(Dialog::ChangePermissions(Box::new(
                        super::permissions::PermissionsDialog::new(sources),
                    )));
                    self.dialog_focus = true;
                }
            }
            Action::CreateArchive if !self.conflict_open() => {
                let sources = self.selected();
                if !sources.is_empty() {
                    self.remember_dialog_file_focus(ctx);
                    self.dialog = Some(Dialog::CreateArchive {
                        sources,
                        directory: self.tab().path.clone(),
                        name: crate::i18n::text!("Архив").into(),
                        format: crate::archive::Format::Zip,
                        password: zeroize::Zeroizing::new(String::new()),
                    });
                    self.dialog_focus = true;
                }
            }
            Action::ExtractArchive if !self.conflict_open() => {
                self.open_extract_archive_dialog(ctx)
            }
            Action::VerifyArchive if !self.conflict_open() => {
                if let Some(archive) = self.archive_to_verify(&self.selected()) {
                    self.remember_dialog_file_focus(ctx);
                    self.dialog = Some(Dialog::VerifyArchive {
                        archive,
                        password: zeroize::Zeroizing::new(String::new()),
                    });
                    self.dialog_focus = true;
                }
            }
            Action::CreateChecksumManifest if !self.conflict_open() => {
                let tab = self.tab();
                if tab
                    .selected_file_count(&tab.visible(self.folder_view(self.active)))
                    .is_some()
                {
                    let directory = tab.path.clone();
                    let sources = self.selected();
                    self.remember_dialog_file_focus(ctx);
                    self.dialog = Some(Dialog::CreateChecksumManifest {
                        sources,
                        directory,
                        name: "SHA256SUMS".into(),
                    });
                    self.dialog_focus = true;
                }
            }
            Action::VerifyChecksumManifest if !self.conflict_open() => {
                let tab = self.tab();
                if tab.selected_file_count(&tab.visible(self.folder_view(self.active))) == Some(1)
                    && let Some(manifest) = self.selected().into_iter().next()
                {
                    let label = Command::VerifyChecksumManifest.label();
                    let description = format!("{label} · {manifest}");
                    self.start_stoppable_file_job(ctx, label, description, move |progress| {
                        let result = crate::vfs::verify_checksum_manifest(&manifest, progress);
                        super::file_result::FileResult::VerifyChecksum { manifest, result }
                    });
                }
            }
            Action::CompareFolders(return_focus) => {
                self.open_directory_comparison(return_focus, ctx)
            }
            Action::CompareFiles(return_focus) => self.open_file_comparison(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::FindDuplicates(return_focus) => self.open_duplicates(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::DiskUsage(return_focus) => self.open_disk_usage(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::ProjectCleanup(return_focus) => self.open_project_cleanup(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::Collections(return_focus) => self.open_collections(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::SimilarImages => self.open_similar_images(ctx),
            #[cfg(target_os = "macos")]
            Action::CompareImages => self.open_image_compare(ctx),
            #[cfg(target_os = "macos")]
            Action::ExportImages => self.open_image_export(ctx, false),
            #[cfg(target_os = "macos")]
            Action::PrivateImages => self.open_image_export(ctx, true),
            #[cfg(target_os = "macos")]
            Action::SearchArchives => self.open_archive_search(ctx, None),
            #[cfg(target_os = "macos")]
            Action::FinderTags(path) => self.open_finder_tags(path, ctx),
            #[cfg(target_os = "macos")]
            Action::SyncFolders(return_focus) => self.open_folder_sync(return_focus, ctx),
            #[cfg(target_os = "macos")]
            Action::MergeFolders(return_focus) => self.open_folder_merge(return_focus, ctx),
            Action::Trash if !self.conflict_open() => {
                let paths = self.selected();
                if !paths.is_empty() {
                    self.remember_dialog_file_focus(ctx);
                    self.dialog = Some(Dialog::Trash { paths });
                    self.dialog_focus = true;
                }
            }
            Action::AddToArchive if !self.conflict_open() && self.tab().path.is_archive() => {
                let sources = self.archive_add_sources();
                if sources.is_empty() {
                    self.notice = Some((
                        crate::i18n::text!("Выберите файлы или папки в соседней панели").into(),
                        true,
                    ));
                } else {
                    self.open_archive_edit(
                        ArchiveEdit::Add {
                            folder: self.tab().path.path().to_owned(),
                            sources,
                        },
                        ctx,
                    );
                }
            }
            Action::RemoveFromArchive if !self.conflict_open() && self.tab().path.is_archive() => {
                let paths: Vec<_> = self
                    .selected()
                    .into_iter()
                    .map(|path| path.path().to_owned())
                    .collect();
                if !paths.is_empty() {
                    self.open_archive_edit(ArchiveEdit::Remove(paths), ctx);
                }
            }
            Action::Bookmark => {
                let path = self.tab().path.clone();
                if !self
                    .bookmarks
                    .iter()
                    .any(|bookmark| bookmark.location == path)
                {
                    self.bookmarks.push(Bookmark::new(path));
                }
            }
            Action::Reveal => self.reveal_selection(ctx),
            Action::CopyPath => {
                let paths = self.selected();
                ctx.copy_text(if paths.is_empty() {
                    self.tab().path.display().to_string()
                } else {
                    paths
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
            }
            _ => {}
        }
        #[cfg(target_os = "macos")]
        self.follow_navigation(ctx, None);
    }

    #[cfg(target_os = "macos")]
    fn open_custom_action_preview(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.tab().path.local().map(Path::to_owned) else {
            return;
        };
        let Some(files) = self
            .selected()
            .into_iter()
            .map(|location| match location {
                Location::Local(path) => Some(path),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .filter(|files| !files.is_empty())
        else {
            return;
        };
        self.remember_dialog_file_focus(ctx);
        self.dialog = Some(
            match super::custom_actions::Preview::new(
                folder,
                files,
                self.settings.custom_actions.clone(),
            ) {
                Some(preview) => Dialog::RunCustomAction(Box::new(preview)),
                None => Dialog::EditCustomActions(Box::new(super::custom_actions::Editor::new(
                    Vec::new(),
                ))),
            },
        );
        self.dialog_focus = true;
    }

    #[cfg(target_os = "macos")]
    fn open_terminal(&mut self, folder: Location, ctx: &egui::Context) {
        if self.block_sftp_launch(&folder) {
            return;
        }
        use crate::terminal::{open, OpenError};

        if self.application_job.is_some() {
            return;
        }
        let target = folder.clone();
        match spawn_application(ctx, move |report| report(open(&target))) {
            Ok(result) => {
                self.application_job = Some(ApplicationJob::Terminal { folder, result });
                self.notice = Some((crate::i18n::text!("Открытие терминала…").into(), false));
            }
            Err(error) => {
                self.notice = Some((
                    crate::i18n::terminal::open_error(&folder, &OpenError::StartWorker(error)),
                    true,
                ));
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn open_linked_zsh(&mut self, pane: usize, ctx: &egui::Context) {
        let folder = &self.panes[pane].tab().path;
        let Some(path) = folder.local().filter(|path| path.is_absolute()) else {
            return;
        };
        if let Some(terminal) = self
            .embedded_terminal
            .as_mut()
            .filter(|terminal| !terminal.finished())
        {
            if terminal.relink(ctx) {
                self.active = pane;
            } else {
                self.notice = Some((crate::i18n::text!("Уже открыт другой терминал. Закройте его, когда закончите работу, чтобы открыть связанную zsh.").into(), false));
            }
            return;
        }
        match crate::terminal::embedded::Panel::linked(path, ctx) {
            Ok(terminal) => {
                self.active = pane;
                self.embedded_terminal = Some(terminal);
            }
            Err(error) => {
                self.notice = Some((crate::i18n::terminal::embedded_error(folder, &error), true));
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn open_embedded_terminal(&mut self, folder: Location, ctx: &egui::Context) {
        if self.block_sftp_launch(&folder) {
            return;
        }
        if let Some(terminal) = self
            .embedded_terminal
            .as_mut()
            .filter(|terminal| !terminal.finished())
        {
            terminal.focus(ctx);
            return;
        }
        match crate::terminal::embedded::Panel::open(&folder, ctx) {
            Ok(terminal) => self.embedded_terminal = Some(terminal),
            Err(error) => {
                self.notice = Some((crate::i18n::terminal::embedded_error(&folder, &error), true))
            }
        }
    }

    fn open_entry(&mut self, pane: usize, location: Location, ctx: &egui::Context) {
        self.active = pane;
        let entry = self.panes[pane]
            .tab()
            .entries
            .iter()
            .find(|entry| entry.path == location);
        #[cfg(target_os = "macos")]
        if let Some(problem) = entry
            .and_then(|entry| entry.metadata.link_status)
            .and_then(crate::i18n::link_problem)
        {
            self.notice = Some((problem.into(), true));
            return;
        }
        let directory = entry.is_some_and(|entry| entry.is_dir && !entry.is_application());
        let browse = if directory {
            Some(location.clone())
        } else {
            location.browse_archive()
        };
        if let Some(browse) = browse {
            if browse.is_archive() {
                self.notice = None;
            }
            if self.folder_view(pane).mode == FolderMode::Columns {
                self.navigate_columns(pane, ColumnNavigation::Browse(browse), ctx);
            } else {
                self.panes[pane].tab_mut().navigate(browse, ctx);
            }
        } else if location.is_archive() {
            self.notice = Some((crate::i18n::archive_read_only().into(), true));
        } else if location.remote() {
            self.open_in_zed(location, true, ctx);
        } else if let Some(path) = location.local() {
            #[cfg(target_os = "macos")]
            self.launch_system_open(system_open::Mode::Open, path.to_owned(), None, ctx);
            #[cfg(not(target_os = "macos"))]
            if let Err(e) = open::that_detached(path) {
                self.notice = Some((crate::tr_format!("Could not open file: {e}", e = e), true));
            }
        }
    }

    fn open_rename_dialog(&mut self, ctx: &egui::Context) {
        let selected = self.selected();
        if self.tab().path.is_archive() {
            if let [source] = selected.as_slice() {
                self.open_archive_edit(
                    ArchiveEdit::Rename {
                        entry: source.path().to_owned(),
                        name: file_name(source),
                    },
                    ctx,
                );
            }
            return;
        }
        if !selected.is_empty() {
            self.remember_dialog_file_focus(ctx);
            self.dialog = Some(if selected.len() == 1 {
                let source = selected.into_iter().next().unwrap();
                let name = file_name(&source);
                Dialog::Rename { source, name }
            } else {
                Dialog::BatchRename(Box::new(super::batch_rename::BatchRenameDialog::new(
                    selected,
                    #[cfg(target_os = "macos")]
                    self.settings.sftp_access.blocks(&self.tab().path),
                )))
            });
            self.dialog_focus = true;
        }
    }

    fn open_extract_archive_dialog(&mut self, ctx: &egui::Context) {
        let Some(parent) = self
            .tab()
            .path
            .archive_source()
            .and_then(std::path::Path::parent)
        else {
            return;
        };
        let sources = self.selected();
        if !sources.is_empty() {
            let archive_directory = Location::Local(parent.to_owned());
            let peer = self.panes[1 - self.active].tab().path.clone();
            let other = (self.settings.split && !peer.is_archive() && peer != archive_directory)
                .then_some(peer);
            self.remember_dialog_file_focus(ctx);
            self.dialog = Some(Dialog::ExtractArchive {
                sources,
                address: archive_directory.display(),
                archive_directory,
                other,
                password: zeroize::Zeroizing::new(String::new()),
            });
            self.dialog_focus = true;
        }
    }

    fn reveal_selection(&mut self, ctx: &egui::Context) {
        let location = self
            .selected()
            .first()
            .cloned()
            .unwrap_or_else(|| self.tab().path.clone());
        let Some(path) = location.local() else {
            self.notice = Some((
                crate::i18n::text!("SFTP нельзя показать в системном файловом менеджере").into(),
                true,
            ));
            return;
        };
        #[cfg(target_os = "macos")]
        self.launch_system_open(system_open::Mode::Reveal, path.to_owned(), None, ctx);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = ctx;
            if let Err(e) = open::that_detached(path.parent().unwrap_or(path)) {
                self.notice = Some((crate::tr_format!("Could not reveal file: {e}", e = e), true));
            }
        }
    }

    pub(super) fn navigate_columns(
        &mut self,
        pane: usize,
        navigation: ColumnNavigation,
        ctx: &egui::Context,
    ) {
        let tab = self.panes[pane].tab();
        let (directory, selection) = match navigation {
            ColumnNavigation::Left => {
                let Some(parent) = tab.path.parent() else {
                    return;
                };
                let reveal = if !parent.is_archive() {
                    tab.path
                        .archive_source()
                        .map(|file| Location::Local(file.to_owned()))
                } else {
                    None
                };
                (parent, Some(reveal.unwrap_or_else(|| tab.path.clone())))
            }
            ColumnNavigation::Right => {
                let visible = tab.visible(self.folder_view(pane));
                let Some(entry) = visible
                    .iter()
                    .map(|&index| &tab.entries[index])
                    .find(|entry| tab.cursor.as_ref() == Some(&entry.path))
                else {
                    return;
                };
                let directory = if entry.is_dir && !entry.is_application() {
                    entry.path.clone()
                } else if let Some(archive) = entry.path.browse_archive() {
                    archive
                } else {
                    return;
                };
                (directory, None)
            }
            ColumnNavigation::Open(path) => {
                if tab.entries.iter().any(|entry| entry.path == path)
                    || self.panes[pane].columns.contains_application(&path)
                {
                    self.action(Action::Open(pane, path), ctx);
                }
                return;
            }
            ColumnNavigation::Browse(directory) => (directory, None),
            ColumnNavigation::Reveal(path) => {
                let Some(parent) = path.parent() else {
                    return;
                };
                (parent, Some(path))
            }
        };
        Self::restore_focus(ctx, None);
        self.active = pane;
        if directory == tab.path {
            return;
        }
        let show_hidden = self
            .folder_views
            .get(&directory)
            .and_then(|view| view.hidden)
            .unwrap_or(self.settings.hidden);
        let selection = selection.filter(|path| show_hidden || !is_dot_file(path.path()));
        self.panes[pane]
            .tab_mut()
            .navigate_column(directory, selection, ctx);
    }

    pub(super) fn navigate_history(&mut self, pane: usize, delta: isize, ctx: &egui::Context) {
        let in_columns = self.folder_view(pane).mode == FolderMode::Columns;
        let tab = self.panes[pane].tab_mut();
        let previous = tab.path.clone();
        let browsing_columns = in_columns || tab.browse_columns;
        tab.history_go(delta, ctx);
        let archive_boundary = |child: &Location, parent: &Location| {
            child.is_archive()
                && parent.local().is_some()
                && child.parent().as_ref() == Some(parent)
        };
        if browsing_columns
            && previous != tab.path
            && (previous.same_backend(&tab.path)
                || archive_boundary(&previous, &tab.path)
                || archive_boundary(&tab.path, &previous))
        {
            tab.browse_columns = true;
        }
        #[cfg(target_os = "macos")]
        self.follow_navigation(ctx, Some(delta));
    }

    pub(super) fn toggle_split(&mut self) {
        self.settings.split = !self.settings.split;
        if !self.settings.split {
            #[cfg(target_os = "macos")]
            {
                self.linked_navigation = None;
            }
            self.panes[1].tab_mut().address_completion.suspend();
            self.active = 0;
        }
    }

    pub(super) fn apply_selection(&mut self, change: SelectionChange, ctx: &egui::Context) {
        if matches!(change, SelectionChange::Restore) && self.tab().previous_selection.is_none() {
            return;
        }
        let view = self.folder_view(self.active);
        if matches!(change, SelectionChange::All) {
            self.tab_mut().change_selection(view, change);
            return;
        }
        let rule = matches!(change, SelectionChange::Matches(_));
        let focused = self
            .file_row_focus(ctx)
            .is_some_and(|(pane, _)| pane == self.active)
            || self.tab().focused_cursor(ctx).is_some();
        self.tab_mut().change_selection(view, change);
        let tab = self.tab();
        if focused {
            Self::restore_focus(ctx, tab.cursor.as_ref().map(|path| tab.entry_id(path)));
        }
        let modal_row_focus = self
            .dialog_file_focus
            .as_ref()
            .is_some_and(|(id, _)| *id == tab.id);
        if modal_row_focus {
            self.dialog_file_focus = tab.cursor.clone().map(|path| (tab.id, path));
        }
        if focused || modal_row_focus {
            let tab = self.tab_mut();
            tab.scroll_to = tab.cursor.clone();
        }
        if rule {
            self.notice = self.tab().selected.is_empty().then(|| {
                (
                    crate::i18n::text!("Нет подходящих видимых объектов").into(),
                    false,
                )
            });
        }
        ctx.request_repaint();
    }

    pub(super) fn archive_to_verify(&self, selected: &[Location]) -> Option<PathBuf> {
        let tab = self.tab();
        if let Some(archive) = tab.path.archive_source() {
            return Some(archive.to_owned());
        }
        let [file] = selected else {
            return None;
        };
        let archive = file.local()?;
        crate::archive::Format::from_path(archive)?;
        tab.entries
            .iter()
            .any(|entry| entry.path == *file && !entry.is_dir)
            .then(|| archive.to_owned())
    }

    pub(super) fn archive_add_sources(&self) -> Vec<Location> {
        let peer = 1 - self.active;
        let tab = self.panes[peer].tab();
        if self.settings.split && !tab.path.is_archive() && !tab.selected.is_empty() {
            tab.selected_visible(self.folder_view(peer))
        } else {
            Vec::new()
        }
    }

    fn open_archive_edit(&mut self, edit: ArchiveEdit, ctx: &egui::Context) {
        if let Some(archive) = self.tab().path.archive_source().map(Path::to_owned) {
            self.remember_dialog_file_focus(ctx);
            self.dialog = Some(Dialog::ArchiveEdit {
                archive,
                edit,
                password: zeroize::Zeroizing::new(String::new()),
            });
            self.dialog_focus = true;
        }
    }

    pub(super) fn run_pane_action(&mut self, action: Action, ctx: &egui::Context) {
        if self.tab().focused_cursor(ctx).is_some() {
            let tab = self.tab();
            if matches!(action, Action::Shortcut(Command::Open)) {
                let cursor = tab.cursor.as_ref();
                if let Some(path) = tab
                    .visible(self.folder_view(self.active))
                    .iter()
                    .map(|&index| &tab.entries[index].path)
                    .find(|path| Some(*path) == cursor)
                {
                    self.action(Action::Open(self.active, path.clone()), ctx);
                }
                return;
            }
            let acts_on_selection =
                matches!(
                    action,
                    Action::Copy(_)
                        | Action::Shortcut(
                            Command::Rename
                                | Command::CreateArchive
                                | Command::CreateChecksumManifest
                                | Command::VerifyChecksumManifest
                                | Command::ExtractArchive
                                | Command::RemoveFromArchive
                                | Command::Trash
                                | Command::Properties
                                | Command::ChangePermissions
                                | Command::CopyToPane
                                | Command::MoveToPane
                                | Command::EditInZed
                        )
                ) || (matches!(action, Action::Shortcut(Command::VerifyArchive))
                    && !tab.path.is_archive());
            #[cfg(target_os = "macos")]
            let acts_on_selection = acts_on_selection
                || matches!(
                    action,
                    Action::Shortcut(Command::AddToShelf | Command::BuildPdf | Command::ShareItems)
                );
            if acts_on_selection
                && !tab
                    .cursor
                    .as_ref()
                    .is_some_and(|path| tab.selected.contains(path))
            {
                // A focus-only move must never act on another file's selection.
                return;
            }
        }
        self.action(action, ctx);
    }
}
