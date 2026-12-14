mod fields;
mod view;

use super::{BatchRenamePreview, Location, Table, TransferError};
use crate::{
    fs_ops::LocalFileIdentity,
    i18n::text,
    operations::Cancellation,
    preview::ocr::{Mode, Problem, Reader},
};
use eframe::egui;
use fields::Fields;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{mpsc, Arc},
    thread,
};

const MAX_PAGES: usize = 3;

pub(super) fn local_pdf(item: &Location) -> bool {
    item.local()
        .and_then(Path::extension)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn identity(path: &Path) -> Result<LocalFileIdentity, Problem> {
    fs::symlink_metadata(path)
        .ok()
        .and_then(|m| LocalFileIdentity::from_metadata(&m))
        .ok_or(Problem::Read)
}

#[derive(Clone, Default)]
pub(in crate::app) struct Validation(BTreeMap<usize, LocalFileIdentity>);

impl Validation {
    // Validate the same version after the ordinary rename preview captures
    // its source identities. VFS will then recheck those before publication.
    pub(in crate::app) fn check(
        &self,
        plan: &BatchRenamePreview,
        stop: &Cancellation,
    ) -> Result<(), TransferError> {
        for (&index, &stamp) in &self.0 {
            stop.check()?;
            let row = plan.rows.get(index);
            // Restoring the original name opts out for this preview only.
            // Keep the stamp in case the suggested name is used again.
            if row.is_some_and(|row| row.problem.is_none() && !row.changes_name()) {
                continue;
            }
            if row
                .and_then(|row| row.source.local())
                .and_then(|path| identity(path).ok())
                != Some(stamp)
            {
                return Err(text!(
                    "Один из PDF изменился. Получите предложения заново или сбросьте имена."
                )
                .into());
            }
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, index: usize) {
        self.0.remove(&index);
    }
}

struct Suggestion {
    stamp: LocalFileIdentity,
    name: Option<String>,
    fields: Fields,
    pages: usize,
    total: usize,
    clipped: bool,
    optical: bool,
    limited_language: bool,
}
impl Suggestion {
    fn complete(&self) -> bool {
        self.name.is_some()
            && self.fields.complete()
            && !self.clipped
            && self.pages == self.total
            && !self.limited_language
    }
}

fn inspect(path: &Path, stop: &Cancellation) -> Result<Suggestion, Problem> {
    let stamp = identity(path)?;
    let mut reader = Reader::open(path, None, stop)?;
    let mut fields = Fields::default();
    let mut clipped = false;
    let mut optical = false;
    let pages = reader.pages.min(MAX_PAGES);
    for index in 0..pages {
        let page = reader.page(index, Mode::PreferEmbedded, stop)?;
        clipped |= page.clipped;
        optical |= !page.embedded;
        fields.add_page(index + 1, &page.text, !page.embedded);
    }
    if stop.is_requested() {
        return Err(Problem::Cancelled);
    }
    if identity(path) != Ok(stamp) {
        return Err(Problem::Changed);
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .ok_or(Problem::Invalid)?;
    let name = fields
        .name(extension)
        .filter(|candidate| path.file_name().and_then(|s| s.to_str()) != Some(candidate));
    Ok(Suggestion {
        stamp,
        name,
        fields,
        pages,
        total: reader.pages,
        clipped,
        optical,
        limited_language: optical && !(reader.russian && reader.english),
    })
}

struct Row {
    index: usize,
    result: Result<Suggestion, Problem>,
    use_name: bool,
}

enum Event {
    Row(Box<Row>),
    Done,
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

pub(super) struct Review {
    rows: Vec<Row>,
    total: usize,
    job: Option<Job>,
    failed: bool,
}

impl Review {
    pub(super) fn start(ctx: &egui::Context, sources: Arc<[Location]>) -> Self {
        let total = sources.iter().filter(|item| local_pdf(item)).count();
        let stop = Cancellation::default();
        let token = stop.clone();
        let (sender, events) = mpsc::channel();
        let ctx = ctx.clone();
        let work = thread::Builder::new()
            .name("pawcommander-pdf-names".into())
            .spawn(move || {
                for (index, file) in sources
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| local_pdf(item))
                {
                    if token.is_requested() {
                        return;
                    }
                    let Some(path) = file.local() else {
                        continue;
                    };
                    let result = inspect(path, &token);
                    let row = Row {
                        index,
                        result,
                        use_name: false,
                    };
                    if token.is_requested() || sender.send(Event::Row(Box::new(row))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
                let _ = sender.send(Event::Done);
                ctx.request_repaint();
            });
        Self {
            rows: Vec::new(),
            total,
            job: work.is_ok().then_some(Job { stop, events }),
            failed: work.is_err(),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else {
            return;
        };
        for _ in 0..32 {
            match job.events.try_recv() {
                Ok(Event::Row(row)) => self.rows.push(*row),
                Ok(Event::Done) => {
                    self.failed = self.rows.len() != self.total;
                    self.job = None;
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.failed = true;
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        ctx.request_repaint();
    }

    fn adopt(self, names: &mut [String], origins: &mut Validation) -> usize {
        if self.job.is_some() || self.failed {
            return 0;
        }
        let mut changed = 0;
        for row in self.rows {
            if row.use_name
                && let Ok(entry) = row.result
                && let Some(name) = entry.name
            {
                names[row.index] = name;
                origins.0.insert(row.index, entry.stamp);
                changed += 1;
            }
        }
        changed
    }
}

impl Table {
    pub(in crate::app) fn pdf_validation(&self) -> Validation {
        self.pdf_origins.clone()
    }

    pub(super) fn review_pdf_names(&mut self, ui: &mut egui::Ui, sources: &[Location]) {
        let Some(review) = &mut self.suggestions else {
            return;
        };
        match review.show(ui, sources, &self.names) {
            view::Action::Wait => {}
            view::Action::Cancel => self.suggestions = None,
            view::Action::Adopt => {
                let Some(review) = self.suggestions.take() else {
                    return;
                };
                let count = review.adopt(&mut self.names, &mut self.pdf_origins);
                self.generation = self.generation.wrapping_add(1);
                self.notice = Some(Ok(crate::tr_format!(
                    "PDF names copied into the table: {count}. Check the names before renaming.",
                    count = count
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn reverted_pdf_does_not_block_manual_renames_or_forget_its_original_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pdf");
        let other = dir.path().join("b.txt");
        fs::write(&path, b"first").unwrap();
        fs::write(&other, b"manual").unwrap();
        let mut validation = Validation::default();
        validation.0.insert(0, identity(&path).unwrap());
        fs::rename(&path, dir.path().join("old.pdf")).unwrap();
        fs::write(&path, b"second").unwrap();
        let sources = [Location::Local(path), Location::Local(other)];
        let stop = Cancellation::default();
        let preview = |name: &str| {
            let names = [name.to_owned(), "manual.txt".to_owned()];
            BatchRenamePreview::build_table(&sources, &names, &stop).unwrap()
        };
        assert!(validation.check(&preview("Invoice.pdf"), &stop).is_err());
        let reverted = preview("a.pdf");
        assert!(reverted.can_apply());
        assert_eq!(reverted.changes, 1);
        assert_eq!(reverted.rows[1].name.as_deref(), Some("manual.txt"));
        assert!(validation.check(&reverted, &stop).is_ok());
        assert!(validation.check(&preview("Invoice.pdf"), &stop).is_err());
        assert!(validation.check(&preview("custom.pdf"), &stop).is_err());
    }

    #[test]
    fn only_selected_rows_are_adopted_and_replacements_block_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input.pdf");
        fs::write(&path, b"synthetic").unwrap();
        let stamp = identity(&path).unwrap();
        let row = |index, use_name| Row {
            index,
            use_name,
            result: Ok(Suggestion {
                stamp,
                name: Some("Invoice.pdf".into()),
                fields: Fields::default(),
                pages: 1,
                total: 1,
                clipped: false,
                optical: false,
                limited_language: false,
            }),
        };
        let review = Review {
            rows: vec![row(0, true), row(1, false)],
            total: 2,
            job: None,
            failed: false,
        };
        let mut table = ["input.pdf".to_owned(), "manual.pdf".to_owned()];
        let mut validation = Validation::default();
        assert_eq!(review.adopt(&mut table, &mut validation), 1);
        assert_eq!(table, ["Invoice.pdf", "manual.pdf"]);
        let other = dir.path().join("other.pdf");
        fs::write(&other, b"other").unwrap();
        let sources = [Location::Local(path.clone()), Location::Local(other)];
        let stop = Cancellation::default();
        let plan = BatchRenamePreview::build_table(&sources, &table, &stop).unwrap();
        assert!(validation.check(&plan, &stop).is_ok());
        let old = dir.path().join("backup.pdf");
        fs::rename(&path, &old).unwrap();
        fs::write(&path, b"synthetic").unwrap();
        assert!(validation.check(&plan, &stop).is_err());
        let link = dir.path().join("link.pdf");
        symlink(old, &link).unwrap();
        assert_eq!(identity(&link), Err(Problem::Read));
        validation.remove(0);
        assert!(validation.check(&plan, &stop).is_ok());
    }
}
