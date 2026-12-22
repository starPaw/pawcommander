mod browser;
mod map;
#[cfg(test)]
mod tests;
mod views;

use self::browser::Browser;
use super::{
    comparison::{show_progress_with_stop, ComparisonBody, ComparisonDialog, Phase},
    footer::human_size,
    PawCommander,
};
use crate::{
    i18n::text,
    icons::{self, Icon},
    shortcuts::Command,
    theme::Palette,
    vfs::{
        usage::{self, Analysis, Coverage, Finish, Issue, Kind, Node, NodeId, Volume},
        Location,
    },
};
use eframe::egui;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
enum View {
    Columns,
    Map,
    #[default]
    Tree,
}

#[derive(Default)]
struct Display {
    view: View,
    files: bool,
    browser: Browser,
    hovered: Option<NodeId>,
}

fn accent(p: &Palette, index: usize) -> egui::Color32 {
    let colors = [
        p.blue,
        p.mauve,
        p.teal,
        p.peach,
        p.error,
        p.blue.lerp_to_gamma(p.teal, 0.5),
        p.yellow,
        p.success,
        p.muted,
    ];
    colors[index % colors.len()]
}

pub(super) struct DiskUsage {
    folder: Location,
    scan_root: Location,
    volume: Phase<Option<Volume>>,
    phase: Phase<Analysis>,
    display: Display,
    run: u64,
    focus_start: bool,
}

impl DiskUsage {
    fn new(folder: Location, ctx: &egui::Context) -> Self {
        Self {
            volume: Self::probe(folder.clone(), ctx),
            scan_root: folder.clone(),
            folder,
            phase: Phase::Ready,
            display: Display::default(),
            run: 0,
            focus_start: true,
        }
    }

    fn probe(folder: Location, ctx: &egui::Context) -> Phase<Option<Volume>> {
        Phase::start(ctx, move |_| Ok(usage::volume(&folder)))
    }

    pub(super) fn poll(&mut self) {
        self.volume.poll();
        let running = matches!(self.phase, Phase::Running(_));
        self.phase.poll();
        if running && let Phase::Finished(analysis) = &self.phase {
            self.display.browser = Browser::new(analysis);
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> bool {
        let mut start = false;
        let mut whole = false;
        let mut stop = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("disk_usage")).show(ctx, |ui| {
            let finished = matches!(self.phase, Phase::Finished(_));
            let bounds = ctx.content_rect().size();
            ui.set_width((bounds.x - 50.0).clamp(230.0, if finished { 1240.0 } else { 780.0 }));
            let top = ui.next_widget_position().y;
            ui.horizontal_wrapped(|ui| {
                ui.heading(Command::DiskUsage.label());
                match &self.volume {
                    Phase::Finished(Some(v)) => volume_info(ui, v),
                    Phase::Running(_) => {
                        ui.spinner();
                    }
                    _ => {
                        ui.weak(text!("Сведения о томе недоступны"));
                    }
                }
            });
            if !finished {
                let folder = self.scan_root.display().escape_debug().to_string();
                ui.add(egui::Label::new(&folder).truncate().selectable(true))
                    .on_hover_text(&folder);
            }
            ui.separator();
            match &mut self.phase {
                Phase::Ready => {}
                Phase::Running(worker) => {
                    show_progress_with_stop(
                        ui,
                        worker,
                        crate::i18n::key!("Проверяем занятое место…"),
                        crate::i18n::key!("Остановка…"),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label(text!("Просмотрено элементов"));
                        ui.strong(crate::i18n::display::integer(
                            worker.progress.snapshot().scanned_entries,
                        ));
                    });
                }
                Phase::Failed(error) => {
                    let message = egui::RichText::new(error.message(Command::DiskUsage.label()))
                        .color(ui.visuals().error_fg_color);
                    ui.add(egui::Label::new(message).wrap().selectable(true));
                }
                Phase::Stopped => {
                    ui.label(text!("Анализ места остановлен"));
                }
                Phase::Finished(analysis) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.display.view,
                            View::Columns,
                            text!("Колонки"),
                        );
                        ui.selectable_value(&mut self.display.view, View::Map, text!("Карта"));
                        ui.selectable_value(&mut self.display.view, View::Tree, text!("Дерево"));
                        ui.separator();
                        ui.selectable_value(&mut self.display.files, false, text!("Папки"));
                        ui.selectable_value(
                            &mut self.display.files,
                            true,
                            text!("Крупнейшие файлы"),
                        );
                    });
                    self.display.path_bar(ui, analysis);
                    egui::ScrollArea::vertical()
                        .id_salt(("usage-summary", self.run))
                        .max_height((bounds.y * 0.18).clamp(60.0, 145.0))
                        .show(ui, |ui| show_summary(ui, analysis, self.run));
                    let used = ui.next_widget_position().y - top;
                    let height = (bounds.y
                        - used
                        - if ui.available_width() < 550.0 {
                            155.0
                        } else {
                            108.0
                        })
                    .clamp(100.0, 600.0);
                    self.display.show(ui, analysis, self.run, height);
                }
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if let Phase::Running(worker) = &self.phase {
                    stop = ui
                        .add_enabled(
                            !worker.progress.cancel.is_requested(),
                            egui::Button::new(text!("Остановить")),
                        )
                        .clicked();
                } else {
                    let label = if finished || self.scan_root != self.folder {
                        text!("Анализировать папку")
                    } else {
                        text!("Начать анализ")
                    };
                    let response = ui
                        .button(label)
                        .on_hover_text(self.folder.display().escape_debug().to_string());
                    if self.focus_start && !ui.is_sizing_pass() {
                        response.request_focus();
                        self.focus_start = false;
                    }
                    start = response.clicked();
                    if let Phase::Finished(Some(v)) = &self.volume {
                        whole = ui
                            .button(text!("Анализировать весь том"))
                            .on_hover_text(v.root.display().escape_debug().to_string())
                            .clicked();
                    }
                    close = ui.button(text!("Закрыть")).clicked();
                }
            });
        });
        if let Phase::Running(worker) = &self.phase {
            if stop || modal.should_close() {
                worker.progress.cancel.request();
            }
        } else if close || modal.should_close() {
            return false;
        } else if start || whole {
            self.run = self.run.wrapping_add(1);
            let folder = self.folder.clone();
            self.display.browser = Browser::default();
            self.display.hovered = None;
            let target = match &self.volume {
                Phase::Finished(Some(v)) if whole => Some(v.clone()),
                _ => None,
            };
            self.scan_root = target
                .as_ref()
                .map_or_else(|| folder.clone(), |v| v.root.clone());
            self.volume = Self::probe(folder.clone(), ctx);
            self.phase = Phase::start(ctx, move |progress| match target {
                Some(volume) => usage::analyze_volume(&folder, &volume, progress),
                None => usage::analyze(&folder, progress),
            });
        }
        true
    }
}

fn volume_info(ui: &mut egui::Ui, v: &Volume) {
    let p = Palette::from_ctx(ui.ctx());
    ui.separator();
    let (icon, _) = ui.allocate_exact_size(egui::Vec2::splat(21.0), egui::Sense::hover());
    icons::paint(ui, icon, Icon::Drive, p.muted);
    let name = v.name.escape_debug().to_string();
    ui.add_sized(
        [ui.max_rect().width().min(190.0), 24.0],
        egui::Label::new(&name).truncate(),
    )
    .on_hover_text(&name);
    if v.total > 0 && ui.max_rect().width() > 650.0 {
        let (bar, _) = ui.allocate_exact_size(egui::vec2(88.0, 7.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 3.0, p.raised);
        let used = v.total.saturating_sub(v.available) as f32 / v.total as f32;
        ui.painter()
            .rect_filled(bar.with_max_x(bar.left() + used * bar.width()), 3.0, p.blue);
    }
    ui.label(crate::tr_format!(
        "{available} available of {capacity}",
        available = human_size(v.available),
        capacity = human_size(v.total)
    ));
}

fn show_summary(ui: &mut egui::Ui, analysis: &Analysis, run: u64) {
    let size = human_size(analysis.nodes[0].allocated);
    let total = match analysis.nodes[0].coverage {
        Coverage::Complete => crate::tr_format!("Allocated space counted: {size}", size = size),
        Coverage::Partial => crate::tr_format!("Partial allocated space: {size}", size = size),
        Coverage::Unavailable => text!("Не удалось учесть ни одного объекта").into(),
    };
    ui.horizontal_wrapped(|ui| {
        if analysis.is_partial() {
            ui.colored_label(ui.visuals().warn_fg_color, total);
        } else {
            ui.strong(total);
        }
        ui.separator();
        ui.weak(crate::tr_format!(
            "Files counted: {} · symbolic links skipped: {} · extra hard links excluded: {}",
            analysis.files.len(),
            analysis.symlinks,
            analysis.hard_links,
        ));
    });
    let status = match &analysis.finish {
        Finish::Stopped => Some(text!("Анализ места остановлен").into()),
        Finish::VolumeUnverified(error) => Some(crate::tr_format!(
            "Disk usage analysis stopped. {error}",
            error = crate::i18n::file_error(error)
        )),
        Finish::Complete => None,
    };
    if status.is_some() || analysis.root_verification.is_some() {
        egui::ScrollArea::vertical()
            .id_salt(("disk-usage-status", run))
            .max_height(96.0)
            .show(ui, |ui| {
                if let Some(status) = status {
                    warning(ui, status);
                }
                if let Some(error) = &analysis.root_verification {
                    warning(
                        ui,
                        crate::tr_format!(
                            "Could not verify the scanned folder. {error}",
                            error = crate::i18n::file_error(error)
                        ),
                    );
                }
            });
    }
    if analysis.issues > 0 {
        show_issues(ui, analysis, run);
    }
}

fn warning(ui: &mut egui::Ui, message: String) {
    let message = egui::RichText::new(message).color(ui.visuals().warn_fg_color);
    ui.add(egui::Label::new(message).wrap().selectable(true));
}

fn show_issues(ui: &mut egui::Ui, analysis: &Analysis, run: u64) {
    let count = analysis.issues;
    egui::CollapsingHeader::new(crate::tr_format!(
        "Items with scan errors: {count}",
        count = count
    ))
    .id_salt(("disk-usage-errors", run))
    .show(ui, |ui| {
        let shown = analysis.issue_examples.len();
        if shown < count {
            ui.weak(crate::tr_format!(
                "Showing {shown} of {count} scan errors.",
                shown = shown,
                count = count
            ));
        }
        egui::ScrollArea::vertical()
            .id_salt(("disk-usage-error-details", run))
            .max_height(100.0)
            .show(ui, |ui| {
                for &id in &analysis.issue_examples {
                    if let Some(Issue::Failure(error)) = &analysis.nodes[id].issue {
                        let message = crate::i18n::file_error(error);
                        ui.add(egui::Label::new(message).wrap().selectable(true));
                    }
                }
            });
    });
}

fn node_name(analysis: &Analysis, node: &Node) -> String {
    let name = analysis.name(node);
    if name.is_empty() {
        analysis.folder.name().escape_debug().to_string()
    } else {
        name.to_string_lossy().escape_debug().to_string()
    }
}

fn row_size(node: &Node) -> String {
    match (node.kind, node.coverage) {
        (_, Coverage::Unavailable) => text!("Нет данных").into(),
        (_, Coverage::Partial) => {
            crate::tr_format!("{size} (partial)", size = human_size(node.allocated))
        }
        (Kind::Symlink, _) => text!("Символическая ссылка").into(),
        (Kind::Other, _) => text!("Специальный объект").into(),
        (Kind::File, _) if node.hard_link => text!("Уже учтён").into(),
        _ => human_size(node.allocated),
    }
}

fn node_detail(analysis: &Analysis, id: NodeId) -> String {
    let node = &analysis.nodes[id];
    let mut detail = match &node.issue {
        Some(Issue::Failure(error)) => crate::i18n::file_error(error),
        _ => analysis
            .folder
            .join(analysis.path(id))
            .display()
            .escape_debug()
            .to_string(),
    };
    let bytes = node.allocated;
    if node.hard_link {
        detail.push('\n');
        detail.push_str(text!("Выделенные блоки учтены по другой жёсткой ссылке"));
    } else {
        match node.coverage {
            Coverage::Unavailable => {
                detail.push('\n');
                detail.push_str(text!("Нет данных"));
            }
            Coverage::Partial => detail.push_str(&crate::tr_format!(
                "\nAllocated space counted: {bytes} bytes (partial)",
                bytes = bytes
            )),
            Coverage::Complete => detail.push_str(&crate::tr_format!(
                "\nAllocated: {bytes} bytes",
                bytes = bytes
            )),
        }
    }
    if node.kind == Kind::File {
        let bytes = node.logical;
        detail.push_str(&crate::tr_format!(
            "\nFile length: {bytes} bytes",
            bytes = bytes
        ));
    }
    if let Some(issue) = &node.issue
        && !matches!(issue, Issue::Failure(_))
    {
        detail.push('\n');
        detail.push_str(issue_caption(issue));
    }
    detail
}

fn issue_caption(issue: &Issue) -> &'static str {
    match issue {
        Issue::Failure(_) => text!("Ошибка обхода"),
        Issue::AlreadyCounted => text!("Эта папка уже учтена"),
        Issue::Partial => text!("Папка проверена частично"),
        Issue::Pending => text!("Папка ещё не проверена"),
    }
}

impl PawCommander {
    pub(super) fn can_analyze_disk_usage(&self) -> bool {
        !self.conflict_open() && self.tab().path.local().is_some()
    }

    pub(super) fn open_disk_usage(&mut self, return_focus: Option<egui::Id>, ctx: &egui::Context) {
        if self.comparison.is_none() && self.can_analyze_disk_usage() {
            self.comparison = Some(ComparisonDialog::new(
                ComparisonBody::Usage(Box::new(DiskUsage::new(self.tab().path.clone(), ctx))),
                return_focus,
                ctx,
            ));
        }
    }
}
