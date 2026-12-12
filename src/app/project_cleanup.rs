use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    footer::human_size,
    PawCommander,
};
use crate::{
    i18n::text,
    shortcuts::Command,
    vfs::{
        project_cleanup::{self, Plan, Scan},
        Location,
    },
};
use eframe::egui;
use std::collections::BTreeSet;

pub(super) struct ProjectCleanup {
    folder: Location,
    phase: Phase<Scan>,
    selected: BTreeSet<usize>,
    reviewing: bool,
    focus_scan: bool,
    run: u64,
}

impl ProjectCleanup {
    fn new(folder: Location) -> Self {
        Self {
            folder,
            phase: Phase::Ready,
            selected: BTreeSet::new(),
            reviewing: false,
            focus_scan: true,
            run: 0,
        }
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.selected.clear();
        self.reviewing = false;
        self.run = self.run.wrapping_add(1);
        let folder = self.folder.clone();
        self.phase = Phase::start(ctx, move |progress| {
            project_cleanup::scan(&folder, progress)
        });
    }

    fn confirmed(&self) -> Option<Plan> {
        if self.reviewing
            && let Phase::Finished(scan) = &self.phase
        {
            return scan.plan(&self.selected);
        }
        None
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let reviewing = self.reviewing;
        let (mut scan, mut confirm, mut close) = (false, false, false);
        let modal = egui::Modal::new(egui::Id::unique("project-cleanup")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 52.0).clamp(240.0, 760.0));
            ui.heading(Command::ProjectCleanup.label());
            let folder = self.folder.display().escape_debug().to_string();
            ui.add(egui::Label::new(&folder).truncate().selectable(true)).on_hover_text(folder);
            ui.separator();
            match &mut self.phase {
                Phase::Ready => {
                    ui.label(text!("Ищем node_modules, target, .venv и данные сборок Xcode в DerivedData по структуре локальных проектов. Ссылки не раскрываются."));
                }
                Phase::Running(worker) => {
                    show_progress_with_stop(ui, worker,
                        crate::i18n::key!("Проверяем папки проектов…"),
                        crate::i18n::key!("Остановка…"),
                    );
                    if ui.add_enabled(!worker.progress.cancel.is_requested(),
                        egui::Button::new(text!("Остановить"))).clicked() {
                        worker.progress.cancel.request();
                    }
                }
                Phase::Stopped => { ui.label(text!("Операция остановлена")); }
                Phase::Failed(error) => {
                    ui.colored_label(ui.visuals().error_fg_color,
                        error.message(Command::ProjectCleanup.label()));
                }
                Phase::Finished(result) => {
                    show_candidates(ui, result, &mut self.selected, reviewing, self.run);
                }
            }
            ui.add_space(6.0);
            if reviewing {
                ui.label(text!("Остановите сборки и проверьте список. Переместить выбранные папки со всем содержимым в системную Корзину?"));
                ui.horizontal(|ui| {
                    if ui.button(text!("Назад")).clicked() {
                        self.reviewing = false;
                    }
                    confirm = ui.button(text!("В корзину")).clicked();
                });
            } else if !matches!(self.phase, Phase::Running(_)) {
                ui.horizontal_wrapped(|ui| {
                    let start = ui.button(text!("Найти папки проектов"));
                    if self.focus_scan && !ui.is_sizing_pass() {
                        start.request_focus();
                        self.focus_scan = false;
                    }
                    scan = start.clicked();
                    let count = self.selected.len();
                    let review = crate::tr_format!("Review selected ({count})", count = count);
                    if ui.add_enabled(count > 0, egui::Button::new(review)).clicked() {
                        self.reviewing = true;
                    }
                    close = ui.button(text!("Закрыть")).clicked();
                });
            }
        });
        if modal.should_close() {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
            } else if reviewing {
                self.reviewing = false;
            } else {
                return ComparisonResponse::Close;
            }
        } else if close {
            return ComparisonResponse::Close;
        } else if reviewing
            && confirm
            && let Some(plan) = self.confirmed()
        {
            return ComparisonResponse::TrashProjectFolders(Box::new(plan));
        } else if scan {
            self.start(ctx);
        }
        ComparisonResponse::Open
    }
}

fn show_candidates(
    ui: &mut egui::Ui,
    scan: &Scan,
    selected: &mut BTreeSet<usize>,
    reviewing: bool,
    run: u64,
) {
    if let Some(error) = &scan.first_issue {
        ui.collapsing(
            crate::tr_format!(
                "Skipped unavailable or changed entries: {skipped}",
                skipped = scan.skipped
            ),
            |ui| {
                ui.label(crate::i18n::file_error(error));
            },
        );
    }
    if scan.candidates.is_empty() {
        ui.label(text!(
            "Подтверждённых папок сборки и зависимостей не найдено."
        ));
        return;
    }
    ui.label(text!("Оценка не учитывает файлы с несколькими жёсткими ссылками. Место может освободиться только после очистки Корзины. Клоны APFS могут занимать общие блоки."));
    let height = (ui.ctx().content_rect().height() * 0.44).clamp(90.0, 390.0);
    let row_height = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body));
    let subset = reviewing.then(|| selected.iter().copied().collect::<Vec<_>>());
    let count = subset.as_ref().map_or(scan.candidates.len(), Vec::len);
    egui::ScrollArea::both()
        .id_salt(("project-folders", run, reviewing))
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, count, |ui, range| {
            for row in range {
                let index = subset.as_ref().map_or(row, |ids| ids[row]);
                let candidate = &scan.candidates[index];
                let path = format!("{:?}", candidate.path);
                let label = format!(
                    "{} · {} · {path}",
                    candidate.kind.label(),
                    human_size(candidate.allocated)
                );
                ui.push_id(index, |ui| {
                    if reviewing {
                        ui.add(egui::Label::new(label).extend().selectable(true));
                    } else {
                        let mut checked = selected.contains(&index);
                        if ui.checkbox(&mut checked, label).changed() {
                            if checked {
                                selected.insert(index);
                            } else {
                                selected.remove(&index);
                            }
                        }
                    }
                });
            }
        });
    let total = selected.iter().fold(0u64, |sum, &i| {
        sum.saturating_add(scan.candidates[i].allocated)
    });
    let count = crate::tr_format!("Selected items: {count}", count = selected.len());
    let size = crate::tr_format!("Allocated space counted: {size}", size = human_size(total));
    ui.strong(format!("{count} · {size}"));
}

impl PawCommander {
    pub(super) fn can_clean_projects(&self) -> bool {
        !self.conflict_open() && self.tab().path.local().is_some()
    }

    pub(super) fn open_project_cleanup(&mut self, focus: Option<egui::Id>, ctx: &egui::Context) {
        if self.comparison.is_none() && self.can_clean_projects() {
            self.comparison = Some(ComparisonDialog::new(
                ComparisonBody::ProjectCleanup(Box::new(ProjectCleanup::new(
                    self.tab().path.clone(),
                ))),
                focus,
                ctx,
            ));
        }
    }

    pub(super) fn enqueue_project_cleanup(&mut self, plan: Plan, ctx: &egui::Context) {
        let label = text!("Перемещение папок сборки и зависимостей в Корзину");
        let description = format!("{label} ({}) · {:?}", plan.count(), plan.root());
        self.start_typed_stoppable_job(ctx, label, description, move |progress| {
            let report = plan.apply(progress)?;
            Ok(crate::i18n::duplicate_trash_summary(
                report.completed,
                report.warnings,
                report.cancelled,
            ))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operations::Progress;
    use std::fs;

    #[test]
    fn only_a_reviewed_nonempty_selection_can_create_a_new_cleanup_job() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/CACHEDIR.TAG"), "cache").unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
        let mut dialog = ProjectCleanup::new(Location::Local(root));
        dialog.phase = Phase::Finished(
            project_cleanup::scan(&dialog.folder, &mut Progress::default()).unwrap(),
        );
        assert!(dialog.selected.is_empty());
        assert!(dialog.confirmed().is_none());
        dialog.selected.insert(0);
        assert!(dialog.confirmed().is_none());
        dialog.reviewing = true;
        assert_eq!(dialog.confirmed().unwrap().count(), 1);
        dialog.selected.clear();
        assert!(dialog.confirmed().is_none());
        dialog.selected.insert(0);
        dialog.phase = Phase::Stopped;
        assert!(dialog.confirmed().is_none());
    }
}
