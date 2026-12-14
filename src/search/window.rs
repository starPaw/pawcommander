//! Search controls stay above the scrollable options and matches.
use super::{remote, FolderTarget, Mode, Search};
use crate::{
    i18n::text,
    icons::{self, Icon},
    theme::{paint_focus, Palette},
    vfs::Location,
};
use eframe::egui::{self, Key, RichText, Ui};
use std::path::Path;
use std::time::{Duration, Instant};

const TYPING_DELAY: Duration = Duration::from_millis(350);

#[derive(Default)]
struct QueryInput {
    enter: bool,
    move_by: isize,
    submit: bool,
}

impl QueryInput {
    fn take(ui: &Ui) -> Self {
        let mut keys = Self::default();
        ui.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers: egui::Modifiers::NONE,
                    pressed: true,
                    repeat,
                    ..
                } = *event
                else {
                    return true;
                };
                match key {
                    Key::ArrowUp => keys.move_by -= 1,
                    Key::ArrowDown => keys.move_by += 1,
                    Key::Enter => keys.enter |= !repeat,
                    _ => return true,
                }
                false
            });
        });
        keys
    }
}

impl Search {
    fn local_names(&self) -> bool {
        self.mode == Mode::Folder
            && self.target() == FolderTarget::Name
            && matches!(self.folder, Some(Location::Local(_)))
    }

    fn edited_query(&mut self, now: Instant) {
        self.clear();
        if self.live_names && self.local_names() && self.query.trim().chars().nth(1).is_some() {
            self.pending_query = Some(now + TYPING_DELAY);
        }
    }

    // A cancelled worker still owns its slot until it exits. Keep just the last
    // requested query and never spin up parallel walks while someone is typing.
    fn submit_query(&mut self, ui: &Ui, cli: Option<&Path>, submit: bool) {
        if submit && self.job().is_none_or(|job| job.cancelled()) {
            self.pending_query = Some(Instant::now());
        }
        let Some(deadline) = self.pending_query else {
            return;
        };
        let delay = deadline.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            ui.ctx().request_repaint_after(delay);
        } else if self.job().is_none() {
            self.pending_query = None;
            self.start(cli, ui.ctx());
        }
    }

    fn hint(&self) -> &'static str {
        if self.mode == Mode::Index {
            return text!("Часть пути или маска: Cargo, *.rs, */Documents/*");
        }
        match self.target() {
            FolderTarget::Name if self.filters.active(FolderTarget::Name) => {
                text!("Имя необязательно при заданных фильтрах")
            }
            FolderTarget::Name => text!("Часть имени или маска: отчёт, *.rs, фото?.jpg"),
            FolderTarget::Text => text!("Текст для поиска, например TODO"),
            FolderTarget::Regex => text!("Регулярное выражение, например TODO\\s*:"),
        }
    }

    fn query_bar(&mut self, ui: &mut Ui, cli: Option<&Path>, popup: bool) -> QueryInput {
        let id = ui.make_persistent_id("query");
        let p = Palette::from_ctx(ui.ctx());
        let focus = self.focus && self.saved_edit.is_none() && !popup && ui.is_enabled();
        if focus {
            // The event batch that opened the window belongs to the source
            // field. Request focus after rendering to avoid replaying that text.
            // The modal still owns focus for the frame in which it closes.
            self.focus =
                ui.is_sizing_pass() || !ui.memory(|m| m.is_above_modal_layer(ui.layer_id()));
            if self.focus {
                ui.ctx().request_repaint();
            }
        }
        let mut input = if !popup && self.saved_edit.is_none() && ui.memory(|m| m.has_focus(id)) {
            QueryInput::take(ui)
        } else {
            QueryInput::default()
        };
        let hint = self.hint();
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 112.0).max(80.0);
            let mut field = ui.add_sized(
                [width, 36.0],
                egui::TextEdit::singleline(&mut self.query)
                    .id(id)
                    .hint_text(hint)
                    .return_key(None)
                    .margin(egui::Margin::symmetric(10, 0))
                    .align(egui::Align2::LEFT_CENTER)
                    .font(egui::FontId::proportional(15.0)),
            );
            ui.ctx()
                .accesskit_node_builder(id, |node| node.set_label(text!("Запрос поиска")));
            if focus && !field.has_focus() {
                field.request_focus();
            }
            if ui
                .add_enabled_ui(!self.query.is_empty(), |ui| {
                    icons::compact_button(ui, Icon::Close, text!("Очистить поиск"), false)
                })
                .inner
                .clicked()
            {
                self.query.clear();
                field.mark_changed();
                field.request_focus();
            }
            if field.changed() {
                self.edited_query(Instant::now());
            }
            if let Some(job) = self.job() {
                let cancel = ui.add_enabled(
                    !job.cancelled(),
                    egui::Button::new(text!("Отмена")).min_size(egui::vec2(70.0, 36.0)),
                );
                if cancel.clicked() {
                    self.cancel_work();
                    self.error = Some(text!("Поиск отменён").into());
                }
            } else {
                let find = ui.add_enabled(
                    self.can_start(cli),
                    egui::Button::new(RichText::new(text!("Найти")).strong().color(p.surface))
                        .fill(p.blue)
                        .min_size(egui::vec2(70.0, 36.0)),
                );
                paint_focus(ui, &find, 7);
                if find.clicked() {
                    input.submit = true;
                    field.request_focus();
                }
            }
        });
        input
    }

    fn modes(&mut self, ui: &mut Ui) {
        let old = (self.mode, self.folder_target);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let remote = self.folder.as_ref().is_some_and(Location::remote);
            for (target, label) in [
                (FolderTarget::Name, text!("Имя файла")),
                (FolderTarget::Text, text!("Текст файла")),
                (FolderTarget::Regex, text!("Регулярное выражение")),
            ] {
                if remote && target != FolderTarget::Name {
                    continue;
                }
                let selected = self.mode == Mode::Folder && self.target() == target;
                if ui.selectable_label(selected, label).clicked() {
                    self.mode = Mode::Folder;
                    if !remote {
                        self.folder_target = target;
                    }
                }
            }
            ui.selectable_value(&mut self.mode, Mode::Index, text!("Индекс locate"));
            if self.local_names()
                && ui
                    .checkbox(&mut self.live_names, text!("При вводе"))
                    .on_hover_text(text!(
                        "Искать по имени после ввода двух символов в локальной папке."
                    ))
                    .changed()
            {
                if !self.live_names {
                    self.pending_query = None;
                }
                self.focus = true;
            }
        });
        if old != (self.mode, self.folder_target) {
            self.clear();
            self.focus = true;
        }
    }

    fn folder_header(&mut self, ui: &mut Ui) -> bool {
        let Some(folder) = &self.folder else {
            ui.label(text!("Откройте локальную папку или папку SFTP для поиска."));
            return false;
        };
        let p = Palette::from_ctx(ui.ctx());
        let mut toggled = false;
        let active = self.filters.active(self.target()) || !self.exclusions.trim().is_empty();
        ui.horizontal(|ui| {
            let title = if active {
                text!("Фильтры (активны)")
            } else {
                text!("Фильтры")
            };
            let button = ui.add(egui::Button::new(title).selected(self.filters_open));
            if button.clicked() {
                self.filters_open = !self.filters_open;
                toggled = true;
            }
            ui.ctx()
                .accesskit_node_builder(button.id, |node| node.set_expanded(self.filters_open));
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
            icons::paint(
                ui,
                rect,
                if folder.remote() {
                    Icon::Server
                } else {
                    Icon::Folder
                },
                p.blue,
            );
            let path = folder.display();
            let label = crate::tr_format!("Search folder: {path}", path = path);
            ui.add(egui::Label::new(RichText::new(&label).color(p.muted)).truncate())
                .on_hover_text(format!("{}\n{label}", text!("В папке и подпапках")));
        });
        toggled
    }

    fn scope_details(&mut self, ui: &mut Ui, cli: Option<&Path>) {
        if self.mode == Mode::Index {
            ui.label(text!(
                "Поиск по полному пути в локальном индексе, без учёта регистра."
            ));
            ui.small(text!(
                "База может отставать от файловой системы; SFTP не индексируется."
            ));
            if let Some(cli) = cli {
                ui.small(format!("locate: {}", cli.display()));
            } else {
                ui.colored_label(ui.visuals().error_fg_color, text!("locate не найден"));
                ui.label(text!("На Linux установите locate/plocate; на macOS используется /usr/bin/locate. Затем: Настройки → Инструменты → Проверить снова."));
            }
            if let Some(status) = &self.index_status {
                let info = status.info.borrow();
                ui.small(&info.source);
                ui.small(&info.freshness);
            }
            ui.small(text!("Если база отсутствует или устарела, обновите её средствами ОС (locate.updatedb / updatedb)."));
            return;
        }
        if self.sftp_scope() {
            let mut seconds = self.remote_time_limit();
            ui.horizontal_wrapped(|ui| {
                let label = ui.label(text!("Время поиска по SFTP, с"));
                ui.add(egui::DragValue::new(&mut seconds).range(1..=remote::MAX_SECONDS))
                    .labelled_by(label.id);
                let depth = remote::DEFAULT_DEPTH;
                ui.small(crate::tr_format!(
                    "Default depth is {depth}. Change it in Filters.",
                    depth = depth
                ));
            });
            if seconds != self.remote_time_limit() {
                self.remote_seconds = Some(seconds);
                self.clear();
            }
        } else if self.target() != FolderTarget::Name {
            ui.small(text!(
                "Поиск по строкам в файлах UTF-8 до 1 МиБ, с учётом регистра по умолчанию."
            ));
            if self.target() == FolderTarget::Regex {
                ui.small(text!(
                    "При поиске по выражению строки больше 64 КиБ пропускаются."
                ));
            }
        }
    }

    fn options(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal_wrapped(|ui| {
            self.save_button(ui);
            #[cfg(target_os = "macos")]
            if matches!(self.folder, Some(Location::Local(_))) {
                if self.mode == Mode::Folder
                    && self.saved_edit.is_none()
                    && self.job().is_none()
                    && ui.button(text!("Поиск обычной фразой")).clicked()
                {
                    self.pending_query = None;
                    self.phrase = Some(super::filters::phrase::Draft::default());
                    ui.ctx().request_repaint();
                }
                if ui.button(text!("Поиск в архивах")).clicked() {
                    self.archive_requested = self.folder.clone();
                }
            }
        });
        if self.mode != Mode::Folder || self.folder.is_none() || !self.filters_open {
            return false;
        }
        let (changed, submit) = self.filters.show(ui, self.target(), &mut self.exclusions);
        if changed {
            self.clear();
        }
        submit
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        let p = Palette::from_ctx(ui.ctx());
        if self.local_names() && self.query.is_empty() && !self.filters.active(self.target()) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(p.muted, text!("Примеры масок"));
                for example in ["*.pdf", "*.jpg", "*.zip", "*.md", "*.rs"] {
                    if ui.button(example).clicked() {
                        self.query = example.into();
                        self.edited_query(Instant::now());
                        self.focus = true;
                    }
                }
            });
        }
        if self.saved_edit.is_none() && self.saved.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(36.0), egui::Sense::hover());
                icons::paint(ui, rect, Icon::Search, p.blue);
                ui.colored_label(p.muted, text!("Здесь появятся результаты поиска"));
            });
        }
    }

    pub(super) fn window_contents(
        &mut self,
        ui: &mut Ui,
        cli: Option<&Path>,
        expand: bool,
        waiting: bool,
        popup: bool,
    ) -> (Option<Location>, bool) {
        let mut input = self.query_bar(ui, cli, popup);
        self.modes(ui);
        self.filters_open |= expand;
        let toggled = self.mode == Mode::Folder && self.folder_header(ui);
        ui.separator();
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("search_body")
            .auto_shrink([false, false])
            .scroll_source(
                egui::scroll_area::ScrollSource::SCROLL_BAR
                    | egui::scroll_area::ScrollSource::MOUSE_WHEEL,
            );
        if expand || toggled {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let mut outcome = (None, false);
        scroll.show(ui, |ui| {
            self.scope_details(ui, cli);
            if self.options(ui) {
                input.submit = true;
                self.focus = true;
            }
            let can_reveal = !self.checking_index_reveal();
            let count = self.results.as_ref().map_or(0, |r| r.matches.len());
            let moved = input.move_by != 0 && count > 0 && can_reveal;
            if moved {
                let from = self
                    .selected
                    .map(|i| i as isize)
                    .unwrap_or(if input.move_by > 0 {
                        -1
                    } else {
                        count as isize
                    });
                self.selected = Some((from + input.move_by).clamp(0, count as isize - 1) as usize);
            }
            let reveal = input.enter && self.selected.is_some() && can_reveal;
            if !expand {
                self.submit_query(
                    ui,
                    cli,
                    input.submit || (input.enter && can_reveal && !reveal),
                );
            }
            self.show_saved(ui, cli);
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if let Some(job) = self.job() {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    if job.cancelled() {
                        ui.label(text!("Остановка поиска…"));
                    } else if self.sftp_scope()
                        && self
                            .remote_deadline
                            .is_some_and(|deadline| Instant::now() >= deadline)
                    {
                        ui.small(text!(
                            "Лимит времени достигнут. Завершается текущий запрос SFTP…"
                        ));
                    }
                });
            } else if self.results.is_some() {
                outcome = self.show_hits(ui, waiting, moved, reveal);
            } else if self.error.is_none() {
                self.empty_state(ui);
            }
        });
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{Job, Results, Warnings};
    use crate::test_ui::ContextExt as _;
    use std::sync::{atomic::AtomicBool, mpsc, Arc};

    #[test]
    fn typing_only_schedules_local_names_and_replaces_pending_work() {
        let dir = tempfile::tempdir().unwrap();
        let mut search = Search::default();
        search.open(Some(&Location::Local(dir.path().into())));
        let now = Instant::now();
        search.query = "report".into();
        search.edited_query(now);
        assert!(search.pending_query.is_none());
        search.live_names = true;
        search.query = "Я".into();
        search.edited_query(now);
        assert!(search.pending_query.is_none());
        search.query.push('н');
        search.edited_query(now);
        assert_eq!(search.pending_query, Some(now + TYPING_DELAY));
        search.query.push('в');
        search.edited_query(now + TYPING_DELAY);
        assert_eq!(search.pending_query, Some(now + TYPING_DELAY * 2));
        search.cancel_work();
        assert!(search.pending_query.is_none());

        for target in [FolderTarget::Text, FolderTarget::Regex] {
            search.folder_target = target;
            search.edited_query(now);
            assert!(search.pending_query.is_none());
        }
        search.folder_target = FolderTarget::Name;
        search.mode = Mode::Index;
        search.edited_query(now);
        assert!(search.pending_query.is_none());
        search.open(Some(&Location::Sftp {
            endpoint: crate::vfs::Endpoint {
                host: "example.invalid".into(),
                port: 22,
                user: "fixture".into(),
                key: None,
                jump: None,
            },
            path: "/".into(),
        }));
        search.edited_query(now);
        assert!(search.pending_query.is_none());
    }

    #[test]
    fn retiring_walk_cannot_replace_the_latest_query_or_selection() {
        let dir = tempfile::tempdir().unwrap();
        let hit = dir.path().join("fresh.md");
        std::fs::write(&hit, "fixture").unwrap();
        let ctx = egui::Context::default();
        let mut search = Search::default();
        search.open(Some(&Location::Local(dir.path().into())));
        search.live_names = true;
        let (tx, rx) = mpsc::channel();
        search.jobs[Mode::Folder as usize] = Some(Job {
            cancel: Arc::new(AtomicBool::new(false)),
            result: rx,
        });
        search.selected = Some(0);
        search.query = "fresh".into();
        search.edited_query(Instant::now() - TYPING_DELAY);
        let draw = |search: &mut Search| {
            ctx.run_test_ui(egui::RawInput::default(), |ui| {
                assert!(search.show(ui.ctx(), None, false).is_none());
            });
        };
        draw(&mut search);
        assert!(search.job().unwrap().cancelled());
        assert!(search.pending_query.is_some());
        assert!(search.selected.is_none());
        tx.send(Ok(Results {
            matches: vec![dir.path().join("old.md").into()],
            limited: false,
            warning: Warnings::Text(String::new()),
        }))
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while search.results.is_none() {
            draw(&mut search);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let matches = &search.results.unwrap().matches;
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path.local(), Some(hit.as_path()));
    }
}
