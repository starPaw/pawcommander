//! An explicit paste captures one immutable payload. Only Create queues a write.
mod snapshot;

use super::{
    comparison::{ComparisonBody, ComparisonDialog, ComparisonResponse, Phase},
    file_templates::{creation_notice, CreationResult},
    footer::human_size,
    PawCommander,
};
use crate::{
    i18n::{display, text},
    shortcuts::Command,
    vfs::{
        file_templates::{self, NewFile, Source},
        Location,
    },
};
use eframe::egui;
use snapshot::{ReadError, Snapshot};
use std::sync::{mpsc, Arc};

pub(super) struct PasteFileDialog {
    directory: Location,
    capture: Phase<Result<Snapshot, ReadError>>,
    filename: String,
    focus_name: bool,
    creating: Option<mpsc::Receiver<Arc<CreationResult>>>,
    notice: Option<(String, bool)>,
}

impl PawCommander {
    pub(super) fn open_paste_as_file(
        &mut self,
        return_focus: Option<egui::Id>,
        ctx: &egui::Context,
    ) {
        if self.comparison.is_some() || !self.can_create_file() {
            return;
        }
        let dialog = PasteFileDialog {
            directory: self.tab().path.clone(),
            capture: snapshot::capture(ctx),
            filename: String::new(),
            focus_name: true,
            creating: None,
            notice: None,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::PasteAsFile(Box::new(dialog)),
            return_focus,
            ctx,
        ));
    }
}

impl PasteFileDialog {
    pub(super) fn poll(&mut self) {
        if matches!(self.capture, Phase::Running(_)) {
            self.capture.poll();
            if let Phase::Finished(Ok(snapshot)) = &self.capture {
                self.filename = format!("{}.{}", text!("Без названия"), snapshot.extension());
            }
        }
    }

    fn result(&mut self) -> Option<Location> {
        let result = self.creating.as_ref()?.try_recv();
        let target = self.directory.join(&self.filename);
        let message = match result {
            Ok(result) => {
                if let Ok(created) = result.as_ref() {
                    return Some(created.target.clone());
                }
                creation_notice(&target, &result)
            }
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(crate::tr_format!(
                "Could not confirm file creation at {path}. Check the destination folder.",
                path = target.display().escape_debug().to_string()
            )),
        };
        self.notice = Some(match message {
            Ok(status) => (status, false),
            Err(error) => (error, true),
        });
        self.creating = None;
        self.focus_name = true;
        None
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        if let Some(target) = self.result() {
            return ComparisonResponse::RevealItem(target);
        }
        let mut close = false;
        let mut submit = false;
        let mut retry = false;
        let modal = egui::Modal::new(egui::Id::unique("paste-as-file")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 52.0).clamp(230.0, 480.0));
            ui.heading(Command::PasteAsFile.label());
            let path = self.directory.display().escape_debug().to_string();
            ui.add(egui::Label::new(&path).truncate().selectable(true))
                .on_hover_text(path);
            ui.separator();
            match &self.capture {
                Phase::Running(_) | Phase::Ready => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(text!("Читаем буфер обмена…"));
                    });
                }
                Phase::Finished(Ok(snapshot)) => {
                    let size = human_size(snapshot.bytes.len() as u64);
                    if let Some([width, height]) = snapshot.dimensions {
                        let width = display::integer(width);
                        let height = display::integer(height);
                        ui.label(format!("PNG · {width} × {height} · {size}"));
                    } else {
                        ui.label(format!("UTF-8 · {size}"));
                    }
                    if self.creating.is_some() {
                        ui.label(&self.filename);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(text!("Создаём файл…"));
                        });
                    } else {
                        submit = name_field(
                            ui,
                            &mut self.filename,
                            &mut self.focus_name,
                            snapshot.dimensions.is_some(),
                        );
                    }
                }
                state => {
                    let message = match state {
                        Phase::Finished(Err(error)) => error.message().to_owned(),
                        Phase::Failed(error) => error.message(Command::PasteAsFile.label()),
                        _ => text!("Операция остановлена").to_owned(),
                    };
                    ui.colored_label(ui.visuals().error_fg_color, message);
                    retry = ui.button(text!("Прочитать буфер ещё раз")).clicked();
                }
            }
            if let Some((notice, failed)) = &self.notice {
                if *failed {
                    ui.colored_label(ui.visuals().error_fg_color, notice);
                } else {
                    ui.label(notice);
                }
            }
            close = ui
                .button(if self.creating.is_some() {
                    text!("Закрыть")
                } else {
                    text!("Отмена")
                })
                .clicked();
        });
        if close || modal.should_close() {
            return ComparisonResponse::Close;
        }
        if retry {
            self.capture = snapshot::capture(ctx);
        }
        if submit && let Phase::Finished(Ok(snapshot)) = &self.capture {
            let job = NewFile {
                directory: self.directory.clone(),
                name: self.filename.clone(),
                source: Source::Clipboard(Arc::clone(&snapshot.bytes)),
            };
            let (reply, result) = mpsc::channel();
            self.creating = Some(result);
            self.notice = None;
            return ComparisonResponse::CreateFile(job, reply);
        }
        ComparisonResponse::Open
    }
}

fn name_field(
    ui: &mut egui::Ui,
    filename: &mut String,
    focus_name: &mut bool,
    image: bool,
) -> bool {
    let label = text!("Имя файла");
    ui.label(label);
    let mut output = egui::TextEdit::singleline(filename)
        .desired_width(f32::INFINITY)
        .show(ui);
    let field = &output.response;
    ui.ctx()
        .accesskit_node_builder(field.id, |node| node.set_label(label));
    if *focus_name && !ui.is_sizing_pass() {
        field.request_focus();
        let stem = filename
            .rsplit_once('.')
            .map_or(filename.as_str(), |(stem, _)| stem);
        output
            .state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(stem.chars().count()),
            )));
        output.state.store(ui.ctx(), field.id);
        *focus_name = false;
    }
    if !image {
        ui.horizontal(|ui| {
            for (ext, title) in [(".txt", "TXT"), (".md", "Markdown")] {
                if ui
                    .selectable_label(has_extension(filename, ext), title)
                    .clicked()
                {
                    set_extension(filename, ext);
                }
            }
        });
    }
    let valid_format = if image {
        has_extension(filename, ".png")
    } else {
        has_extension(filename, ".txt") || has_extension(filename, ".md")
    };
    let valid_name = file_templates::validate_filename(filename).is_ok();
    if !valid_name {
        ui.colored_label(
            ui.visuals().error_fg_color,
            text!("Введите имя файла без разделителей пути"),
        );
    } else if !valid_format {
        ui.colored_label(
            ui.visuals().error_fg_color,
            if image {
                text!("Укажите расширение .png")
            } else {
                text!("Укажите расширение .txt или .md")
            },
        );
    }
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let valid = valid_name && valid_format;
    ui.add_enabled(valid, egui::Button::new(text!("Создать")))
        .clicked()
        || (valid && enter)
}

fn has_extension(name: &str, suffix: &str) -> bool {
    name.len() > suffix.len()
        && name
            .get(name.len() - suffix.len()..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
}

fn set_extension(name: &mut String, suffix: &str) {
    for old in [".txt", ".md"] {
        if has_extension(name, old) {
            name.truncate(name.len() - old.len());
            break;
        }
    }
    name.push_str(suffix);
}

#[cfg(test)]
mod tests;
