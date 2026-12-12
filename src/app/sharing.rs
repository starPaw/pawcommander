use super::{comparison::Phase, PawCommander};
use crate::{i18n::text, vfs::Location};
use eframe::egui;
use files::Outcome;
use std::{path::PathBuf, time::Duration};

mod files;
mod native;

enum Step {
    Checking(Phase<native::Items>),
    Choosing(native::Menu),
}

struct Origin {
    pane: usize,
    tab: u64,
    folder: Location,
    selected: Vec<Location>,
    focus: Option<egui::Id>,
}

pub(super) struct Sharing {
    origin: Origin,
    step: Step,
}

impl Origin {
    fn current(&self, app: &PawCommander) -> bool {
        self.matches(app.active, app.tab().id, &app.tab().path, &app.selected())
    }

    fn matches(&self, pane: usize, tab: u64, folder: &Location, selected: &[Location]) -> bool {
        self.pane == pane && self.tab == tab && &self.folder == folder && self.selected == selected
    }
}

impl PawCommander {
    pub(super) fn begin_share(&mut self, ctx: &egui::Context) {
        if self.conflict_open() || self.sharing.is_some() {
            return;
        }
        let selected = self.selected();
        let paths: Option<Vec<PathBuf>> = selected
            .iter()
            .map(|item| item.local().map(ToOwned::to_owned))
            .collect();
        let (Some(folder), Some(paths)) = (
            self.tab().path.local(),
            paths.filter(|items| !items.is_empty()),
        ) else {
            self.notice = Some((
                text!("Выберите локальные файлы или папки для отправки.").to_owned(),
                true,
            ));
            return;
        };
        let folder = folder.to_owned();
        let step = Step::Checking(Phase::start(ctx, move |progress| {
            native::prepare(&folder, &paths, &progress.cancellation())
        }));
        self.sharing = Some(Sharing {
            origin: Origin {
                pane: self.active,
                tab: self.tab().id,
                folder: self.tab().path.clone(),
                focus: self
                    .tab()
                    .focused_cursor(ctx)
                    .or_else(|| selected.first().map(|item| self.tab().entry_id(item))),
                selected,
            },
            step,
        });
        self.notice = Some((
            text!("Проверка выделения для отправки… Нажмите Esc для отмены.").to_owned(),
            false,
        ));
        ctx.request_repaint();
    }

    pub(super) fn poll_share(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(mut flow) = self.sharing.take() else {
            return;
        };
        let blocked = self.keyboard_blocked(ctx)
            || self.native_drag.active()
            || ctx.input(|i| i.viewport().close_requested());
        let outcome = match &mut flow.step {
            Step::Checking(phase) => {
                phase.poll();
                let cancelled = blocked
                    || ctx.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    });
                match phase {
                    _ if cancelled => Outcome::Cancelled,
                    Phase::Ready | Phase::Running(_) => {
                        self.sharing = Some(flow);
                        return;
                    }
                    Phase::Stopped => Outcome::Cancelled,
                    Phase::Failed(error) => {
                        self.notice = Some((error.message(text!("Поделиться или AirDrop")), true));
                        return;
                    }
                    Phase::Finished(_)
                        if !flow.origin.current(self) || !ctx.input(|i| i.focused) =>
                    {
                        Outcome::Cancelled
                    }
                    Phase::Finished(items) => match native::Menu::open(frame, items) {
                        Ok(menu) => {
                            flow.step = Step::Choosing(menu);
                            self.notice = None;
                            Outcome::Pending
                        }
                        Err(result) => result,
                    },
                }
            }
            Step::Choosing(menu) => menu.poll(),
        };
        if outcome == Outcome::Pending {
            self.sharing = Some(flow);
            ctx.request_repaint_after(Duration::from_millis(240));
            return;
        }
        let (message, error) = match outcome {
            Outcome::Cancelled => (text!("Отправка отменена."), false),
            Outcome::Completed => (text!("Служба macOS завершила работу с выделением."), false),
            Outcome::Unavailable => (text!("Служба отправки недоступна для этого выделения."), true),
            Outcome::Failed => (
                text!("Служба macOS сообщила об ошибке. Проверьте соединение и доступность получателя."),
                true,
            ),
            Outcome::Pending => unreachable!(),
        };
        self.notice = Some((message.to_owned(), error));
        if !blocked
            && !ctx.egui_wants_keyboard_input()
            && flow.origin.current(self)
            && let Some(id) = flow.origin.focus
            && self.tab().rendered_rows.contains_key(&id)
            && ctx.memory(|memory| memory.focused().is_none_or(|current| current == id))
        {
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_original_tab_and_visible_selection_can_present_the_picker() {
        let folder = Location::Local("/input".into());
        let item = Location::Local("/input/file".into());
        let another = Location::Local("/input/other".into());
        let origin = Origin {
            pane: 1,
            tab: 9,
            folder: folder.clone(),
            selected: vec![item.clone()],
            focus: None,
        };
        let files = std::slice::from_ref(&item);
        assert!(origin.matches(1, 9, &folder, files));
        assert!(!origin.matches(0, 9, &folder, files));
        assert!(!origin.matches(1, 10, &folder, files));
        assert!(!origin.matches(1, 9, &another, files));
        assert!(!origin.matches(1, 9, &folder, &[]));
        assert!(!origin.matches(1, 9, &folder, &[another]));
    }
}
