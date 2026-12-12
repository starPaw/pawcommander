use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse},
    PawCommander,
};
use crate::{
    i18n::text,
    live_log::{self, Cursor, Tail, Update},
    operations::Cancellation,
    shortcuts::Command,
    vfs::Location,
};
use eframe::egui;
use std::{
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(1);

struct Reader {
    cancel: Cancellation,
    request: SyncSender<Cursor>,
    response: Receiver<Result<Update, ()>>,
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel.request();
    }
}

impl Reader {
    fn start(file: Location, ctx: egui::Context) -> Option<Self> {
        let (request, commands) = mpsc::sync_channel(1);
        let (events, response) = mpsc::sync_channel(1);
        let cancel = Cancellation::default();
        let stop = cancel.clone();
        std::thread::Builder::new()
            .name("pawcommander-live-log".into())
            .spawn(move || {
                while let Ok(cursor) = commands.recv() {
                    let result = live_log::read(&file, &cursor, &stop).map_err(|_| ());
                    if stop.is_requested() || events.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self {
            cancel,
            request,
            response,
        })
    }
}
#[derive(Default)]
struct Lines {
    all: Vec<String>,
    filter: String,
    errors_only: bool,
    search: String,
    visible: Vec<(usize, bool)>,
    hits: Vec<usize>,
    current: Option<usize>,
    jump: bool,
}
impl Lines {
    fn refresh(&mut self) {
        let filter = self.filter.to_lowercase();
        let search = self.search.to_lowercase();
        self.visible.clear();
        self.hits.clear();
        for (index, line) in self.all.iter().enumerate() {
            let normalized = line.to_lowercase();
            let error = ["error", "fatal", "panic", "exception", "ошиб", "chyba"]
                .iter()
                .any(|key| normalized.contains(key));
            if (!self.errors_only || error) && normalized.contains(&filter) {
                if !search.is_empty() && normalized.contains(&search) {
                    self.hits.push(self.visible.len());
                }
                self.visible.push((index, error));
            }
        }
        self.current = self.current.filter(|&row| row < self.hits.len());
    }
    fn find(&mut self, back: bool) {
        let n = self.hits.len();
        if n > 0 {
            self.current = Some(if back {
                (self.current.unwrap_or(0) + n - 1) % n
            } else {
                self.current.map_or(0, |v| (v + 1) % n)
            });
            self.jump = true;
        }
    }
}

pub(super) struct LogViewer {
    path: Location,
    worker: Option<Reader>,
    paused: bool,
    waiting: bool,
    due: Instant,
    failed: bool,
    tail: Tail,
    lines: Lines,
}
impl PawCommander {
    pub(super) fn open_selected_log(&mut self, ctx: &egui::Context) {
        if let Some(path) = self
            .tab()
            .selected_regular_file(self.folder_view(self.active))
        {
            self.open_live_log(self.active, path, ctx.memory(|m| m.focused()), ctx);
        }
    }
    pub(super) fn open_live_log(
        &mut self,
        pane: usize,
        path: Location,
        focus: Option<egui::Id>,
        ctx: &egui::Context,
    ) {
        if path.is_archive()
            || self.comparison.is_some()
            || self.conflict_open()
            || pane >= self.panes.len()
        {
            return;
        }
        self.active = pane;
        let worker = Reader::start(path.clone(), ctx.clone());
        let viewer = LogViewer {
            path,
            worker,
            paused: false,
            waiting: false,
            due: Instant::now(),
            failed: false,
            tail: Tail::default(),
            lines: Lines::default(),
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::FollowLog(Box::new(viewer)),
            focus,
            ctx,
        ));
    }
}
impl LogViewer {
    pub(super) fn poll(&mut self) {
        if self.paused || !self.waiting {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        match worker.response.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.worker = None,
            Ok(Err(())) => self.failed = true,
            Ok(Ok(update)) => {
                self.failed = false;
                if self.tail.add(update) {
                    self.lines.all = self.tail.lines();
                    self.lines.refresh();
                }
            }
        }
        self.waiting = false;
        self.due = Instant::now() + INTERVAL;
    }
    fn tick(&mut self, ctx: &egui::Context) {
        if self.paused {
            return;
        }
        let Some(worker) = &self.worker else {
            return;
        };
        if self.waiting {
            ctx.request_repaint_after(INTERVAL);
        } else if Instant::now() >= self.due {
            if worker.request.try_send(self.tail.cursor.clone()).is_ok() {
                self.waiting = true;
                ctx.request_repaint_after(INTERVAL);
            } else {
                self.worker = None;
            }
        } else {
            ctx.request_repaint_after(self.due.saturating_duration_since(Instant::now()));
        }
    }
    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("log-follower")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(290., 1120.));
            ui.horizontal_wrapped(|ui| {
                ui.heading(Command::FollowLog.label());
                if ui
                    .button(if self.paused {
                        text!("Продолжить чтение")
                    } else {
                        text!("Приостановить чтение")
                    })
                    .clicked()
                {
                    self.paused = !self.paused;
                    self.due = Instant::now();
                    ctx.request_repaint();
                }
                if self.paused {
                    ui.strong(text!("Чтение приостановлено"));
                }
                close = ui.button(text!("Закрыть")).clicked();
            });
            let path = self.path.display().to_string().escape_debug().to_string();
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(path);
            if self.worker.is_none() {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    text!("Не удалось запустить чтение. Откройте журнал снова."),
                );
            } else if self.failed {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    text!("Файл недоступен. Чтение повторится автоматически."),
                );
            }
            ui.horizontal_wrapped(|ui| {
                let mut changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.lines.filter)
                            .hint_text(text!("Фильтр строк"))
                            .char_limit(128)
                            .desired_width(160.),
                    )
                    .changed();
                changed |= ui
                    .checkbox(&mut self.lines.errors_only, text!("Только ошибки"))
                    .changed();
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.lines.search)
                            .hint_text(text!("Найти в строках"))
                            .char_limit(128)
                            .desired_width(155.),
                    )
                    .changed();
                if changed {
                    self.lines.current = None;
                    self.lines.refresh();
                }
                let found = !self.lines.hits.is_empty();
                for (back, title) in [
                    (true, text!("Предыдущее совпадение")),
                    (false, text!("Следующее совпадение")),
                ] {
                    if ui.add_enabled(found, egui::Button::new(title)).clicked() {
                        self.paused = true;
                        self.lines.find(back);
                    }
                }
                ui.label(format!(
                    "{}/{}",
                    self.lines.current.map_or(0, |i| i + 1),
                    self.lines.hits.len()
                ));
            });
            ui.horizontal_wrapped(|ui| {
                ui.small(format!(
                    "{} · {} / {}",
                    text!("Строки"),
                    self.lines.visible.len(),
                    self.lines.all.len()
                ));
                if self.tail.rotations > 0 {
                    ui.small(format!(
                        "{} · {}",
                        text!("Журнал заменён или обрезан"),
                        self.tail.rotations
                    ));
                }
                if self.tail.limited {
                    ui.small(text!("Показан конец файла, до 256 КиБ и 3000 строк."));
                }
            });
            self.list(ui, (ctx.content_rect().height() * 0.55).clamp(80., 660.));
        });
        if modal.should_close() || close {
            return ComparisonResponse::Close;
        }
        self.tick(ctx);
        ComparisonResponse::Open
    }
    fn list(&mut self, ui: &mut egui::Ui, height: f32) {
        let line_height = ui
            .text_style_height(&egui::TextStyle::Monospace)
            .max(ui.spacing().interact_size.y);
        let mut scroll = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .min_scrolled_height(height)
            .max_height(height)
            .stick_to_bottom(!self.paused);
        let target = self
            .lines
            .current
            .and_then(|i| self.lines.hits.get(i))
            .copied();
        if std::mem::take(&mut self.lines.jump)
            && let Some(row) = target
        {
            scroll = scroll.vertical_scroll_offset(
                ((line_height + ui.spacing().item_spacing.y) * row as f32 - height * 0.4).max(0.),
            );
        }
        scroll.show_rows(ui, line_height, self.lines.visible.len(), |ui, range| {
            for row in range {
                let (index, error) = self.lines.visible[row];
                let line = &self.lines.all[index];
                let mut label = egui::RichText::new(line.as_str()).monospace();
                if Some(row) == target {
                    label = label
                        .background_color(ui.visuals().selection.bg_fill)
                        .color(ui.visuals().selection.stroke.color);
                } else if error {
                    label = label.color(ui.visuals().error_fg_color).strong();
                }
                if self.lines.hits.binary_search(&row).is_ok() {
                    label = label.underline();
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(line_height);
                    ui.add(egui::Label::new(label).extend().selectable(true));
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_short_log_line_starts_inside_the_visible_area() {
        use crate::test_ui::ContextExt as _;
        let ctx = egui::Context::default();
        let mut viewer = LogViewer {
            path: Location::Local("/fixture.log".into()),
            worker: None,
            paused: false,
            waiting: false,
            due: Instant::now(),
            failed: false,
            tail: Tail::default(),
            lines: Lines {
                all: vec!["API status ready.".into(), "API ERROR synthetic.".into()],
                ..Default::default()
            },
        };
        viewer.lines.refresh();
        let output = ctx.run_test_ui(egui::RawInput::default(), |ui| {
            ui.set_width(440.);
            viewer.list(ui, 120.);
        });
        let mut drawn = 0;
        for shape in output.shapes {
            if let egui::Shape::Text(label) = shape.shape
                && label.galley.text().starts_with("API ")
            {
                drawn += 1;
                assert!(label.pos.x >= shape.clip_rect.left() - 0.5);
                assert!(label.pos.x + label.galley.size().x <= shape.clip_rect.right() + 0.5);
            }
        }
        assert_eq!(drawn, 2);
    }

    #[test]
    fn search_wraps_over_matching_filtered_rows() {
        let mut lines = Lines {
            all: vec![
                "other error".into(),
                "api info".into(),
                "API Error 1".into(),
                "Api panic 2".into(),
                "api ошибка".into(),
            ],
            filter: "api".into(),
            errors_only: true,
            search: "API".into(),
            ..Default::default()
        };
        lines.refresh();
        assert_eq!(lines.visible, [(2, true), (3, true), (4, true)]);
        lines.find(true);
        assert_eq!(lines.current, Some(2));
        lines.find(false);
        assert_eq!(lines.current, Some(0));
        lines.search = "missing".into();
        lines.refresh();
        lines.find(true);
        assert!(lines.current.is_none());
    }
    #[test]
    fn dropping_the_view_signals_cancellation_before_disconnect() {
        let (request, _commands) = mpsc::sync_channel(1);
        let (_sender, response) = mpsc::sync_channel(1);
        let cancel = Cancellation::default();
        let reader = Reader {
            cancel: cancel.clone(),
            request,
            response,
        };
        drop(reader);
        assert!(cancel.is_requested());
    }

    #[test]
    fn pause_keeps_a_pending_result_until_resume() {
        let (request, _) = mpsc::sync_channel(1);
        let (sender, response) = mpsc::sync_channel(1);
        let fixture = tempfile::tempdir().unwrap();
        let file = fixture.path().join("file.log");
        std::fs::write(&file, b"new line\n").unwrap();
        let path = Location::Local(file);
        sender
            .send(
                live_log::read(&path, &Cursor::default(), &Cancellation::default()).map_err(|_| ()),
            )
            .unwrap();
        let mut viewer = LogViewer {
            path,
            worker: Some(Reader {
                cancel: Cancellation::default(),
                request,
                response,
            }),
            paused: true,
            waiting: true,
            due: Instant::now(),
            failed: false,
            tail: Tail::default(),
            lines: Lines::default(),
        };
        viewer.poll();
        assert!(viewer.lines.all.is_empty() && viewer.waiting);
        viewer.paused = false;
        viewer.poll();
        assert!(!viewer.waiting && !viewer.failed);
        assert_eq!(viewer.lines.all, ["new line"]);
    }
}
