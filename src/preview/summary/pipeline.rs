use super::Cancellation;
use crate::preview::ocr;

pub(super) const CHUNK_BYTES: usize = 4800;
pub(super) const TEXT_LIMIT: usize = 256 * 1024;
const NOTE_BYTES: usize = 1050;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Issue {
    Missing,
    System,
    Device,
    Disabled,
    NotReady,
    Language,
    Context,
    Declined,
    Failed,
    Timeout,
    Unreadable,
    Changed,
    Decoding,
    Empty,
    Page(ocr::Problem),
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Progress {
    Reading {
        done: usize,
        total: usize,
    },
    Writing {
        round: usize,
        part: usize,
        total: usize,
    },
    Finishing,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Scope {
    Text {
        bytes: u64,
        total: u64,
    },
    Pdf {
        pages: usize,
        total: usize,
        optical: usize,
        blank: usize,
    },
}

pub(super) struct Input {
    pub(super) text: String,
    pub(super) scope: Scope,
    pub(super) clipped: bool,
    pub(super) limited_language: bool,
    pub(super) failure: Option<Issue>,
}

impl Input {
    pub(super) fn incomplete(&self) -> bool {
        let partial = match self.scope {
            Scope::Text { bytes, total } => bytes < total,
            Scope::Pdf {
                pages,
                total,
                blank,
                ..
            } => pages < total || blank > 0,
        };
        partial || self.clipped || self.limited_language || self.failure.is_some()
    }
}

pub(super) struct Report {
    pub(super) text: String,
    pub(super) scope: Scope,
    pub(super) incomplete: bool,
    pub(super) clipped: bool,
    pub(super) notes_shortened: bool,
    pub(super) limited_language: bool,
    pub(super) failure: Option<Issue>,
}

pub(super) trait Model {
    fn summarize(
        &mut self,
        source: &str,
        final_pass: bool,
        cancel: &Cancellation,
    ) -> Result<String, Issue>;
}

pub(super) fn check(cancel: &Cancellation) -> Result<(), Issue> {
    if cancel.is_requested() {
        Err(Issue::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) fn append(target: &mut String, text: &str) -> bool {
    let capacity = TEXT_LIMIT.saturating_sub(target.len());
    let take = text.floor_char_boundary(capacity.min(text.len()));
    target.push_str(&text[..take]);
    take < text.len()
}

// Prefer paragraph and word boundaries, but never let a single giant line
// exceed the on-device model request limit or split a UTF-8 code point.
fn chunks(mut input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    while input.len() > CHUNK_BYTES {
        let end = input.floor_char_boundary(CHUNK_BYTES);
        let half = input.floor_char_boundary(CHUNK_BYTES / 2);
        let tail = &input[half..end];
        let split = tail
            .rfind('\n')
            .or_else(|| tail.rfind(char::is_whitespace))
            .map_or(end, |offset| half + offset);
        let (part, rest) = input.split_at(split);
        parts.push(part);
        input = rest;
    }
    if !input.is_empty() {
        parts.push(input);
    }
    parts
}

fn readable(text: &str) -> String {
    text.chars()
        .filter(|ch| {
            (!ch.is_control() || matches!(ch, '\n' | '\t'))
                && !matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(super) fn execute<M: Model>(
    open: impl FnOnce(&Cancellation) -> Result<M, Issue>,
    read: impl FnOnce(&Cancellation) -> Result<Input, Issue>,
    stop: &Cancellation,
    update: impl Fn(Progress),
) -> Result<Report, Issue> {
    check(stop)?;
    // Refuse to read or OCR the file before model availability is known.
    let mut model = open(stop)?;
    check(stop)?;
    let source = read(stop)?;
    check(stop)?;
    let mut content = readable(&source.text);
    let mut shortened = false;
    let mut round = 0;
    while content.len() > CHUNK_BYTES {
        round += 1;
        let parts = chunks(&content);
        let mut notes = String::new();
        for (index, part) in parts.iter().enumerate() {
            check(stop)?;
            if part.trim().is_empty() {
                continue;
            }
            update(Progress::Writing {
                round,
                part: index + 1,
                total: parts.len(),
            });
            let mut note = readable(&model.summarize(part, false, stop)?);
            check(stop)?;
            if note.is_empty() {
                return Err(Issue::Failed);
            }
            if note.len() > NOTE_BYTES {
                note.truncate(note.floor_char_boundary(NOTE_BYTES));
                shortened = true;
            }
            notes.push_str(&note);
            notes.push_str("\n\n");
        }
        if notes.len() >= content.len() {
            return Err(Issue::Context);
        }
        content = notes;
    }
    check(stop)?;
    if content.trim().is_empty() {
        return Err(Issue::Empty);
    }
    update(Progress::Finishing);
    let text = readable(&model.summarize(&content, true, stop)?);
    check(stop)?;
    if text.is_empty() {
        return Err(Issue::Failed);
    }
    Ok(Report {
        text,
        scope: source.scope,
        incomplete: source.incomplete() || shortened,
        notes_shortened: shortened,
        clipped: source.clipped,
        limited_language: source.limited_language,
        failure: source.failure,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    struct Fake {
        calls: Rc<RefCell<Vec<(String, bool)>>>,
        stop_on_first: bool,
    }
    impl Model for Fake {
        fn summarize(
            &mut self,
            part: &str,
            final_pass: bool,
            stop: &Cancellation,
        ) -> Result<String, Issue> {
            assert!(part.len() <= CHUNK_BYTES);
            self.calls.borrow_mut().push((part.into(), final_pass));
            if self.stop_on_first {
                stop.request();
            }
            Ok(if final_pass {
                "synthetic result".into()
            } else {
                "note".into()
            })
        }
    }

    fn input(text: String) -> Input {
        let total = text.len() as u64;
        Input {
            text,
            scope: Scope::Text {
                bytes: total,
                total,
            },
            clipped: false,
            limited_language: false,
            failure: None,
        }
    }

    #[test]
    fn absence_is_reported_before_reading_any_source() {
        let result = execute::<Fake>(
            |_| Err(Issue::Disabled),
            |_| panic!("must not read the file"),
            &Cancellation::default(),
            |_| {},
        );
        assert!(matches!(result, Err(Issue::Disabled)));
    }

    #[test]
    fn long_multilingual_markdown_is_divided_without_skipping_source_text() {
        let document = "# Первая часть\n\n".to_owned() + &"žlutý text ".repeat(1200) + "\n## End";
        assert_eq!(chunks(&document).concat(), document);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let model = Fake {
            calls: calls.clone(),
            stop_on_first: false,
        };
        let report = execute(
            |_| Ok(model),
            |_| Ok(input(document.clone())),
            &Cancellation::default(),
            |_| {},
        )
        .unwrap();
        let log = calls.borrow();
        assert!(log.len() > 2 && log.last().unwrap().1);
        assert!(log
            .iter()
            .take(log.len() - 1)
            .all(|(_, final_pass)| !*final_pass));
        assert_eq!(
            log[..log.len() - 1]
                .iter()
                .map(|(part, _)| part.as_str())
                .collect::<String>(),
            document
        );
        assert!(!report.incomplete);
        assert_eq!(report.text, "synthetic result");
    }

    #[test]
    fn stopping_after_the_first_part_skips_all_later_calls() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let result = execute(
            |_| {
                Ok(Fake {
                    calls: calls.clone(),
                    stop_on_first: true,
                })
            },
            |_| Ok(input("あ".repeat(9000))),
            &Cancellation::default(),
            |_| {},
        );
        assert!(matches!(result, Err(Issue::Cancelled)));
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn failed_pdf_tail_and_truncation_are_not_hidden() {
        let mut source = input("One scanned page".to_owned());
        source.scope = Scope::Pdf {
            pages: 1,
            total: 4,
            optical: 1,
            blank: 0,
        };
        source.failure = Some(Issue::Page(ocr::Problem::Render));
        let report = execute(
            |_| {
                Ok(Fake {
                    calls: Rc::default(),
                    stop_on_first: false,
                })
            },
            |_| Ok(source),
            &Cancellation::default(),
            |_| {},
        )
        .unwrap();
        assert!(report.incomplete);
        assert_eq!(report.failure, Some(Issue::Page(ocr::Problem::Render)));
        let mut cut = "a".repeat(TEXT_LIMIT - 1);
        assert!(append(&mut cut, "Ж"));
        assert_eq!(cut.len(), TEXT_LIMIT - 1);
    }
}
