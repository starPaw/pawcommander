//! Local Git history. Reads stay on workers and extraction uses New File's
//! guarded, no-replace queue rather than changing the index or working file.
use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse, Phase},
    file_templates::{creation_notice, CreationResult},
    footer::human_size,
    PawCommander,
};
use crate::{
    git_history::{self as git, Body, Error, History, Preview, Record, MAX_COPY},
    i18n::{display, text},
    shortcuts::Command,
    vfs::{
        file_templates::{NewFile, Source},
        Location,
    },
};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

type PendingCopy = (Location, mpsc::Receiver<Arc<CreationResult>>);

pub(super) struct FileHistory {
    file: PathBuf,
    history: Phase<Result<History, Error>>,
    selected: Option<usize>,
    preview: Phase<Result<Preview, Error>>,
    creating: Option<PendingCopy>,
    problem: Option<String>,
}

impl PawCommander {
    pub(super) fn open_selected_history(&mut self, ctx: &egui::Context) {
        if let Some(path) = self
            .tab()
            .selected_regular_file(self.folder_view(self.active))
        {
            self.open_git_history(self.active, path, ctx.memory(|m| m.focused()), ctx);
        }
    }

    pub(super) fn open_git_history(
        &mut self,
        pane: usize,
        path: Location,
        focus: Option<egui::Id>,
        ctx: &egui::Context,
    ) {
        let Location::Local(file) = path else {
            return;
        };
        if self.comparison.is_some() || self.conflict_open() || pane >= self.panes.len() {
            return;
        }
        self.active = pane;
        let target = file.clone();
        let dialog = FileHistory {
            file,
            history: Phase::start(ctx, move |progress| {
                Ok(git::history(&target, &|| {
                    progress.check_cancelled().is_err()
                }))
            }),
            selected: None,
            preview: Phase::Ready,
            creating: None,
            problem: None,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::GitFileHistory(Box::new(dialog)),
            focus,
            ctx,
        ));
    }
}

fn message(error: Error) -> &'static str {
    match error {
        Error::NoRepository => text!("Папка не принадлежит рабочей копии Git."),
        Error::NotTracked => text!("Для этого обычного файла нет версии в HEAD."),
        Error::Read => {
            text!("Не удалось прочитать объекты Git. Проверьте доступность локальной истории.")
        }
        Error::StaleFolder => text!("Исходная папка изменилась. Откройте историю снова."),
        Error::Large => text!("Версия больше 32 МиБ. Извлечение недоступно."),
        Error::Cancelled => text!("Операция остановлена"),
    }
}

fn loaded<'a, T>(phase: &'a Phase<Result<T, Error>>, ui: &mut egui::Ui) -> Option<&'a T> {
    match phase {
        Phase::Finished(Ok(value)) => return Some(value),
        Phase::Finished(Err(error)) => {
            ui.label(message(*error));
        }
        Phase::Failed(error) => {
            ui.label(error.message(Command::GitFileHistory.label()));
        }
        Phase::Running(_) | Phase::Ready => {
            ui.spinner();
            ui.label(text!("Читаем историю Git…"));
        }
        Phase::Stopped => {
            ui.label(text!("Операция остановлена"));
        }
    }
    None
}

fn label(row: &Record) -> String {
    let date = chrono::DateTime::from_timestamp(row.time, 0)
        .map(|time| {
            display::date(
                time.with_timezone(&chrono::Local),
                display::DateStyle::Seconds,
            )
        })
        .unwrap_or_default();
    format!(
        "{} · {}\n{} · {}",
        &row.id.to_string()[..10],
        row.subject,
        row.author,
        date
    )
}

fn versions(ui: &mut egui::Ui, history: &History, active: usize, height: f32) -> Option<usize> {
    let mut clicked = None;
    let line = ui.text_style_height(&egui::TextStyle::Button) * 2.0 + 10.0;
    egui::ScrollArea::vertical()
        .id_salt("commits")
        .auto_shrink([false, false])
        .max_height(height)
        .show_rows(ui, line, history.rows.len(), |ui, range| {
            for index in range {
                let row = &history.rows[index];
                let title = label(row);
                let button = egui::Button::selectable(index == active, &title).truncate();
                let response = ui.add_sized([ui.available_width(), line], button);
                ui.ctx()
                    .accesskit_node_builder(response.id, |node| node.set_label(title.clone()));
                if response.on_hover_text(&title).clicked() {
                    clicked = Some(index);
                }
            }
        });
    clicked
}

fn patch(ui: &mut egui::Ui, row: &Record, preview: &Preview, height: f32) {
    let current = row
        .current
        .path
        .display()
        .to_string()
        .escape_debug()
        .to_string();
    let path = match &row.previous {
        Some(old) if old.path != row.current.path => format!(
            "{} -> {current}",
            old.path.display().to_string().escape_debug()
        ),
        _ => current,
    };
    ui.add(egui::Label::new(&path).truncate())
        .on_hover_text(path);
    let mut details = format!(
        "{} -> {}",
        human_size(preview.old_size as u64),
        human_size(preview.size as u64)
    );
    if let Some(old) = &row.previous
        && old.mode != row.current.mode
    {
        details.push_str(&format!(" · {:o} -> {:o}", old.mode, row.current.mode));
    }
    ui.weak(details);
    show_blob_diff(ui, preview, height, &row.id.to_string());
}

pub(super) fn show_blob_diff(ui: &mut egui::Ui, preview: &Preview, height: f32, salt: &str) {
    match &preview.body {
        Body::Binary if preview.name.is_none() => {
            ui.label(text!(
                "Двоичные данные или текст не в UTF-8. Построчное сравнение недоступно."
            ));
        }
        Body::Binary => {
            ui.label(text!(
                "Двоичные данные или текст не в UTF-8. Доступны размер и извлечение."
            ));
        }
        Body::Large => {
            ui.label(text!("Файл слишком большой для построчного сравнения."));
        }
        Body::Same => {
            ui.label(text!("Содержимое файла не изменилось."));
        }
        Body::Text { lines, partial } => {
            if *partial {
                ui.label(text!("Показана только часть изменений."));
            }
            if lines.is_empty() {
                ui.label(text!("Пустой файл"));
                return;
            }
            let step = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::both()
                .id_salt(("patch", salt))
                .auto_shrink([false, false])
                .max_height(height)
                .show_rows(ui, step, lines.len(), |ui, range| {
                    for line in &lines[range] {
                        let color = match line.as_bytes().first() {
                            Some(b'+') => ui.visuals().hyperlink_color,
                            Some(b'-') => ui.visuals().error_fg_color,
                            Some(b'@') => ui.visuals().weak_text_color(),
                            _ => ui.visuals().text_color(),
                        };
                        ui.add(
                            egui::Label::new(egui::RichText::new(line).monospace().color(color))
                                .extend()
                                .selectable(true),
                        );
                    }
                });
        }
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Select(usize),
    Extract,
    Close,
}

impl FileHistory {
    pub(super) fn poll(&mut self) {
        self.history.poll();
        self.preview.poll();
    }

    fn select(&mut self, index: usize, ctx: &egui::Context) {
        let Phase::Finished(Ok(history)) = &self.history else {
            return;
        };
        let Some(row) = history.rows.get(index).cloned() else {
            return;
        };
        let scope = history.scope.clone();
        self.problem = None;
        self.selected = Some(index);
        self.preview = Phase::start(ctx, move |progress| {
            Ok(git::preview(&scope, &row, &|| {
                progress.check_cancelled().is_err()
            }))
        });
    }

    fn result(&mut self) -> Option<Location> {
        let (target, receiver) = self.creating.as_ref()?;
        self.problem = Some(match receiver.try_recv() {
            Ok(result) => {
                if let Ok(created) = result.as_ref() {
                    return Some(created.target.clone());
                }
                creation_notice(target, &result).unwrap_or_else(|error| error)
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                text!("Не удалось подтвердить создание копии. Проверьте папку.").into()
            }
            Err(mpsc::TryRecvError::Empty) => return None,
        });
        self.creating = None;
        None
    }

    fn extract(&mut self) -> ComparisonResponse {
        let (Some(index), Phase::Finished(Ok(history)), Phase::Finished(Ok(preview))) =
            (&self.selected, &self.history, &self.preview)
        else {
            return ComparisonResponse::Open;
        };
        let Some(name) = &preview.name else {
            return ComparisonResponse::Open;
        };
        let job = NewFile {
            directory: Location::Local(history.scope.folder.clone()),
            name: name.clone(),
            source: Source::GitRevision(git::Extraction::new(
                &history.scope,
                &history.rows[*index],
            )),
        };
        let (reply, receiver) = mpsc::channel();
        self.creating = Some((job.target(), receiver));
        self.problem = None;
        ComparisonResponse::CreateFile(job, reply)
    }

    fn content(&self, ui: &mut egui::Ui, file_work: bool) -> Option<Choice> {
        let mut choice = None;
        ui.horizontal_wrapped(|ui| {
            ui.heading(Command::GitFileHistory.label());
            if ui.button(text!("Закрыть")).clicked() {
                choice = Some(Choice::Close);
            }
        });
        let file = self.file.display().to_string().escape_debug().to_string();
        ui.add(egui::Label::new(&file).truncate())
            .on_hover_text(file);
        let Some(history) = loaded(&self.history, ui) else {
            return choice;
        };
        if history.partial {
            ui.label(text!(
                "История неполная. Часть коммитов или переименований недоступна."
            ));
        }
        let Some(active) = self.selected else {
            return choice;
        };
        let row = &history.rows[active];
        let height = (ui.ctx().content_rect().height() - 295.0).clamp(115.0, 430.0);
        ui.separator();
        ui.columns(2, |columns| {
            if let Some(index) = versions(&mut columns[0], history, active, height) {
                choice = Some(Choice::Select(index));
            }
            let ui = &mut columns[1];
            ui.add(
                egui::Label::new(row.id.to_string())
                    .truncate()
                    .selectable(true),
            )
            .on_hover_text(row.id.to_string());
            if let Some(view) = loaded(&self.preview, ui) {
                patch(ui, row, view, (height - 100.0).max(64.0));
            }
        });
        ui.separator();
        if let Some(problem) = &self.problem {
            ui.colored_label(ui.visuals().error_fg_color, problem);
            if ui.button(text!("Обновить свободное имя")).clicked() {
                choice = Some(Choice::Select(active));
            }
        }
        if let Phase::Finished(Ok(view)) = &self.preview {
            if let Some(name) = &view.name {
                ui.label(text!("Новый файл рядом с исходным"));
                ui.horizontal_wrapped(|ui| {
                    ui.strong(name);
                    if ui
                        .add_enabled(
                            !file_work && self.problem.is_none(),
                            egui::Button::new(text!("Извлечь копию")),
                        )
                        .clicked()
                    {
                        choice = Some(Choice::Extract);
                    }
                });
            } else if view.size > MAX_COPY {
                ui.label(message(Error::Large));
            } else {
                ui.label(text!("Не удалось подобрать свободное имя рядом с файлом."));
            }
        }
        choice
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, file_work: bool) -> ComparisonResponse {
        if let Some(created) = self.result() {
            return ComparisonResponse::RevealItem(created);
        }
        if self.selected.is_none() {
            self.select(0, ctx);
        }
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("git-file-history")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(300.0, 980.0));
            if let Some((target, _)) = &self.creating {
                ui.spinner();
                ui.label(text!("Создание файла"));
                ui.label(target.display().to_string().escape_debug().to_string());
                if ui.button(text!("Закрыть")).clicked() {
                    choice = Some(Choice::Close);
                }
            } else {
                choice = self.content(ui, file_work);
            }
        });
        if modal.should_close() || matches!(choice, Some(Choice::Close)) {
            return ComparisonResponse::Close;
        }
        match choice {
            Some(Choice::Select(i)) => self.select(i, ctx),
            Some(Choice::Extract) => return self.extract(),
            _ => {}
        }
        ComparisonResponse::Open
    }
}
