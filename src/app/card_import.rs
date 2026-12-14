use super::{
    comparison::{
        show_progress_with_stop, ComparisonBody, ComparisonDialog, ComparisonResponse, Phase,
    },
    PawCommander,
};
use crate::{
    i18n::{key, text},
    shortcuts::Command,
    vfs::{
        card_import::{self, Plan, Status},
        Location,
    },
};
use eframe::egui;

pub(super) struct Dialog {
    card: Location,
    library: Location,
    event: String,
    focus_event: bool,
    preview: Phase<Plan>,
}

fn clip(ui: &mut egui::Ui, value: String) {
    ui.add(egui::Label::new(&value).truncate())
        .on_hover_text(value);
}

fn review(ui: &mut egui::Ui, plan: &Plan) {
    if plan.rows.is_empty() {
        ui.label(text!("Файлы RAW, JPEG или XMP не найдены."));
        return;
    }
    let count = plan.rows.len();
    let other = count - plan.new - plan.duplicates;
    ui.strong(format!(
        "{} {} · {} {} · {} {}",
        text!("Новых комплектов"),
        plan.new,
        text!("Дубликатов"),
        plan.duplicates,
        text!("Других пропусков"),
        other
    ));
    if plan.ready() {
        ui.label(format!(
            "{} · {:.2} MiB",
            text!("Копирование с проверкой SHA-256"),
            plan.bytes as f64 / 1048576.0
        ));
    }
    ui.small(text!("Импортируются только новые комплекты. Частичные дубли, неоднозначные пары и занятые имена пропускаются."));
    let height = (ui.ctx().content_rect().height() * 0.38).clamp(72.0, 352.0);
    let row_height =
        ui.text_style_height(&egui::TextStyle::Body) * 2.0 + ui.spacing().item_spacing.y;
    egui::ScrollArea::vertical()
        .id_salt("card-import-files")
        .min_scrolled_height(height)
        .max_height(height)
        .show_rows(ui, row_height, count, |ui, range| {
            for row in &plan.rows[range] {
                let names = row
                    .choice
                    .set
                    .members
                    .iter()
                    .map(|m| m.name.escape_debug().to_string())
                    .collect::<Vec<_>>()
                    .join("  +  ");
                let input = row.folder.display().to_string();
                let input = if input.is_empty() {
                    names
                } else {
                    format!("{}/{}", input.escape_debug(), names)
                };
                clip(ui, input);
                let mut summary = row.status.label().to_owned();
                if row.status != Status::Ambiguous {
                    if row.file_date {
                        summary.push_str(&format!(" · {}", text!("Дата файла")));
                    }
                    if row.unknown_camera {
                        summary.push_str(&format!(" · {}", text!("Камера неизвестна")));
                    }
                    if row.status != Status::Duplicate {
                        summary.push_str(&format!(
                            " -> {}",
                            row.destination.display().to_string().escape_debug()
                        ));
                    }
                }
                let color = match row.status {
                    Status::New => ui.visuals().text_color(),
                    Status::Duplicate => ui.visuals().weak_text_color(),
                    _ => ui.visuals().warn_fg_color,
                };
                ui.add(egui::Label::new(egui::RichText::new(&summary).color(color)).truncate())
                    .on_hover_text(summary);
            }
        });
}

impl Dialog {
    pub(super) fn poll(&mut self) {
        self.preview.poll();
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> ComparisonResponse {
        let mut close = false;
        let mut stop = false;
        let mut preview = false;
        let mut edit = false;
        let mut apply = false;
        let modal=egui::Modal::new(egui::Id::unique("card-import")).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-48.0).clamp(290.0,820.0));
            ui.heading(Command::CardImport.label());
            clip(ui,format!("{} · {}",text!("Папка на карте"),self.card.display().escape_debug()));
            clip(ui,format!("{} · {}",text!("Медиатека"),self.library.display().escape_debug()));
            if let Phase::Running(worker)=&mut self.preview{
                show_progress_with_stop(ui,worker,key!("Сверяем снимки и медиатеку по SHA-256…"),key!("Остановка…"));
                stop=ui.button(text!("Остановить")).clicked();
                return;
            }
            if let Phase::Finished(plan)=&self.preview{
                review(ui,plan);
                ui.horizontal_wrapped(|ui|{
                    close=ui.button(text!("Отмена")).clicked();
                    edit=ui.button(text!("Изменить событие")).clicked();
                    preview=ui.button(text!("Проверить заново")).clicked();
                    apply=ui.add_enabled(plan.ready(),egui::Button::new(text!("Импортировать новые комплекты"))).clicked();
                });
                return;
            }
            ui.label(text!("Имя события"));
            let input=ui.add(egui::TextEdit::singleline(&mut self.event).char_limit(128).desired_width(ui.available_width()));
            if self.focus_event{input.request_focus();self.focus_event=false;}
            ui.label(text!("Событие / дата съёмки / камера / исходное имя"));
            ui.small(text!("Будут проверены подпапки карты и всей медиатеки. Повторные снимки распознаются по содержимому даже после переименования."));
            ui.small(text!("Если EXIF недоступен, используются дата изменения файла и папка Unknown camera. Оригиналы на карте останутся без изменений."));
            let valid=card_import::valid_event(&self.event);
            if !self.event.is_empty()&&!valid{ui.colored_label(ui.visuals().warn_fg_color,text!("Введите одно допустимое имя события без пути."));}
            if let Phase::Failed(error)=&self.preview{
                ui.colored_label(ui.visuals().error_fg_color,error.message(Command::CardImport.label()));
            }
            if matches!(self.preview,Phase::Stopped){ui.label(text!("Предпросмотр остановлен"));}
            ui.horizontal_wrapped(|ui|{
                close=ui.button(text!("Отмена")).clicked();
                preview=ui.add_enabled(valid,egui::Button::new(text!("Проверить импорт"))).clicked();
            });
        });
        if stop || close || modal.should_close() {
            if let Phase::Running(worker) = &self.preview {
                worker.progress.cancel.request();
            } else {
                return ComparisonResponse::Close;
            }
        } else if preview {
            let source = self.card.clone();
            let target = self.library.clone();
            let event = self.event.clone();
            self.preview = Phase::start(ctx, move |progress| {
                card_import::prepare(source, target, event, progress)
            });
        } else if edit {
            self.preview = Phase::Ready;
            self.focus_event = true;
        } else if apply
            && let Phase::Finished(plan) = std::mem::replace(&mut self.preview, Phase::Ready)
            && plan.ready()
        {
            return ComparisonResponse::ApplyCardImport(Box::new(plan));
        }
        ComparisonResponse::Open
    }
}

impl PawCommander {
    pub(super) fn can_import_card(&self) -> bool {
        if !self.can_open_photo_sets() || !self.settings.split {
            return false;
        }
        let other = &self.panes[1 - self.active].tab().path;
        other.local().is_some() && *other != self.tab().path
    }

    pub(super) fn open_card_import(&mut self, focus: Option<egui::Id>, ctx: &egui::Context) {
        if self.comparison.is_some() || !self.can_import_card() {
            return;
        }
        let dialog = Dialog {
            card: self.tab().path.clone(),
            library: self.panes[1 - self.active].tab().path.clone(),
            event: String::new(),
            focus_event: true,
            preview: Phase::Ready,
        };
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::CardImport(Box::new(dialog)),
            focus,
            ctx,
        ));
    }

    pub(super) fn enqueue_card_import(&mut self, plan: Plan, ctx: &egui::Context) {
        let label = text!("Импорт с карты");
        let description = format!("{label} · {}", plan.target().display().escape_debug());
        self.enqueue_photo_task(ctx, label, description, true, move |progress| {
            plan.apply(progress)
        });
    }
}
