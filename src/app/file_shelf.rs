//! Session-only paths. All file access still belongs to the transfer and archive workers.
use super::{Dialog, PawCommander};
use crate::fs_ops::TransferKind;
use crate::i18n::{key, text, MessageKey};
use crate::theme::{paint_focus, Palette};
use crate::vfs::Location;
use eframe::egui;
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct FileShelf {
    visible: bool,
    items: Vec<Location>,
    problem: Option<MessageKey>,
    confirm_destination: Option<Location>,
    // Coalesce a worker's burst of move receipts into one pass over the shelf.
    moved: HashSet<Location>,
}

#[derive(Clone, Copy)]
enum ShelfAction {
    Add,
    Hide,
    Clear,
    Remove(usize),
    Copy,
    ReviewMove,
    CancelMove,
    Move,
    Archive,
}

impl FileShelf {
    pub(super) fn menu_items(&mut self) -> &[Location] {
        self.flush_moves();
        &self.items
    }
    pub(super) fn show_from_menu(&mut self) {
        self.visible = true;
        self.confirm_destination = None;
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn record_moved(&mut self, location: Location, covered: Vec<PathBuf>) {
        if !self.is_empty() {
            self.moved.insert(location);
            self.moved.extend(covered.into_iter().map(Location::Local));
        }
    }

    fn flush_moves(&mut self) {
        if self.moved.is_empty() {
            return;
        }
        let size = self.items.len();
        self.items.retain(|path| !self.moved.contains(path));
        self.moved.clear();
        if self.items.len() != size {
            self.changed();
        }
    }

    fn add(&mut self, paths: Vec<Location>) {
        self.flush_moves();
        let mut known: HashSet<_> = self.items.iter().collect();
        let additions: Vec<_> = paths
            .iter()
            .filter(|path| known.insert(*path))
            .cloned()
            .collect();
        self.items.extend(additions);
        self.visible = true;
        self.changed();
    }

    fn changed(&mut self) {
        self.confirm_destination = None;
        self.problem = self.check_sources();
    }

    fn check_sources(&self) -> Option<MessageKey> {
        let mut names = HashSet::new();
        if self
            .items
            .iter()
            .any(|item| !names.insert(item.path().file_name()))
        {
            return Some(key!(
                "На полке есть одинаковые имена. Уберите один из таких объектов."
            ));
        }
        // Location sorts by backend and path components. A selected folder and
        // its first selected descendant are adjacent in this ordering.
        let mut ordered: Vec<_> = self.items.iter().collect();
        ordered.sort_unstable();
        if ordered
            .windows(2)
            .any(|pair| pair[0].same_backend(pair[1]) && pair[1].path().starts_with(pair[0].path()))
        {
            return Some(key!(
                "На полке есть папка и её содержимое. Уберите лишние объекты."
            ));
        }
        None
    }

    fn can_submit(&self, destination: &Location) -> bool {
        !self.is_empty() && self.problem.is_none() && !destination.is_archive()
    }

    fn panel(
        &self,
        ui: &mut egui::Ui,
        destination: &Location,
        has_selection: bool,
    ) -> Option<ShelfAction> {
        let mut action = None;
        let ready = self.can_submit(destination);
        let reviewing = self.confirm_destination.as_ref() == Some(destination);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} ({})", text!("Полка файлов"), self.items.len()));
            let mut button = |label: &str, enabled, command| {
                let response = ui.add_enabled(enabled, egui::Button::new(label));
                paint_focus(ui, &response, 5);
                if response.clicked() {
                    action = Some(command);
                }
            };
            if reviewing {
                button(text!("Отмена"), true, ShelfAction::CancelMove);
                button(text!("Подтвердить перемещение"), ready, ShelfAction::Move);
            } else {
                button(
                    text!("Добавить на полку"),
                    has_selection && !destination.is_archive(),
                    ShelfAction::Add,
                );
                button(text!("Копировать сюда"), ready, ShelfAction::Copy);
                button(text!("Переместить сюда…"), ready, ShelfAction::ReviewMove);
                button(text!("Создать архив…"), ready, ShelfAction::Archive);
                button(
                    text!("Очистить полку"),
                    !self.is_empty(),
                    ShelfAction::Clear,
                );
            }
            button(text!("Закрыть"), true, ShelfAction::Hide);
        });

        if self.is_empty() {
            ui.weak(text!("Выделите файлы в разных папках и добавьте их на полку. При выходе список очистится."));
            return action;
        }
        if destination.is_archive() {
            ui.colored_label(ui.visuals().warn_fg_color, crate::i18n::archive_read_only());
        } else if let Some(problem) = self.problem {
            ui.colored_label(ui.visuals().warn_fg_color, text(problem));
        } else {
            let path = display_path(destination);
            let label = if reviewing {
                text!("Переместить все объекты с полки в эту папку?")
            } else {
                text!("Папка назначения")
            };
            ui.add(egui::Label::new(format!("{label}  ·  {path}")).truncate())
                .on_hover_text(path);
        }
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("shelf-rows")
            .auto_shrink([false, false])
            .show_rows(ui, height, self.items.len(), |ui, rows| {
                for index in rows {
                    let path = &self.items[index];
                    ui.push_id(path, |ui| {
                        ui.horizontal(|ui| {
                            let remove = ui.add_enabled(
                                !reviewing,
                                egui::Button::new(text!("Убрать с полки")),
                            );
                            paint_focus(ui, &remove, 5);
                            if remove.clicked() {
                                action = Some(ShelfAction::Remove(index));
                            }
                            let full = display_path(path);
                            let name = path.name();
                            ui.add(
                                egui::Label::new(format!("{}  ·  {full}", name.escape_debug()))
                                    .truncate(),
                            )
                            .on_hover_text(full);
                        });
                    });
                }
            });
        action
    }
}

fn display_path(path: &Location) -> String {
    path.with_sftp_route_label(path.display())
        .escape_debug()
        .to_string()
}

impl PawCommander {
    pub(super) fn add_to_shelf(&mut self) {
        if self.tab().path.is_archive() {
            self.notice = Some((crate::i18n::archive_read_only().into(), true));
            return;
        }
        let selected = self.selected();
        if selected.is_empty() {
            self.notice = Some((
                text!("Выберите файлы или папки из текущей папки").into(),
                false,
            ));
            return;
        }
        self.file_shelf.add(selected);
    }

    pub(super) fn toggle_file_shelf(&mut self) {
        self.file_shelf.visible = !self.file_shelf.visible;
        self.file_shelf.confirm_destination = None;
    }

    pub(super) fn show_file_shelf(&mut self, ui: &mut egui::Ui) {
        self.file_shelf.flush_moves();
        if !self.file_shelf.visible {
            return;
        }
        let interactive = !self.flat_active() && !self.keyboard_blocked(ui.ctx());
        if !interactive || self.file_shelf.confirm_destination.as_ref() != Some(&self.tab().path) {
            self.file_shelf.confirm_destination = None;
        }
        let colors = Palette::from_ctx(ui.ctx());
        let max_height = (ui.available_height() * 0.48).max(108.0);
        let response = egui::Panel::bottom("file-shelf")
            .resizable(true)
            .default_size(166.0)
            .size_range(108.0..=max_height)
            .frame(
                egui::Frame::new()
                    .fill(colors.bg)
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.add_enabled_ui(interactive, |ui| {
                    self.file_shelf
                        .panel(ui, &self.tab().path, !self.tab().selected.is_empty())
                })
                .inner
            });
        if let Some(action) = response.inner {
            self.shelf_action(action, ui.ctx());
        }
    }

    fn shelf_action(&mut self, action: ShelfAction, ctx: &egui::Context) {
        match action {
            ShelfAction::Hide => self.toggle_file_shelf(),
            ShelfAction::Add => self.add_to_shelf(),
            ShelfAction::CancelMove => self.file_shelf.confirm_destination = None,
            ShelfAction::Remove(index) => {
                self.file_shelf.items.remove(index);
                self.file_shelf.changed();
            }
            ShelfAction::Clear => {
                self.file_shelf.items.clear();
                self.file_shelf.changed();
            }
            _ if !self.drop_enabled() || !self.file_shelf.can_submit(&self.tab().path) => (),
            ShelfAction::ReviewMove => {
                self.file_shelf.confirm_destination = Some(self.tab().path.clone())
            }
            ShelfAction::Copy | ShelfAction::Move => {
                let destination = self.tab().path.clone();
                let (kind, label) = match action {
                    ShelfAction::Move => {
                        if self.file_shelf.confirm_destination.take() != Some(destination.clone()) {
                            return;
                        }
                        (TransferKind::Move, text!("Перемещение с полки"))
                    }
                    _ => (TransferKind::Copy, text!("Копирование с полки")),
                };
                self.start_transfer(
                    ctx,
                    label,
                    self.file_shelf.items.clone(),
                    destination,
                    kind,
                    false,
                );
            }
            ShelfAction::Archive => {
                self.remember_dialog_file_focus(ctx);
                self.dialog = Some(Dialog::CreateArchive {
                    sources: self.file_shelf.items.clone(),
                    directory: self.tab().path.clone(),
                    name: text!("Архив").into(),
                    format: crate::archive::Format::Zip,
                    password: zeroize::Zeroizing::new(String::new()),
                });
                self.dialog_focus = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn menu_bar_shelf_reflects_completed_moves_without_duplicate_storage() {
        let left = Location::Local("/tmp/one".into());
        let right = Location::Local("/tmp/two".into());
        let mut shelf = FileShelf::default();
        shelf.add(vec![left.clone(), right.clone()]);
        shelf.visible = false;
        shelf.confirm_destination = Some(Location::Local("/tmp/destination".into()));
        shelf.show_from_menu();
        assert!(shelf.visible && shelf.confirm_destination.is_none());
        shelf.record_moved(left, Vec::new());
        assert_eq!(shelf.menu_items(), &[right]);
    }

    use super::*;
    use crate::app::tests::wait_for_directory;
    use crate::test_ui::ContextExt as _;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    fn poll_until(
        app: &mut PawCommander,
        ctx: &egui::Context,
        ready: impl Fn(&PawCommander) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ready(app) && Instant::now() < deadline {
            app.poll(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready(app), "shelf job did not reach expected state");
    }

    #[test]
    fn shelf_collects_across_folders_and_opens_archive_dialog_without_mutating_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = Location::Local(temp.path().canonicalize().unwrap());
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
        let mut sources = Vec::new();
        for (folder, name) in [("a", "sample.txt"), ("b", "файл.md")] {
            let folder = root.join(folder);
            fs::create_dir(folder.path()).unwrap();
            let source = folder.join(name);
            fs::write(source.path(), name).unwrap();
            app.tab_mut().navigate(folder, &ctx);
            wait_for_directory(app.tab_mut());
            app.tab_mut().selected.insert(source.clone());
            app.add_to_shelf();
            app.add_to_shelf();
            sources.push(source);
        }
        assert!(app.file_shelf.visible);
        assert_eq!(app.file_shelf.items, sources);
        app.toggle_file_shelf();
        assert!(!app.file_shelf.visible);
        app.tab_mut().navigate(root.clone(), &ctx);
        app.toggle_file_shelf();
        let _ = ctx.run_test_ui(egui::RawInput::default(), |ui| app.show_file_shelf(ui));
        app.shelf_action(ShelfAction::Archive, &ctx);
        assert!(
            matches!(app.dialog.take(), Some(Dialog::CreateArchive { sources: captured, directory, .. }) if captured == sources && directory == root)
        );
        assert!(!app.jobs.is_busy());
        app.shelf_action(ShelfAction::Remove(0), &ctx);
        assert_eq!(app.file_shelf.items, &sources[1..]);
        app.shelf_action(ShelfAction::Clear, &ctx);
        assert!(app.file_shelf.is_empty());
        for source in sources {
            assert_eq!(fs::read_to_string(source.path()).unwrap(), source.name());
        }
    }

    #[test]
    fn shelf_rejects_duplicate_targets_and_nested_selections_before_queueing() {
        let temp = tempfile::tempdir().unwrap();
        let root = Location::Local(temp.path().canonicalize().unwrap());
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().to_owned()));
        let file = root.join("a/one");
        for conflict in [root.join("b/one"), root.join("a")] {
            app.file_shelf.add(vec![file.clone(), conflict]);
            assert!(app.file_shelf.problem.is_some());
            for action in [
                ShelfAction::Copy,
                ShelfAction::ReviewMove,
                ShelfAction::Move,
                ShelfAction::Archive,
            ] {
                app.shelf_action(action, &ctx);
            }
            assert!(app.dialog.is_none());
            assert!(app.file_shelf.confirm_destination.is_none());
            assert!(!app.jobs.is_busy());
            app.shelf_action(ShelfAction::Remove(1), &ctx);
            assert!(app.file_shelf.can_submit(&root));
            assert!(!app
                .file_shelf
                .can_submit(&root.join("out.zip").browse_archive().unwrap()));
        }
    }

    #[test]
    fn shelf_queues_copies_and_only_accepts_a_move_to_the_reviewed_destination() {
        let temp = tempfile::tempdir().unwrap();
        let root = Location::Local(temp.path().canonicalize().unwrap());
        let copy = root.join("copy");
        let target = root.join("move");
        for folder in [&copy, &target] {
            fs::create_dir(folder.path()).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(copy.path().to_owned()));
        let paths = [root.join("a/first"), root.join("b/second")];
        for source in &paths {
            fs::create_dir(source.path().parent().unwrap()).unwrap();
            fs::write(source.path(), source.name()).unwrap();
        }
        app.file_shelf.add(paths.to_vec());
        app.shelf_action(ShelfAction::Copy, &ctx);
        app.tab_mut().navigate(target.clone(), &ctx);
        poll_until(&mut app, &ctx, |app| !app.jobs.is_busy());
        assert_eq!(app.file_shelf.items, paths);
        for source in &paths {
            assert_eq!(
                fs::read_to_string(copy.join(source.name()).path()).unwrap(),
                source.name()
            );
            assert!(source.path().exists());
        }

        app.shelf_action(ShelfAction::ReviewMove, &ctx);
        app.tab_mut().navigate(root, &ctx);
        app.shelf_action(ShelfAction::Move, &ctx);
        assert!(!app.jobs.is_busy());
        app.tab_mut().navigate(target.clone(), &ctx);
        app.shelf_action(ShelfAction::ReviewMove, &ctx);
        app.shelf_action(ShelfAction::Move, &ctx);
        poll_until(&mut app, &ctx, |app| !app.jobs.is_busy());
        app.file_shelf.flush_moves();
        assert!(app.file_shelf.is_empty());
        for source in &paths {
            assert_eq!(
                fs::read_to_string(target.join(source.name()).path()).unwrap(),
                source.name()
            );
            assert!(!source.path().exists());
        }
        assert!(app.clipboard.is_none());
    }

    #[test]
    fn missing_shelf_source_does_not_replace_an_existing_destination_or_clear_the_reference() {
        let temp = tempfile::tempdir().unwrap();
        let root = Location::Local(temp.path().canonicalize().unwrap());
        let target = root.join("out");
        fs::create_dir(target.path()).unwrap();
        let source = root.join("gone.txt");
        let occupied = target.join("gone.txt");
        fs::write(source.path(), b"original").unwrap();
        fs::write(occupied.path(), b"existing").unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(target.path().to_owned()));
        app.file_shelf.add(vec![source.clone()]);
        fs::remove_file(source.path()).unwrap();
        app.shelf_action(ShelfAction::Copy, &ctx);
        poll_until(&mut app, &ctx, |app| !app.jobs.is_busy());
        assert!(matches!(app.notice, Some((_, true))));
        assert_eq!(fs::read(occupied.path()).unwrap(), b"existing");
        assert_eq!(app.file_shelf.items, [source]);
    }

    #[test]
    fn cancelled_shelf_move_keeps_both_files_and_the_reference() {
        let temp = tempfile::tempdir().unwrap();
        let root = Location::Local(temp.path().canonicalize().unwrap());
        let target = root.join("out");
        fs::create_dir(target.path()).unwrap();
        let source = root.join("example");
        let occupied = target.join("example");
        fs::write(source.path(), b"original").unwrap();
        fs::write(occupied.path(), b"existing").unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(target.path().to_owned()));
        app.file_shelf.add(vec![source.clone()]);
        app.shelf_action(ShelfAction::ReviewMove, &ctx);
        app.shelf_action(ShelfAction::Move, &ctx);
        poll_until(&mut app, &ctx, PawCommander::conflict_open);
        app.request_transfer_stop(&ctx);
        poll_until(&mut app, &ctx, |app| !app.jobs.is_busy());
        app.file_shelf.flush_moves();
        assert_eq!(fs::read(source.path()).unwrap(), b"original");
        assert_eq!(fs::read(occupied.path()).unwrap(), b"existing");
        assert_eq!(app.file_shelf.items, [source]);
    }
}
