use super::{csv, Table};
use crate::{i18n::text, operations::Cancellation, vfs::Location};
use eframe::egui;
use std::{
    path::Path,
    sync::{mpsc, Arc},
    thread,
};

type Edits = Vec<(usize, String)>;
pub(super) struct Work {
    cancel: Cancellation,
    result: mpsc::Receiver<Result<Edits, csv::Error>>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.cancel.request();
    }
}

impl Table {
    pub(super) fn start_import(&mut self, ctx: &egui::Context, sources: &Arc<[Location]>) {
        self.notice = None;
        let path = Path::new(&self.path);
        let path = if path.is_absolute() {
            path.to_owned()
        } else if let Some(parent) = sources
            .first()
            .and_then(Location::local)
            .and_then(Path::parent)
        {
            parent.join(path)
        } else {
            self.notice = Some(Err(
                text!("Для SFTP укажите полный локальный путь к CSV.").into()
            ));
            return;
        };
        let cancel = Cancellation::default();
        let worker = cancel.clone();
        let (sender, result) = mpsc::channel();
        let files = sources.clone();
        let ctx = ctx.clone();
        let header = self.header;
        match thread::Builder::new()
            .name("pawcommander-rename-csv".into())
            .spawn(move || {
                let names = files.iter().map(|file| file.path().file_name()?.to_str());
                let edits = csv::read(&path, names, header, || worker.is_requested());
                let _ = sender.send(edits);
                ctx.request_repaint();
            }) {
            Ok(_) => self.import = Some(Work { cancel, result }),
            Err(error) => self.notice = Some(Err(message(csv::Error::Io(error)))),
        }
    }

    pub(super) fn poll_import(&mut self) {
        if let Some(picker) = &self.picker
            && let Some(result) = picker.poll()
        {
            self.picker = None;
            match result {
                Ok(Some(file)) => match file.to_str() {
                    Some(path) => self.path = path.to_owned(),
                    None => {
                        self.notice = Some(Err(text!("Путь к выбранному файлу недоступен.").into()))
                    }
                },
                Ok(None) => {}
                Err(error) => self.notice = Some(Err(error)),
            }
        }
        let Some(work) = &self.import else {
            return;
        };
        let result = match work.result.try_recv() {
            Ok(result) => result.map_err(message),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(text!("Чтение CSV прервалось. Повторите импорт.").into())
            }
            Err(mpsc::TryRecvError::Empty) => return,
        };
        self.import = None;
        self.notice = Some(result.map(|edits| {
            let count = edits.len();
            for (index, name) in edits {
                self.names[index] = name;
                self.pdf_origins.remove(index);
            }
            self.generation = self.generation.wrapping_add(1);
            crate::tr_format!(
                "Imported pairs: {count}. Other rows were kept.",
                count = count
            )
        }));
    }
}

fn message(error: csv::Error) -> String {
    use csv::Error::*;
    match error{
        Io(reason)=>crate::tr_format!("Could not read the CSV file ({reason}).",reason=reason),
        NotRegular=>text!("Выберите обычный локальный CSV-файл без символической ссылки.").into(),
        Changed=>text!("Файл CSV изменился при чтении. Повторите импорт.").into(),
        Size=>text!("Размер CSV не должен превышать 4 МиБ.").into(),
        Encoding=>text!("Для импорта CSV нужны данные и имена файлов в UTF-8.").into(),
        Format(row)=>crate::tr_format!("CSV row {row} requires two nonempty single-line fields of up to 4096 bytes each. Check commas and quotes.",row=row),
        Unknown(row)=>crate::tr_format!("CSV row {row} does not match a selected name.",row=row),
        Ambiguous(row)=>crate::tr_format!("CSV row {row} matches more than one selected name.",row=row),
        Repeat(row)=>crate::tr_format!("CSV row {row} repeats a source name.",row=row),
        Empty=>text!("В CSV нет пар имён для импорта.").into(),
        Cancelled=>text!("Импорт CSV остановлен.").into(),
    }
}
