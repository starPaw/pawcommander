//! Startup discovery only reads private records. Reconnecting and reading
//! source or destination paths require a separate conscious user action.
use crate::{i18n::text, vfs::queue::Offer};
use eframe::egui;
use std::path::PathBuf;

const KEY: &str = "pawcommander.queue_opt_in.v1";

pub(crate) enum Action {
    Continue(Offer),
    Discard(Offer),
}

#[derive(Default)]
pub(crate) struct SavedQueue {
    pub(crate) enabled: bool,
    choice: Option<Choice>,
    pub(crate) request: Option<Action>,
}

struct Choice {
    path: PathBuf,
    discard: bool,
    acknowledged: bool,
}

impl super::Recovery {
    pub(crate) fn with_queue_settings(mut self, storage: Option<&dyn eframe::Storage>) -> Self {
        self.queue.enabled = storage
            .and_then(|storage| eframe::get_value(storage, KEY))
            .unwrap_or(false);
        self
    }
}

impl SavedQueue {
    pub(crate) fn save(&self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, KEY, &self.enabled);
    }
    pub(super) fn reset(&mut self) {
        self.choice = None;
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, offers: &mut Vec<Offer>, ready: bool) {
        ui.checkbox(
            &mut self.enabled,
            text!("Сохранять очередь копирования и переноса на этом Mac"),
        );
        ui.small(text!("Для новых передач сохраняются пути и версии. Проверка SFTP читает содержимое файлов. Пароли и ключи не сохраняются."));
        if offers.is_empty() {
            ui.separator();
            return;
        }
        ui.heading(text!("Не начатые объекты очереди"));
        ui.label(text!("Запускайте задания по одному. Уже начатые объекты исключены. Для прерванных файлов проверьте отдельный список восстановления."));
        let mut action = None;
        for (index, offer) in offers.iter().enumerate() {
            let selected = ui.push_id(offer.path(), |ui| self.show_offer(ui, offer, ready));
            if let Some(discard) = selected.inner {
                action = Some((index, discard));
            }
        }
        if let Some((index, discard)) = action {
            let offer = offers.remove(index);
            self.request = Some(if discard {
                Action::Discard(offer)
            } else {
                Action::Continue(offer)
            });
            self.choice = None;
        }
        ui.separator();
    }

    fn show_offer(&mut self, ui: &mut egui::Ui, offer: &Offer, ready: bool) -> Option<bool> {
        ui.separator();
        let operation = if offer.moving() {
            text!("Перенос из очереди")
        } else {
            text!("Копирование из очереди")
        };
        let hash = if offer.verify() { " · SHA-256" } else { "" };
        ui.strong(format!(
            "{operation}{hash} · {} {} · {} {}",
            text!("Осталось"),
            offer.count(),
            text!("Исключено"),
            offer.excluded()
        ));
        ui.add(
            egui::Label::new(format!("{} -> {}", offer.source(0), offer.target()))
                .wrap()
                .selectable(true),
        );

        if let Some(choice) = &mut self.choice
            && choice.path == offer.path()
        {
            if choice.discard {
                ui.label(text!("Удалить только эту запись очереди? Файлы в обеих папках останутся без изменений."));
            } else {
                choice.show_sources(ui, offer);
            }
            let mut cancel = false;
            let mut confirmed = None;
            ui.horizontal_wrapped(|ui| {
                cancel = ui.button(text!("Отмена")).clicked();
                let label = if choice.discard {
                    text!("Подтвердить удаление записи")
                } else {
                    text!("Проверить и продолжить задание")
                };
                let allowed = ready && (choice.discard || choice.acknowledged);
                if ui.add_enabled(allowed, egui::Button::new(label)).clicked() {
                    confirmed = Some(choice.discard);
                }
            });
            if cancel {
                self.choice = None;
                return None;
            }
            return confirmed;
        }
        ui.horizontal_wrapped(|ui| {
            for (discard, label) in [
                (false, text!("Рассмотреть задание")),
                (true, text!("Удалить запись очереди…")),
            ] {
                if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                    self.choice = Some(Choice {
                        path: offer.path().to_owned(),
                        discard,
                        acknowledged: false,
                    });
                }
            }
        });
        None
    }
}

impl Choice {
    fn show_sources(&mut self, ui: &mut egui::Ui, offer: &Offer) {
        egui::ScrollArea::vertical()
            .id_salt("saved_sources")
            .max_height(150.0)
            .show_rows(
                ui,
                ui.text_style_height(&egui::TextStyle::Body),
                offer.count(),
                |ui, range| {
                    for row in range {
                        let path = offer.source(row);
                        ui.add(egui::Label::new(&path).truncate())
                            .on_hover_text(&path);
                    }
                },
            );
        ui.label(text!("После проверки путей, подключения и версий начнётся передача. Перенос удаляет оригиналы после успешной передачи."));
        ui.checkbox(
            &mut self.acknowledged,
            text!("Я проверил источники и назначение"),
        );
    }
}
