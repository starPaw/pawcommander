use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    i18n::{
        display::{integer, macos_path},
        key, text,
    },
    search::archives::{self, Report, Scope, Target},
    vfs::Location,
};
use eframe::egui;
use std::path::PathBuf;

pub(super) struct Browser {
    root: Scope,
    selection: Vec<PathBuf>,
    selected_only: bool,
    target: Target,
    query: String,
    focus: bool,
    phase: Phase<Report>,
    selected: Option<usize>,
    checking: Phase<Location>,
    stopping: bool,
}

impl PawCommander {
    pub(super) fn open_archive_search(
        &mut self,
        ctx: &egui::Context,
        requested: Option<&Location>,
    ) {
        if self.conflict_open() || self.comparison.is_some() || self.dialog.is_some() {
            return;
        }
        let Some((root, selection)) =
            Scope::resolve(&self.tab().path, requested, || self.selected())
        else {
            self.notice = Some((
                text!("Выберите до 32 локальных архивов или текущую папку.").into(),
                true,
            ));
            return;
        };
        let browser = Browser {
            root,
            selected_only: !selection.is_empty(),
            selection,
            target: Target::Name,
            query: String::new(),
            focus: true,
            phase: Phase::Ready,
            selected: None,
            checking: Phase::Ready,
            stopping: false,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::ArchiveSearch(Box::new(browser)),
            None,
            ctx,
        ));
    }
}

impl Browser {
    pub(super) fn poll(&mut self) {
        if self.stopping {
            if matches!(self.phase, Phase::Running(_)) {
                self.phase.poll();
                if !matches!(self.phase, Phase::Running(_)) {
                    self.phase = Phase::Stopped;
                }
            }
            if matches!(self.checking, Phase::Running(_)) {
                self.checking.poll();
                if !matches!(self.checking, Phase::Running(_)) {
                    self.checking = Phase::Stopped;
                }
            }
            self.stopping = self.running();
        } else {
            self.phase.poll();
            self.checking.poll();
        }
    }

    fn running(&self) -> bool {
        matches!(self.phase, Phase::Running(_)) || matches!(self.checking, Phase::Running(_))
    }

    fn stop(&mut self) -> bool {
        if let Phase::Running(worker) = &self.phase {
            worker.progress.cancel.request();
        }
        if let Phase::Running(worker) = &self.checking {
            worker.progress.cancel.request();
        }
        self.stopping = self.running();
        self.stopping
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        if let Phase::Finished(path) = &self.checking {
            return ComparisonResponse::RevealItem(path.clone());
        }
        let modal = egui::Modal::new(egui::Id::unique("archive-search"))
            .show(ctx, |ui| self.content(ui, ctx));
        if (modal.inner || modal.should_close()) && !self.stop() {
            ComparisonResponse::Close
        } else {
            ComparisonResponse::Open
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let screen = ctx.content_rect();
        ui.set_width((screen.width() - 48.).clamp(280., 770.));
        let running = self.running();
        let mut close = false;
        ui.horizontal(|ui| {
            ui.heading(text!("Поиск в архивах"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui
                    .button(if running {
                        text!("Остановить")
                    } else {
                        text!("Закрыть")
                    })
                    .clicked();
            });
        });
        // A modal first opens with just the controls. Leave room for results
        // when they arrive, even if the previous frame measured much shorter.
        let height = (screen.height() - 106.).clamp(136., 650.);
        egui::ScrollArea::vertical()
            .id_salt("archive-scroll")
            .min_scrolled_height(height)
            .max_height(height)
            .show(ui, |ui| {
                ui.add_enabled_ui(!running, |ui| self.controls(ui, ctx));
                match &mut self.phase {
                    Phase::Ready => {}
                    Phase::Running(worker) => show_progress_with_stop(
                        ui,
                        worker,
                        key!("Поиск в архивах…"),
                        key!("Остановка…"),
                    ),
                    Phase::Stopped => {
                        ui.label(text!("Поиск в архивах остановлен."));
                    }
                    Phase::Failed(error) => {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            error.message(text!("Поиск в архивах")),
                        );
                    }
                    Phase::Finished(report) => {
                        let launch = results(ui, report, &mut self.selected, !running);
                        if let Some((index, inside)) = launch {
                            let hit = report.results[index].clone();
                            self.checking =
                                Phase::start(ctx, move |progress| hit.reveal(inside, progress));
                        }
                    }
                }
                match &mut self.checking {
                    Phase::Running(worker) => show_progress_with_stop(
                        ui,
                        worker,
                        key!("Проверяем архив…"),
                        key!("Остановка…"),
                    ),
                    Phase::Failed(error) => {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            error.message(text!("Проверяем архив…")),
                        );
                    }
                    Phase::Stopped => {
                        ui.label(text!("Переход отменён."));
                    }
                    _ => {}
                }
            });
        close
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let previous = (self.selected_only, self.target);
        let scope = match &self.root {
            Scope::Inside(path, prefix) => {
                format!("{} · /{}", macos_path(path), macos_path(prefix))
            }
            Scope::Folder(path) => {
                if !self.selection.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.selected_only,
                            true,
                            text!("Выбранные архивы"),
                        );
                        ui.selectable_value(
                            &mut self.selected_only,
                            false,
                            text!("Архивы в этой папке"),
                        );
                    });
                }
                if self.selected_only {
                    if self.selection.len() > archives::MAX_ARCHIVES {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            text!("Выберите до 32 локальных архивов или текущую папку."),
                        );
                    }
                    self.selection
                        .iter()
                        .map(|p| macos_path(p))
                        .collect::<Vec<_>>()
                        .join(" · ")
                } else {
                    format!("{} · {}", text!("Архивы в этой папке"), macos_path(path))
                }
            }
            Scope::Selected(_) => unreachable!("selection is separate"),
        };
        ui.add(egui::Label::new(&scope).truncate())
            .on_hover_text(&scope);
        ui.small(text!(
            "ZIP, TAR, 7z, RAR, TAR.GZ, TAR.XZ, TAR.BZ2. Без вложенных архивов и подпапок диска."
        ));
        ui.small(text!(
            "До 32 архивов по 32 МиБ, 64 МиБ распакованных данных, 1 МиБ на текстовый файл UTF-8."
        ));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.target, Target::Name, text!("Имя или путь"));
            ui.selectable_value(&mut self.target, Target::Text, text!("Текст файлов"));
            ui.selectable_value(
                &mut self.target,
                Target::Regex,
                text!("Регулярное выражение"),
            );
        });
        let changed = previous != (self.selected_only, self.target);
        let mut submit = false;
        ui.horizontal(|ui| {
            let hint = match self.target {
                Target::Name => text!("Имя, маска *.txt или путь folder/*.txt"),
                Target::Text => text!("Текст файлов"),
                Target::Regex => text!("Регулярное выражение"),
            };
            let query = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width((ui.available_width() - 184.).max(72.))
                    .hint_text(hint),
            );
            ctx.accesskit_node_builder(query.id, |node| {
                node.set_label(text!("Запрос для поиска в архивах"))
            });
            if std::mem::take(&mut self.focus) || changed {
                query.request_focus();
            }
            if changed || query.changed() {
                self.phase = Phase::Ready;
                self.checking = Phase::Ready;
                self.selected = None;
            }
            let valid = !self.query.is_empty()
                && (!self.selected_only || self.selection.len() <= archives::MAX_ARCHIVES);
            submit = ui
                .add_enabled(valid, egui::Button::new(text!("Найти в архивах")))
                .clicked()
                || (valid && query.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        });
        if submit && ui.is_enabled() {
            let target = self.target;
            let query = self.query.clone();
            let scope = if self.selected_only {
                Scope::Selected(self.selection.clone())
            } else {
                self.root.clone()
            };
            self.selected = None;
            self.checking = Phase::Ready;
            self.phase = Phase::start(ctx, move |progress| {
                archives::find(scope, target, query, progress)
            });
        }
    }
}

fn results(
    ui: &mut egui::Ui,
    report: &Report,
    selected: &mut Option<usize>,
    enabled: bool,
) -> Option<(usize, bool)> {
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        for (total, label) in [
            (report.archives, text!("Просмотрено архивов")),
            (report.entries, text!("Просмотрено элементов")),
            (report.results.len(), text!("Найдено в архивах")),
        ] {
            ui.label(format!("{label} · {}", integer(total)));
        }
    });
    if !report.warnings.is_empty() {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            text!("Поиск неполный. Проверьте пропуски и ограничения."),
        );
        egui::ScrollArea::vertical()
            .id_salt("archive-skips")
            .max_height(72.)
            .show(ui, |ui| {
                for warning in &report.warnings {
                    ui.label(warning);
                }
            });
    } else if report.results.is_empty() {
        ui.label(text!("Совпадений нет"));
    }
    let mut launch = None;
    ui.add_enabled_ui(enabled, |ui| {
        if let Some(index) = *selected {
            let hit = &report.results[index];
            ui.horizontal_wrapped(|ui| {
                if ui.button(text!("Показать архив в панели")).clicked() {
                    launch = Some((index, false));
                }
                if hit.browsable() && ui.button(text!("Перейти внутрь архива")).clicked()
                {
                    launch = Some((index, true));
                }
            });
            let path = format!("{} · {}", macos_path(&hit.archive), macos_path(&hit.member));
            ui.add(egui::Label::new(&path).selectable(true).truncate())
                .on_hover_text(&path);
            if !hit.excerpt.is_empty() {
                ui.monospace(hit.excerpt.escape_debug().to_string());
            }
        }
        egui::ScrollArea::vertical()
            .id_salt("archive-results")
            .min_scrolled_height(236.)
            .max_height(236.)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (index, hit) in report.results.iter().enumerate() {
                    let name = hit
                        .archive
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .escape_debug()
                        .to_string();
                    let mut label = format!("{name} · {}", macos_path(&hit.member));
                    if let Some(line) = hit.line {
                        label.push_str(&format!(" · {} {}", text!("Строка"), integer(line)));
                    }
                    let row = ui
                        .add(egui::Button::selectable(*selected == Some(index), &label).truncate());
                    if row.clicked() {
                        *selected = Some(index);
                    }
                    if row.double_clicked() {
                        launch = Some((index, hit.browsable()));
                    }
                    row.on_hover_text(label);
                }
            });
    });
    launch
}
