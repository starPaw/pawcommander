//! Separate, per-job confirmation. Path protection stays on this computer when
//! portable preferences are imported or exported.
use super::{comparison::Phase, SavedLocation};
use crate::{
    i18n::text,
    operations::Progress,
    vfs::{
        protection::{Change, Gate, Request, Root},
        Location,
    },
};
use eframe::egui;
use std::sync::mpsc::{Receiver, TryRecvError};

const SETTINGS: &str = "pawcommander.protected_paths.v1";
type Saved = Vec<(SavedLocation, SavedLocation)>;

#[derive(Default)]
pub(super) struct Protection {
    roots: Vec<Root>,
    invalid: bool,
    manager: Option<Manager>,
    inbox: Option<Receiver<Request>>,
    question: Option<Confirmation>,
}

struct Manager {
    folder: Location,
    phase: Phase<Root>,
    remove: Option<usize>,
    reset: bool,
}

struct Confirmation {
    request: Request,
    focus_cancel: bool,
    acknowledged: bool,
}

impl Protection {
    // A worker can be promoted to the foreground without swapping the
    // persistent settings or an open management dialog.
    pub(super) fn separate_worker(&self) -> Self {
        Self {
            roots: self.roots.clone(),
            invalid: self.invalid,
            ..Self::default()
        }
    }

    pub(super) fn swap_worker(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.question, &mut other.question);
        std::mem::swap(&mut self.inbox, &mut other.inbox);
    }

    pub(super) fn finish_worker(&mut self) {
        self.question = None;
        self.inbox = None;
    }

    pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Self {
        let Some(raw) = storage.and_then(|s| s.get_string(SETTINGS)) else {
            return Self::default();
        };
        match Self::decode(&raw) {
            Some(roots) => Self {
                roots,
                ..Self::default()
            },
            None => Self {
                invalid: true,
                ..Self::default()
            },
        }
    }

    fn decode(raw: &str) -> Option<Vec<Root>> {
        ron::from_str::<Saved>(raw)
            .ok()?
            .into_iter()
            .map(|(selected, resolved)| {
                Root::from_saved(selected.into_location()?, resolved.into_location()?)
            })
            .collect()
    }

    fn saved(&self) -> Saved {
        self.roots
            .iter()
            .map(|root| {
                (
                    SavedLocation::from(&root.selected),
                    SavedLocation::from(&root.resolved),
                )
            })
            .collect()
    }

    pub(super) fn save(&self, storage: &mut dyn eframe::Storage) {
        if !self.invalid {
            eframe::set_value(storage, SETTINGS, &self.saved());
        }
    }

    // The branch dialog owns a non-queue worker. Give it a separate
    // request channel so a file job cannot replace its in-flight reply.
    pub(super) fn for_branch_dialog(&self) -> Self {
        self.separate_worker()
    }

    pub(super) fn manage(&mut self, folder: Location) {
        self.manager = Some(Manager {
            folder,
            phase: Phase::Ready,
            remove: None,
            reset: false,
        });
    }

    // Install once per dispatch. A Retry, an Undo and a recovery run always
    // have a fresh channel. No approval follows an item into the queue.
    pub(super) fn install(&mut self, progress: &mut Progress, ctx: &egui::Context) {
        self.question = None;
        self.inbox = if self.invalid || !self.roots.is_empty() {
            let ctx = ctx.clone();
            Some(Gate::attach(
                progress,
                &self.roots,
                self.invalid,
                move || ctx.request_repaint(),
            ))
        } else {
            None
        };
    }

    pub(super) fn version_roots(&self) -> Option<Vec<Root>> {
        (!self.invalid).then(|| self.roots.clone())
    }

    pub(super) fn active(&self) -> bool {
        self.manager.is_some() || self.question.is_some()
    }

    pub(super) fn poll(&mut self) {
        if let Some(inbox) = &self.inbox {
            match inbox.try_recv() {
                Ok(request) => {
                    self.question = Some(Confirmation {
                        request,
                        focus_cancel: true,
                        acknowledged: false,
                    })
                }
                Err(TryRecvError::Disconnected) => {
                    self.inbox = None;
                    self.question = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(manager) = &mut self.manager {
            manager.phase.poll();
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, busy: bool) {
        if let Some(question) = &mut self.question {
            if let Some(answer) = question.show(ctx, &self.roots) {
                let _ = question.request.reply.send(answer);
                self.question = None;
                ctx.request_repaint();
            }
            return;
        }
        if let Some(manager) = &mut self.manager
            && manager.show(ctx, &mut self.roots, &mut self.invalid, busy)
        {
            self.manager = None;
            ctx.request_repaint();
        }
    }
}

fn display(location: &Location) -> String {
    match location {
        Location::Local(path) => format!("{path:?}"),
        Location::Sftp { endpoint, path } => {
            format!("{} · {path:?}", endpoint.label().escape_debug())
        }
        Location::Archive { .. } => location.display().escape_debug().to_string(),
    }
}

fn root_name(root: &Root) -> String {
    if root.selected == root.resolved {
        display(&root.selected)
    } else {
        format!("{} -> {}", display(&root.selected), display(&root.resolved))
    }
}

fn width(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - 56.0).clamp(200.0, 800.0)
}

impl Manager {
    fn show(
        &mut self,
        ctx: &egui::Context,
        roots: &mut Vec<Root>,
        invalid: &mut bool,
        busy: bool,
    ) -> bool {
        if !busy
            && matches!(self.phase, Phase::Finished(_))
            && let Phase::Finished(root) = std::mem::replace(&mut self.phase, Phase::Ready)
            && !roots.iter().any(|old| old.same_folder(&root))
        {
            roots.push(root);
        }
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("protected_paths")).show(ctx, |ui| {
            ui.set_width(width(ctx));
            let heading = text!("Защищённые папки");
            ui.heading(heading);
            ui.label(text!("PawCommander отдельно спрашивает перед удалением, переносом и заменой в этих папках. Защита действует и при переносе или удалении их родительской папки."));
            ui.label(text!("Внешние редакторы, другие приложения и команды терминала могут изменять файлы без этого предупреждения."));
            if busy {
                ui.label(text!("Дождитесь завершения заданий, чтобы изменить защиту."));
            }
            if *invalid {
                ui.colored_label(ui.visuals().error_fg_color, text!("Список защиты повреждён. Удаление, перенос и замена заблокированы до восстановления или сброса списка."));
            }
            ui.add_enabled_ui(!busy, |ui| {
                if self.reset || self.remove.is_some() {
                    if let Some(index) = self.remove {
                        ui.label(root_name(&roots[index]));
                    }
                    ui.strong(text!("Отключить защиту? После этого отдельного предупреждения не будет."));
                    ui.horizontal(|ui| {
                        if ui.button(text!("Отмена")).clicked() {
                            self.reset = false;
                            self.remove = None;
                        } else if ui.button(text!("Отключить защиту")).clicked() {
                            if let Some(index) = self.remove.take() {
                                roots.remove(index);
                            } else if self.reset {
                                *invalid = false;
                                self.reset = false;
                            }
                        }
                    });
                    return;
                }
                if *invalid {
                    self.reset = ui.button(text!("Сбросить повреждённый список…")).clicked();
                    return;
                }
                ui.separator();
                ui.label(display(&self.folder));
                let available = !self.folder.is_archive() && !matches!(self.phase, Phase::Running(_))
                    && !roots.iter().any(|root| root.selects(&self.folder));
                if ui.add_enabled(available, egui::Button::new(text!("Защитить текущую папку"))).clicked() {
                    let folder = self.folder.clone();
                    self.phase = Phase::start(ctx, move |progress| Root::capture(folder, progress));
                }
                match &self.phase {
                    Phase::Running(_) => { ui.spinner(); }
                    Phase::Failed(error) => { ui.colored_label(ui.visuals().error_fg_color, error.message(heading)); }
                    _ => {}
                }
                if roots.is_empty() {
                    ui.label(text!("Нет защищённых папок."));
                }
                egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.39).show(ui, |ui| {
                    for (index, root) in roots.iter().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.separator();
                            ui.add(egui::Label::new(root_name(root)).wrap().selectable(true));
                            if ui.button(text!("Снять защиту…")).clicked() {
                                self.remove = Some(index);
                            }
                        });
                    }
                });
            });
            close = ui.button(text!("Закрыть")).clicked();
        });
        close |= modal.should_close();
        if close && let Phase::Running(worker) = &self.phase {
            worker.progress.cancel.request();
        }
        close
    }
}

impl Confirmation {
    fn show(&mut self, ctx: &egui::Context, roots: &[Root]) -> Option<bool> {
        ctx.input_mut(|input| {
            input.events.retain(|event| !matches!(event,
            egui::Event::Key { key: egui::Key::Enter | egui::Key::Space, pressed: true, repeat, .. }
            if self.focus_cancel || *repeat
        ))
        });
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm_protected_change")).show(ctx, |ui| {
            ui.set_width(width(ctx));
            ui.heading(text!("Изменение защищённых папок"));
            ui.label(text!("Проверьте действия и пути. Разрешение действует один раз и не заменяет проверку конфликтов."));
            ui.strong(format!("{} · {}", text!("Действий для проверки"), self.request.hits.len()));
            let height = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Body));
            egui::ScrollArea::both().max_height(ctx.content_rect().height() * 0.48)
                .show_rows(ui, height, self.request.hits.len(), |ui, range| {
                for index in range {
                    let hit = &self.request.hits[index];
                    let (intent, name) = match &hit.change {
                        Change::Git { path, branch, checkout } => {
                            let action = if *checkout { text!("Смена ветки Git") } else { text!("Создание ветки Git") };
                            (action, format!("{branch:?} · {}", display(path)))
                        }
                        Change::Delete(item) if item.remote() => (text!("Удаление без Корзины по SFTP"), display(item)),
                        Change::Delete(item) => (text!("В корзину"), display(item)),
                        Change::FinderTags(item) => (text!("Изменить теги Finder"),display(item)),
                        Change::Create(item) => (text!("Создать"), display(item)),
                        Change::ImageCopy(item) => (text!("Создать копию изображения"), display(item)),
                        Change::Replace(item) => (text!("Заменить"), display(item)),
                        Change::Move(from, to) => (text!("Переместить"), format!("{} -> {}", display(from), display(to))),
                    };
                    let protected = hit.roots.iter().map(|&id| root_name(&roots[id])).collect::<Vec<_>>().join(", ");
                    let line = format!("{} · {intent} · {name} · {} · {protected}", index+1, text!("Защита"));
                    ui.add(egui::Label::new(line).extend().selectable(true));
                }
            });
            ui.checkbox(&mut self.acknowledged, text!("Я проверил список защищённых путей"));
            ui.horizontal(|ui| {
                let cancel = ui.button(text!("Отмена"));
                if self.focus_cancel && !ui.is_sizing_pass() {
                    cancel.request_focus();
                    self.focus_cancel = false;
                }
                if cancel.clicked() {
                    answer = Some(false);
                } else if ui.add_enabled(self.acknowledged, egui::Button::new(text!("Разрешить один раз"))).clicked() {
                    answer = Some(true);
                }
            });
        });
        if modal.should_close() {
            Some(false)
        } else {
            answer
        }
    }
}

#[cfg(test)]
#[test]
fn parallel_promoting_one_protected_request_cannot_approve_another() {
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir().unwrap();
    let folder = Location::Local(temp.path().canonicalize().unwrap());
    let ctx = egui::Context::default();
    let mut first = Protection {
        roots: vec![Root::from_saved(folder.clone(), folder.clone()).unwrap()],
        ..Protection::default()
    };
    let mut second = first.separate_worker();
    let ask = |gate: &mut Protection, name: &str| {
        let mut reporter = Progress::default();
        gate.install(&mut reporter, &ctx);
        let file = folder.join(name);
        std::fs::write(file.path(), b"preserve").unwrap();
        std::thread::spawn(move || reporter.authorize([Change::Delete(file)]))
    };
    let a = ask(&mut first, "a");
    let b = ask(&mut second, "b");
    let deadline = Instant::now() + Duration::from_secs(3);
    while (!first.active() || !second.active()) && Instant::now() < deadline {
        first.poll();
        second.poll();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(first.active() && second.active());
    first.swap_worker(&mut second);
    first
        .question
        .take()
        .unwrap()
        .request
        .reply
        .send(true)
        .unwrap();
    assert!(b.join().unwrap().is_ok());
    assert!(!a.is_finished());
    first.finish_worker();
    second
        .question
        .take()
        .unwrap()
        .request
        .reply
        .send(false)
        .unwrap();
    assert!(a.join().unwrap().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

    #[derive(Default)]
    struct Storage(String);

    impl eframe::Storage for Storage {
        fn get_string(&self, key: &str) -> Option<String> {
            (key == SETTINGS).then(|| self.0.clone())
        }
        fn set_string(&mut self, key: &str, value: String) {
            assert_eq!(key, SETTINGS);
            self.0 = value;
        }
        fn remove_string(&mut self, key: &str) {
            assert_eq!(key, SETTINGS);
            self.0.clear();
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn protection_survives_profile_round_trip_with_native_bytes_and_canonical_target() {
        let alias = Location::Local(PathBuf::from(OsString::from_vec(b"/alias/\xff".to_vec())));
        let physical = Location::Local("/actual/folder".into());
        let manager = Protection {
            roots: vec![Root::from_saved(alias, physical).unwrap()],
            ..Protection::default()
        };
        let mut storage = Storage::default();
        manager.save(&mut storage);
        let loaded = Protection::load(Some(&storage));
        assert_eq!(manager.roots, loaded.roots);
        assert!(!loaded.invalid);
    }

    #[test]
    fn invalid_or_truncated_list_is_not_overwritten_on_autosave() {
        let mut storage = Storage("[(Local(Utf8(".into());
        let original = storage.0.clone();
        let mut manager = Protection::load(Some(&storage));
        assert!(manager.invalid);
        let mut worker = Progress::default();
        manager.install(&mut worker, &egui::Context::default());
        let item = Location::Local("/tmp/no-io".into());
        assert!(worker.authorize([Change::Delete(item)]).is_err());
        manager.save(&mut storage);
        assert_eq!(storage.0, original);
        assert!(!Protection::load(None).invalid);
    }

    #[test]
    fn opening_keystroke_cannot_confirm_and_escape_declines_the_request() {
        use crate::{test_ui::ContextExt as _, vfs::protection::Hit};
        let ctx = egui::Context::default();
        let folder = Location::Local("/fixture".into());
        let root = Root::from_saved(folder.clone(), folder.clone()).unwrap();
        let (reply, result) = std::sync::mpsc::channel();
        let mut manager = Protection {
            roots: vec![root],
            question: Some(Confirmation {
                request: Request {
                    reply,
                    hits: vec![Hit {
                        change: Change::Replace(folder.join("file")),
                        roots: vec![0],
                    }],
                },
                acknowledged: false,
                focus_cancel: true,
            }),
            ..Protection::default()
        };
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut frame = |events| {
            let _output = ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(740.0, 480.0),
                    )),
                    events,
                    ..egui::RawInput::default()
                },
                |ui| manager.show(ui.ctx(), true),
            );
        };
        frame(vec![key(egui::Key::Enter, true)]);
        frame(vec![key(egui::Key::Enter, false)]);
        assert!(matches!(result.try_recv(), Err(TryRecvError::Empty)));
        frame(vec![key(egui::Key::Escape, true)]);
        assert!(!result.try_recv().unwrap());
    }
}
