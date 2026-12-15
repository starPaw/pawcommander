//! Transient WebDAV session for browsing and downloading into a local pane.
use super::{footer::human_size, PawCommander};
use crate::{
    i18n::text,
    webdav::{self, Endpoint, Entry, WebDavError},
};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};
use zeroize::Zeroizing;

pub(super) struct Browser {
    address: String,
    user: String,
    password: Zeroizing<String>,
    history: Vec<Endpoint>,
    entries: Vec<Entry>,
    download_folder: Option<PathBuf>,
    saved_file: Option<PathBuf>,
    closing: bool,
    worker: Option<Worker>,
    error: Option<WebDavError>,
    focus_address: bool,
    previous_focus: Option<egui::Id>,
}

fn field_id(name: &str) -> egui::Id {
    egui::Id::unique(("webdav_input", name))
}

fn clear_input_state(ctx: &egui::Context) {
    for name in ["address", "user", "password"] {
        let id = field_id(name);
        ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(id));
        ctx.memory_mut(|memory| memory.surrender_focus(id));
    }
}

enum Navigation {
    Open(Endpoint),
    Parent,
    Refresh,
}

impl Navigation {
    fn endpoint<'a>(&'a self, history: &'a [Endpoint]) -> Option<&'a Endpoint> {
        match self {
            Self::Open(endpoint) => Some(endpoint),
            Self::Parent => history.iter().rev().nth(1),
            Self::Refresh => history.last(),
        }
    }

    fn apply(self, history: &mut Vec<Endpoint>) {
        match self {
            Self::Open(endpoint) => history.push(endpoint),
            Self::Parent => {
                history.pop();
            }
            Self::Refresh => (),
        }
    }
}

enum Request {
    Browse(Navigation),
    Download(Entry, PathBuf),
}

enum Outcome {
    Listed(Navigation, Vec<Entry>),
    Saved {
        path: PathBuf,
        cleanup_warning: bool,
    },
}

type WorkerResult = Result<Outcome, WebDavError>;

struct Worker {
    reply: Receiver<WorkerResult>,
    cancelled: Arc<AtomicBool>,
    downloading: Option<String>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Browser {
    fn new(previous_focus: Option<egui::Id>, download_folder: Option<PathBuf>) -> Self {
        Self {
            address: String::new(),
            user: String::new(),
            password: Zeroizing::new(String::new()),
            history: Vec::new(),
            entries: Vec::new(),
            download_folder,
            saved_file: None,
            closing: false,
            worker: None,
            error: None,
            focus_address: true,
            previous_focus,
        }
    }

    fn start(&mut self, ctx: &egui::Context, request: Request) {
        if self.worker.is_some() {
            return;
        }
        let (endpoint, downloading) = match &request {
            Request::Browse(navigation) => (navigation.endpoint(&self.history), None),
            Request::Download(entry, _) => (self.history.last(), Some(entry.name.clone())),
        };
        let Some(endpoint) = endpoint.cloned() else {
            return;
        };
        let password = self.password.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_worker = cancelled.clone();
        let (send, reply) = mpsc::channel();
        let ctx = ctx.clone();
        self.error = None;
        self.saved_file = None;
        match std::thread::Builder::new()
            .name("pawcommander-webdav".into())
            .spawn(move || {
                let cancelled = || cancel_worker.load(Ordering::Relaxed);
                let result = match request {
                    Request::Browse(navigation) => webdav::browse(&endpoint, &password, &cancelled)
                        .map(|entries| Outcome::Listed(navigation, entries)),
                    Request::Download(entry, path) => {
                        let download =
                            webdav::download(&endpoint, &password, &entry, &path, &cancelled);
                        match download {
                            Ok(()) => Ok(Outcome::Saved {
                                path,
                                cleanup_warning: false,
                            }),
                            Err(WebDavError::SavedWithCleanupWarning) => Ok(Outcome::Saved {
                                path,
                                cleanup_warning: true,
                            }),
                            Err(error) => Err(error),
                        }
                    }
                };
                let _ = send.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.worker = Some(Worker {
                    reply,
                    cancelled,
                    downloading,
                })
            }
            Err(_) => self.error = Some(WebDavError::StartFailed),
        }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        match Endpoint::parse(&self.address, &self.user) {
            Ok(endpoint) => self.start(ctx, Request::Browse(Navigation::Open(endpoint))),
            Err(error) => self.error = Some(error),
        }
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        let result = match worker.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(WebDavError::Io),
        };
        self.worker = None;
        match result {
            Ok(Outcome::Listed(navigation, entries)) => {
                navigation.apply(&mut self.history);
                self.entries = entries;
            }
            Ok(Outcome::Saved {
                path,
                cleanup_warning,
            }) => {
                self.saved_file = Some(path);
                if cleanup_warning {
                    self.error = Some(WebDavError::SavedWithCleanupWarning);
                    self.closing = false;
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Downloads can finish while the browser is hidden and show() is not running.
    pub(super) fn poll_download(&mut self) -> bool {
        self.poll();
        self.worker
            .as_ref()
            .is_some_and(|worker| worker.downloading.is_some())
    }

    pub(super) fn shutdown(&self) {
        if let Some(worker) = &self.worker
            && worker.downloading.is_some()
        {
            worker.cancelled.store(true, Ordering::Relaxed);
            // On application exit, keep the process alive until staging is cleaned up.
            let _ = worker.reply.recv();
        }
    }

    fn show(&mut self, ctx: &egui::Context) -> bool {
        self.poll();
        let idle = self.worker.is_none();
        let mut close = false;
        let mut requested = None;
        let mut connect = false;
        let modal = egui::Modal::new(egui::Id::unique("webdav_browser")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 44.0).clamp(250.0, 640.0));
            ui.heading("WebDAV / Nextcloud");
            ui.add_space(8.0);
            if self.history.is_empty() {
                ui.add_enabled_ui(idle, |ui| {
                    let label = ui.label(text!("Адрес WebDAV"));
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.address)
                            .id(field_id("address"))
                            .desired_width(f32::INFINITY)
                            .hint_text("https://cloud.example/remote.php/dav/files/user/"),
                    ).labelled_by(label.id);
                    if self.focus_address && !ui.is_sizing_pass() {
                        response.request_focus();
                        self.focus_address = false;
                    }
                    let label = ui.label(text!("Имя пользователя"));
                    ui.add(egui::TextEdit::singleline(&mut self.user).id(field_id("user")).desired_width(f32::INFINITY))
                        .labelled_by(label.id);
                    let label = ui.label(text!("Пароль приложения"));
                    let mut password = egui::TextEdit::singleline(&mut *self.password)
                        .id(field_id("password"))
                        .password(true).desired_width(f32::INFINITY)
                        .show(ui);
                    password.response.response.labelled_by(label.id);
                    // egui records plain text in its undoer even for masked fields.
                    password.state.clear_undoer();
                    password.state.store(ctx, field_id("password"));
                    ui.small(text!("Для Nextcloud используйте WebDAV-адрес из настроек файлов и пароль приложения."));
                    connect = ui.button(text!("Подключиться")).clicked();
                });
            } else {
                let endpoint = self.history.last().expect("connected WebDAV endpoint");
                ui.add(egui::Label::new(endpoint.address()).wrap().selectable(true));
                ui.horizontal(|ui| {
                    if ui.add_enabled(idle && self.history.len() > 1,
                        egui::Button::new(text!("Родительская папка"))).clicked() {
                        requested = Some(Request::Browse(Navigation::Parent));
                    }
                    if ui.add_enabled(idle, egui::Button::new(text!("Обновить"))).clicked() {
                        requested = Some(Request::Browse(Navigation::Refresh));
                    }
                });
                if let Some(folder) = &self.download_folder {
                    ui.label(crate::tr_format!("Download folder: {path}", path = folder.display()));
                } else {
                    ui.label(text!("Чтобы скачивать файлы, откройте WebDAV из локальной папки."));
                }
                ui.separator();
                let row_height = ui.spacing().interact_size.y;
                let name_width = (ui.available_width() - 172.0).max(65.0);
                ui.horizontal(|ui| {
                    ui.add_sized([name_width, row_height], egui::Label::new(text!("Имя")).truncate());
                    ui.strong(text!("Размер"));
                });
                egui::ScrollArea::vertical()
                    .id_salt(("webdav_entries", endpoint.address()))
                    .max_height((ctx.content_rect().height() * 0.46).max(100.0))
                    .show_rows(ui, row_height, self.entries.len(), |ui, rows| {
                        for row in rows {
                            let entry = &self.entries[row];
                            ui.push_id(&entry.address, |ui| {
                                ui.horizontal(|ui| {
                                    if entry.is_dir {
                                        let button = ui.add_enabled_ui(idle, |ui| {
                                            ui.add_sized([name_width, row_height],
                                                egui::Button::new(&entry.name).truncate())
                                        }).inner;
                                        if button.on_hover_text(&entry.name).clicked() {
                                            match endpoint.child(entry) {
                                                Ok(child) => requested = Some(Request::Browse(Navigation::Open(child))),
                                                Err(error) => self.error = Some(error),
                                            }
                                        }
                                        ui.label(text!("Папка"));
                                    } else {
                                        ui.add_sized([name_width, row_height],
                                            egui::Label::new(&entry.name).truncate().selectable(true))
                                            .on_hover_text(&entry.name);
                                        let size = entry.size.map(human_size).unwrap_or_else(|| "—".into());
                                        ui.add_sized([64.0, row_height], egui::Label::new(size).truncate());
                                        let button = ui.add_enabled(idle && self.download_folder.is_some(),
                                            egui::Button::new(text!("Скачать")));
                                        ctx.accesskit_node_builder(button.id, |node| {
                                            node.set_label(crate::tr_format!("Download {name}", name = &entry.name));
                                        });
                                        if button.clicked()
                                            && let Some(folder) = &self.download_folder
                                        {
                                            // The listing resolves names to single components; download
                                            // verifies the selected name against its href again.
                                            requested = Some(Request::Download(entry.clone(), folder.join(&entry.name)));
                                        }
                                    }
                                });
                            });
                        }
                    });
                if self.entries.is_empty() {
                    ui.label(text!("Папка пуста"));
                }
            }
            if let Some(worker) = &self.worker {
                ui.horizontal(|ui| {
                    ui.spinner();
                    if worker.cancelled.load(Ordering::Relaxed) {
                        ui.label(text!("Остановка…"));
                    } else if let Some(name) = &worker.downloading {
                        ui.label(crate::tr_format!("Downloading {name}…", name = name));
                        if ui.button(text!("Остановить")).clicked() {
                            worker.cancelled.store(true, Ordering::Relaxed);
                        }
                    } else {
                        ui.label(text!("Чтение папки WebDAV…"));
                    }
                });
            }
            if let Some(path) = &self.saved_file {
                ui.label(crate::tr_format!("Saved to {path}", path = path.display()));
            }
            if let Some(error) = &self.error {
                let color = if matches!(error, WebDavError::SavedWithCleanupWarning) {
                    ui.visuals().warn_fg_color
                } else {
                    ui.visuals().error_fg_color
                };
                ui.colored_label(color, crate::i18n::webdav_error(error));
            }
            ui.separator();
            ui.small(text!("Закрытие окна отменяет текущий запрос и очищает учётные данные."));
            close = ui.button(text!("Закрыть")).clicked();
        });
        if close || modal.should_close() || self.closing {
            if let Some(worker) = &self.worker
                && worker.downloading.is_some()
            {
                worker.cancelled.store(true, Ordering::Relaxed);
                self.closing = true;
                return false;
            }
            clear_input_state(ctx);
            return true;
        }
        if connect {
            self.connect(ctx);
        } else if let Some(request) = requested {
            self.start(ctx, request);
        }
        false
    }
}

impl PawCommander {
    pub(super) fn open_webdav(&mut self, ctx: &egui::Context) {
        clear_input_state(ctx);
        self.webdav = Some(Browser::new(
            ctx.memory(|memory| memory.focused()),
            self.tab().path.local().map(Path::to_owned),
        ));
    }

    pub(super) fn show_webdav(&mut self, ctx: &egui::Context) {
        let Some(browser) = &mut self.webdav else {
            return;
        };
        if browser.show(ctx) {
            let previous_focus = browser.previous_focus;
            self.webdav = None;
            if let Some(id) = previous_focus {
                ctx.memory_mut(|memory| memory.request_focus(id));
            } else {
                self.focus_toolbar = true;
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt;

    fn endpoint(path: &str) -> Endpoint {
        Endpoint::parse(&format!("https://cloud.example/{path}/"), "sample").unwrap()
    }

    fn pending() -> (Worker, mpsc::Sender<WorkerResult>) {
        let (send, reply) = mpsc::channel();
        (
            Worker {
                reply,
                cancelled: Arc::new(AtomicBool::new(false)),
                downloading: None,
            },
            send,
        )
    }

    #[test]
    fn update_waits_for_hidden_webdav_download_without_cancelling_it() {
        let root = tempfile::tempdir().unwrap();
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
        let mut browser = Browser::new(None, Some(root.path().to_owned()));
        let (mut worker, send) = pending();
        worker.downloading = Some("hello.txt".into());
        let cancelled = worker.cancelled.clone();
        browser.worker = Some(worker);
        app.webdav = Some(browser);
        assert!(app.update_waiting_for_work());
        assert!(!cancelled.load(Ordering::Relaxed));

        let path = root.path().join("hello.txt");
        send.send(Ok(Outcome::Saved {
            path: path.clone(),
            cleanup_warning: false,
        }))
        .unwrap();
        assert!(!app.update_waiting_for_work());
        assert_eq!(
            app.webdav.as_ref().unwrap().saved_file.as_ref(),
            Some(&path)
        );
    }

    #[test]
    fn closing_during_download_waits_for_cleanup_and_keeps_the_listing() {
        let ctx = egui::Context::default();
        let root = endpoint("root");
        let entry = file(&root);
        let mut browser = Browser::new(None, Some(PathBuf::from("/downloads")));
        browser.history.push(root);
        browser.entries.push(entry.clone());
        let (mut worker, send) = pending();
        worker.downloading = Some(entry.name.clone());
        let cancelled = worker.cancelled.clone();
        browser.worker = Some(worker);

        let draw = |browser: &mut Browser, events| {
            let mut closed = false;
            ctx.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| closed = browser.show(ui.ctx()),
            );
            closed
        };
        assert!(!draw(&mut browser, Vec::new()));
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(!draw(&mut browser, vec![escape]));
        assert!(cancelled.load(Ordering::Relaxed));
        send.send(Err(WebDavError::Cancelled)).unwrap();
        assert!(draw(&mut browser, Vec::new()));
        assert!(browser.saved_file.is_none());
        assert_eq!(browser.entries, vec![entry]);
    }

    #[test]
    fn download_reports_the_published_path_even_when_cleanup_fails() {
        let mut browser = Browser::new(None, Some(PathBuf::from("/downloads")));
        let root = endpoint("root");
        let entry = file(&root);
        browser.history.push(root);
        browser.entries.push(entry.clone());
        let (mut worker, send) = pending();
        worker.downloading = Some(entry.name.clone());
        browser.worker = Some(worker);
        let path = PathBuf::from("/downloads/hello.txt");
        browser.closing = true;
        send.send(Ok(Outcome::Saved {
            path: path.clone(),
            cleanup_warning: true,
        }))
        .unwrap();
        browser.poll();
        assert_eq!(browser.saved_file, Some(path));
        assert_eq!(browser.error, Some(WebDavError::SavedWithCleanupWarning));
        assert!(!browser.closing);
        assert_eq!(browser.entries, vec![entry]);
        assert_eq!(browser.history.len(), 1);
    }

    fn file(folder: &Endpoint) -> Entry {
        Entry {
            name: "hello.txt".into(),
            address: format!("{}hello.txt", folder.address()),
            is_dir: false,
            size: Some(42),
            etag: None,
        }
    }

    #[test]
    fn closing_browser_cancels_inflight_listing() {
        let mut browser = Browser::new(None, None);
        let (worker, _send) = pending();
        let cancellation = worker.cancelled.clone();
        browser.password = Zeroizing::new("disposable-app-password".into());
        browser.worker = Some(worker);
        drop(browser);
        assert!(cancellation.load(Ordering::Relaxed));
    }

    #[test]
    fn failed_navigation_preserves_current_folder_and_history() {
        let mut browser = Browser::new(None, None);
        let root = endpoint("root");
        let current_file = file(&root);
        browser.history.push(root);
        browser.entries.push(current_file.clone());
        let (worker, send) = pending();
        browser.worker = Some(worker);
        send.send(Err(WebDavError::HttpStatus(403))).unwrap();
        browser.poll();
        assert!(browser.worker.is_none());
        assert_eq!(browser.history.len(), 1);
        assert_eq!(browser.history[0].address(), "https://cloud.example/root/");
        assert_eq!(browser.entries, vec![current_file]);
        assert!(matches!(browser.error, Some(WebDavError::HttpStatus(403))));
    }

    #[test]
    fn successful_open_refresh_and_parent_publish_the_requested_folder() {
        let mut browser = Browser::new(None, None);
        assert!(Navigation::Refresh.endpoint(&browser.history).is_none());
        for (navigation, expected, depth) in [
            (Navigation::Open(endpoint("root")), "root", 1),
            (Navigation::Open(endpoint("root/child")), "root/child", 2),
            (Navigation::Refresh, "root/child", 2),
            (Navigation::Parent, "root", 1),
        ] {
            let target = navigation.endpoint(&browser.history).unwrap();
            assert_eq!(target.address(), endpoint(expected).address());
            let entry = file(target);
            let (worker, send) = pending();
            browser.worker = Some(worker);
            send.send(Ok(Outcome::Listed(navigation, vec![entry.clone()])))
                .unwrap();
            browser.poll();
            assert!(browser.worker.is_none());
            assert_eq!(browser.history.len(), depth);
            assert_eq!(
                browser.history.last().unwrap().address(),
                endpoint(expected).address()
            );
            assert_eq!(browser.entries, vec![entry]);
        }
        assert!(Navigation::Parent.endpoint(&browser.history).is_none());
    }

    #[test]
    fn closing_clears_text_edit_caches_and_reopening_cannot_undo_credentials() {
        let ctx = egui::Context::default();
        let draw = |browser: &mut Browser, events| {
            let mut closed = false;
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 680.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| closed = browser.show(ui.ctx()),
            );
            closed
        };
        let mut browser = Browser::new(None, None);
        browser.address = "https://private.example/dav/".into();
        browser.user = "private-user".into();
        browser.password = Zeroizing::new("private-app-password".into());
        assert!(!draw(&mut browser, Vec::new()));
        for name in ["address", "user", "password"] {
            assert!(egui::TextEdit::load_state(&ctx, field_id(name)).is_some());
        }
        let password_state = egui::TextEdit::load_state(&ctx, field_id("password")).unwrap();
        assert!(!password_state
            .undoer()
            .has_undo(&(egui::text::CCursorRange::default(), String::new())));
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(draw(&mut browser, vec![escape]));
        drop(browser);
        for name in ["address", "user", "password"] {
            assert!(egui::TextEdit::load_state(&ctx, field_id(name)).is_none());
            assert_ne!(ctx.memory(|memory| memory.focused()), Some(field_id(name)));
        }
        let mut reopened = Browser::new(None, None);
        reopened.focus_address = false;
        for name in ["address", "user", "password"] {
            ctx.memory_mut(|memory| memory.request_focus(field_id(name)));
            let undo = egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers {
                    command: true,
                    mac_cmd: true,
                    ..Default::default()
                },
            };
            assert!(!draw(&mut reopened, vec![undo]));
        }
        assert!(reopened.address.is_empty());
        assert!(reopened.user.is_empty());
        assert!(reopened.password.is_empty());
    }
}
