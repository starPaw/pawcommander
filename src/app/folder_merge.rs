mod tree;

use super::{
    comparison::{
        show_pair, show_progress, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    file_error::SyncError,
    i18n::{key, text},
    operations::TransferError,
    shortcuts::Command,
    vfs::{merge::MergePlan, Location, SyncReport},
};
use eframe::egui::{self, Key};

pub(super) struct FolderMerge {
    folders: [Location; 2],
    read_only: [bool; 2],
    phase: Phase<Box<MergePlan>>,
    tree: tree::Tree,
    confirm: bool,
    scan: u64,
}

impl FolderMerge {
    fn start(&mut self, ctx: &egui::Context) {
        self.tree = tree::Tree::default();
        self.confirm = false;
        self.scan = self.scan.wrapping_add(1);
        let folders = self.folders.clone();
        self.phase = Phase::start(ctx, move |progress| {
            MergePlan::build(folders, progress).map(Box::new)
        });
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut close = false;
        let mut swap = false;
        let mut rebuild = false;
        let mut apply = false;
        let modal = egui::Modal::new(egui::Id::unique("folder-merge")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(240., 960.));
            ui.heading(Command::MergeFolders.label());
            show_pair(
                ui,
                &self.folders,
                [key!("Откуда копировать"), key!("Куда объединить")],
            );
            if self.read_only[1] {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    text!("В папку назначения нельзя записывать. Поменяйте направление."),
                );
            }
            if let Phase::Running(worker) = &mut self.phase {
                show_progress(ui, worker, key!("Проверяем содержимое папок…"));
                if ui
                    .add_enabled(
                        !worker.progress.cancel.is_requested(),
                        egui::Button::new(text!("Остановить")),
                    )
                    .clicked()
                    || ctx.input(|input| input.key_pressed(Key::Escape))
                {
                    worker.progress.cancel.request();
                }
                return;
            }
            let mut selected = false;
            match &mut self.phase {
                Phase::Finished(plan) => {
                    let height = (ctx.content_rect().height() - 372.).clamp(72., 490.);
                    ui.push_id(self.scan, |ui| {
                        self.tree.show(ui, plan, height, self.confirm)
                    });
                    let [add, replace] = plan.selected();
                    selected = add + replace > 0 && !self.read_only[1];
                    ui.strong(crate::tr_format!(
                        "Selected additions: {add} · Replacements: {replace}",
                        add = add,
                        replace = replace
                    ));
                }
                Phase::Failed(error) => {
                    egui::ScrollArea::vertical()
                        .max_height(120.)
                        .show(ui, |ui| {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                error.message(Command::MergeFolders.label()),
                            );
                        });
                }
                Phase::Stopped => {
                    ui.label(text!("Проверка папок остановлена"));
                }
                Phase::Ready | Phase::Running(_) => {}
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if self.confirm {
                    apply = ui
                        .add_enabled(selected, egui::Button::new(text!("Применить объединение")))
                        .clicked();
                    if ui.button(text!("Вернуться к выбору")).clicked() {
                        self.confirm = false;
                    }
                } else {
                    if ui
                        .add_enabled(selected, egui::Button::new(text!("Проверить выбор")))
                        .clicked()
                    {
                        self.confirm = true;
                    }
                    swap = ui
                        .button(text!("Поменять направление и пересчитать"))
                        .clicked();
                    rebuild = ui.button(text!("Повторить проверку")).clicked();
                }
                close = ui.button(text!("Отмена")).clicked();
            });
        });
        if matches!(self.phase, Phase::Running(_)) {
            return ComparisonResponse::Open;
        }
        if close || modal.should_close() {
            return ComparisonResponse::Close;
        }
        if apply && let Phase::Finished(plan) = std::mem::replace(&mut self.phase, Phase::Ready) {
            return ComparisonResponse::ApplyMerge(plan);
        }
        if swap || rebuild {
            if swap {
                self.folders.swap(0, 1);
                self.read_only.swap(0, 1);
            }
            self.start(ctx);
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn open_folder_merge(
        &mut self,
        return_focus: Option<egui::Id>,
        ctx: &egui::Context,
    ) {
        if self.comparison.is_some() || !self.can_compare_folders() {
            return;
        }
        let folders = [self.active, 1 - self.active].map(|i| self.panes[i].tab().path.clone());
        let read_only = folders
            .each_ref()
            .map(|path| self.settings.sftp_access.blocks(path));
        let mut dialog = FolderMerge {
            folders,
            read_only,
            phase: Phase::Ready,
            tree: tree::Tree::default(),
            confirm: false,
            scan: 0,
        };
        dialog.start(ctx);
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::Merge(Box::new(dialog)),
            return_focus,
            ctx,
        ));
    }

    pub(super) fn enqueue_folder_merge(&mut self, plan: Box<MergePlan>, ctx: &egui::Context) {
        let [source, destination] = plan.folders();
        self.start_typed_stoppable_job(
            ctx,
            text!("Объединение папок"),
            format!("{} -> {}", source.display(), destination.display()),
            move |progress| {
                let SyncReport { completed, result } = plan.apply(progress);
                match result {
                    Ok(()) => Ok(crate::tr_format!(
                        "Merge complete. Completed: {completed}.",
                        completed = completed
                    )),
                    Err(TransferError::Cancelled) => Ok(crate::tr_format!(
                        "Merge stopped. Completed: {completed}.",
                        completed = completed
                    )),
                    Err(error) => Err(SyncError::applying(completed, error)),
                }
            },
        );
    }
}
