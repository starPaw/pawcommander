use super::{check, Cancellation, Fingerprint, Mode, Problem, Reader};
use crate::{i18n::text, name_match};
use eframe::egui;
use std::{path::Path, sync::mpsc, thread};

const QUERY_CHARS: usize = 160;

#[derive(Default)]
pub(in crate::preview) struct Panel {
    open: bool,
    focus: bool,
    field: Option<egui::Id>,
    draft: String,
    job: Option<Job>,
    result: Results,
}

struct Job {
    stop: Cancellation,
    events: mpsc::Receiver<Event>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.request();
    }
}

#[derive(Default)]
struct Results {
    pages: usize,
    scanned: usize,
    clipped: usize,
    hits: Vec<(usize, String)>,
    current: usize,
    only_english: bool,
    problem: Option<Problem>,
    finished: bool,
}

enum Event {
    Opened {
        pages: usize,
        only_english: bool,
    },
    Page {
        index: usize,
        snippet: Option<String>,
        clipped: bool,
    },
    Finished(Result<(), Problem>),
}

fn compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn snippet(text: &str, needle: &str) -> Option<String> {
    if needle.is_empty() {
        return None;
    }
    let content = compact(text);
    let normalized = name_match::normalize(&content);
    let found = normalized.find(needle)?;
    let start = normalized[..found].chars().count().saturating_sub(30);
    let mut result = String::new();
    if start != 0 {
        result.push('…');
    }
    let mut chars = content.chars().skip(start);
    result.extend(chars.by_ref().take(needle.chars().count() + 75));
    if chars.next().is_some() {
        result.push('…');
    }
    Some(result)
}

fn scan(
    path: &Path,
    expected: Fingerprint,
    query: &str,
    cancel: &Cancellation,
    emit: impl Fn(Event) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let needle = compact(query);
    let needle = name_match::normalize(&needle);
    if needle.is_empty() {
        return Err(Problem::Invalid);
    }
    let mut reader = Reader::open(path, Some(expected), cancel)?;
    let needs_russian = needle
        .chars()
        .any(|c| ('\u{0400}'..='\u{04ff}').contains(&c));
    if !reader.english || needs_russian && !reader.russian {
        return Err(Problem::Language);
    }
    emit(Event::Opened {
        pages: reader.pages,
        only_english: !reader.russian,
    })?;
    for index in 0..reader.pages {
        let page = reader.page(index, Mode::Optical, cancel)?;
        if page.embedded {
            return Err(Problem::Helper);
        }
        check(cancel)?;
        emit(Event::Page {
            index,
            snippet: snippet(&page.text, &needle),
            clipped: page.clipped,
        })?;
    }
    Ok(())
}

impl Results {
    fn jump(&mut self, previous: bool) -> Option<usize> {
        let count = self.hits.len();
        if count == 0 {
            return None;
        }
        self.current = if previous {
            (self.current + count - 1) % count
        } else {
            (self.current + 1) % count
        };
        Some(self.hits[self.current].0)
    }

    fn accept(&mut self, event: Event) -> Option<usize> {
        match event {
            Event::Opened {
                pages,
                only_english,
            } => {
                self.pages = pages;
                self.only_english = only_english;
            }
            Event::Page {
                index,
                snippet,
                clipped,
            } => {
                self.scanned = index + 1;
                self.clipped += usize::from(clipped);
                if let Some(value) = snippet {
                    self.hits.push((index, value));
                    if self.hits.len() == 1 {
                        return Some(index);
                    }
                }
            }
            Event::Finished(result) => {
                self.finished = true;
                self.problem = result.err();
            }
        }
        None
    }

    fn complete(&self) -> bool {
        self.finished
            && self.problem.is_none()
            && self.clipped == 0
            && self.scanned == self.pages
            && self.pages != 0
    }

    fn show(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        let mut go = None;
        if self.pages > 0 {
            ui.label(crate::tr_format!(
                "OCR pages: {done}/{pages} · matching pages: {hits}",
                done = self.scanned,
                pages = self.pages,
                hits = self.hits.len()
            ));
        }
        if self.only_english {
            ui.label(text!(
                "На этом Mac доступно распознавание только на английском."
            ));
        }
        if let Some(problem) = self.problem {
            ui.colored_label(ui.visuals().warn_fg_color, problem.label());
        }
        if self.clipped != 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                crate::tr_format!(
                    "Incomplete OCR text on {pages} pages.",
                    pages = self.clipped
                ),
            );
        }
        if self.complete() && self.hits.is_empty() {
            ui.label(text!("В распознанном тексте совпадений нет."));
        }
        if !self.hits.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if self.hits.len() > 1 {
                    if ui.button(text!("Назад по OCR")).clicked() {
                        go = self.jump(true);
                    }
                    if ui.button(text!("Далее по OCR")).clicked() {
                        go = self.jump(false);
                    }
                }
                let (index, excerpt) = &self.hits[self.current];
                if self.pages > 1
                    && ui
                        .button(crate::tr_format!("Open page {page}", page = index + 1))
                        .clicked()
                {
                    go = Some(*index);
                }
                ui.add(egui::Label::new(excerpt).truncate())
                    .on_hover_text(excerpt);
            });
        }
        go
    }
}

impl Panel {
    pub(in crate::preview) fn open(&self) -> bool {
        self.open
    }

    pub(in crate::preview) fn open_button(&mut self, ui: &mut egui::Ui) {
        if !self.open && ui.button(text!("Искать на сканах (OCR)")).clicked() {
            self.open = true;
            self.focus = true;
        }
    }

    pub(in crate::preview) fn text_input(&self, ctx: &egui::Context) -> bool {
        self.field
            .is_some_and(|id| crate::preview::editor_focused(ctx, id))
    }

    fn start(&mut self, ctx: &egui::Context, path: &Path, expected: Fingerprint) {
        self.result = Results::default();
        let (sender, events) = mpsc::channel();
        let stop = Cancellation::default();
        let cancel = stop.clone();
        let path = path.to_owned();
        let query = self.draft.clone();
        let context = ctx.clone();
        let viewport = ctx.viewport_id();
        let task = thread::Builder::new()
            .name("pawcommander-ocr".into())
            .spawn(move || {
                let emit = |event| {
                    sender.send(event).map_err(|_| Problem::Cancelled)?;
                    context.request_repaint_of(viewport);
                    Ok(())
                };
                let status = scan(&path, expected, &query, &cancel, emit);
                let _ = emit(Event::Finished(status));
            });
        if task.is_ok() {
            self.job = Some(Job { stop, events });
        } else {
            self.result.accept(Event::Finished(Err(Problem::Helper)));
        }
    }

    fn poll(&mut self, ui: &egui::Ui) -> Option<usize> {
        let job = self.job.as_ref()?;
        let mut target = None;
        for _ in 0..32 {
            let event = match job.events.try_recv() {
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => return target,
                Err(mpsc::TryRecvError::Disconnected) => Event::Finished(Err(Problem::Helper)),
            };
            target = self.result.accept(event).or(target);
            if self.result.finished {
                self.job = None;
                return target;
            }
        }
        ui.ctx().request_repaint();
        target
    }

    pub(in crate::preview) fn show(
        &mut self,
        ui: &mut egui::Ui,
        path: &Path,
        expected: Fingerprint,
    ) -> Option<usize> {
        if !self.open {
            return None;
        }
        let mut go = self.poll(ui);
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(text!("Локальный OCR"));
            let id = egui::Id::unique("quick-look-ocr-query");
            let was_focused = ui.memory(|memory| memory.has_focus(id));
            let edit = ui
                .add_enabled(
                    self.job.is_none(),
                    egui::TextEdit::singleline(&mut self.draft)
                        .id(id)
                        .desired_width(200.0)
                        .hint_text(text!("Фраза на снимке или скане"))
                        .char_limit(QUERY_CHARS),
                )
                .labelled_by(label.id);
            self.field = Some(edit.id);
            if self.focus {
                edit.request_focus();
                self.focus = false;
            }
            if edit.changed() {
                self.result = Results::default();
            }
            if self.job.is_some() {
                ui.spinner();
                if ui.button(text!("Остановить")).clicked() {
                    self.job = None;
                    self.result.accept(Event::Finished(Err(Problem::Cancelled)));
                    go = None;
                }
            } else {
                let enabled = !self.draft.trim().is_empty();
                // A field may still report lost_focus on the next pass, when
                // Enter already belongs to the underlying list.
                let enter = was_focused
                    && edit.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(enabled, egui::Button::new(text!("Найти через OCR")))
                    .clicked()
                    || enabled && enter
                {
                    self.start(ui.ctx(), path, expected);
                }
            }
            close = ui.button(text!("Закрыть OCR")).clicked();
        });
        if close {
            *self = Self::default();
            return None;
        }
        self.result.show(ui).or(go)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt as _;

    #[test]
    fn query_keeps_focus_when_the_open_button_disappears() {
        let ctx = egui::Context::default();
        let mut panel = Panel {
            open: true,
            focus: true,
            ..Default::default()
        };
        let mut previous = None;
        for opening in [true, false] {
            let input = egui::RawInput {
                events: if opening {
                    vec![]
                } else {
                    vec![egui::Event::Text("доставка завтра".into())]
                },
                ..Default::default()
            };
            let _ = ctx.run_test_ui(input, |ui| {
                if opening {
                    // This widget is present on the same frame as the click.
                    let _ = ui.button("OCR");
                }
                panel.show(ui, Path::new("/sample.pdf"), Fingerprint::default());
            });
            assert!(panel.text_input(&ctx));
            if opening {
                previous = panel.field;
            } else {
                assert_eq!(previous, panel.field);
            }
        }
        assert_eq!(panel.draft, "доставка завтра");
    }

    #[test]
    fn enter_after_leaving_the_query_does_not_start_ocr() {
        let ctx = egui::Context::default();
        let mut panel = Panel {
            open: true,
            focus: true,
            draft: "receipt".into(),
            ..Default::default()
        };
        let mut draw = |events| {
            let _ = ctx.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    panel.show(ui, Path::new("/sample.pdf"), Fingerprint::default());
                },
            );
        };
        draw(vec![]);
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![key(egui::Key::Escape)]);
        draw(vec![key(egui::Key::Enter)]);
        assert!(panel.job.is_none());
    }

    #[test]
    fn russian_and_english_phrases_match_across_line_breaks_and_unicode_forms() {
        assert_eq!(
            snippet("  ДоСТАВКА\n   завтра  ", "доставка завтра").as_deref(),
            Some("ДоСТАВКА завтра")
        );
        assert!(snippet("Silver\tmountain", "silver mountain").is_some());
        assert!(snippet("и\u{306}од", "йод").is_some());
        assert!(snippet("nothing", "missing").is_none());
        assert!(snippet("nothing", "").is_none());
    }
    #[test]
    fn first_match_jumps_once_and_navigation_wraps_only_matching_pages() {
        let mut result = Results::default();
        result.accept(Event::Opened {
            pages: 4,
            only_english: false,
        });
        assert_eq!(result.jump(false), None);
        for index in 0..4 {
            let target = result.accept(Event::Page {
                index,
                snippet: (index % 2 == 1).then_some("hit".into()),
                clipped: false,
            });
            assert_eq!(target, (index == 1).then_some(1));
        }
        result.accept(Event::Finished(Ok(())));
        assert!(result.complete());
        assert_eq!(result.jump(false), Some(3));
        assert_eq!(result.jump(false), Some(1));
        assert_eq!(result.jump(true), Some(3));
    }
    #[test]
    fn partial_cancelled_or_failed_scans_never_become_definitive_negatives() {
        for problem in [None, Some(Problem::Cancelled), Some(Problem::Recognition)] {
            let mut result = Results::default();
            result.accept(Event::Opened {
                pages: 1,
                only_english: false,
            });
            result.accept(Event::Page {
                index: 0,
                snippet: None,
                clipped: problem.is_none(),
            });
            result.accept(Event::Finished(problem.map_or(Ok(()), Err)));
            assert!(!result.complete());
        }
    }
}
