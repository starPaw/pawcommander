//! Local PDF builder. Reopen through a pinned directory, check each revision
//! again before saving and publish only verified bytes with an exclusive rename.
mod storage;
mod worker;

use super::helper::{self, read_message, read_size, write_blob, write_message, Process};
use crate::{i18n::text, operations::Cancellation};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use storage::{Folder, Revision};
pub(crate) use worker::run;
pub(crate) const WORKER_ARG: &str = "--paw-pdf-builder";
pub(crate) const MAX_FILES: usize = 32;
const MAX_PAGES: usize = 200;
const INPUT_LIMIT: usize = 64 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 96 * 1024 * 1024;
pub(crate) const DIMENSIONS: [usize; 2] = [104, 136];
const THUMB: usize = DIMENSIONS[0] * DIMENSIONS[1] * 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Problem {
    Local,
    Invalid,
    Protected,
    Redactions,
    Unconfirmed,
    TooLarge,
    Verify,
    Helper,
    Changed,
    Read,
    Name,
    Sequence,
    Exists,
    Write,
    Cleanup,
    Timeout,
    Cancelled,
}
impl Problem {
    pub(crate) fn label(self) -> &'static str {
        match self{
            Self::Local=>text!("Выберите обычные файлы в одной локальной папке. Ссылки не поддерживаются."),
            Self::Invalid=>text!("Не удалось открыть файл. Выберите PDF или однокадровые PNG, JPEG, HEIC или TIFF."),
            Self::Protected=>text!("Зашифрованные PDF и файлы с ограничениями копирования или печати не поддерживаются."),
            Self::Redactions=>text!("В PDF есть пометки для удаления конфиденциальных данных. Сначала примените их в редакторе PDF."),
            Self::Unconfirmed=>text!("После сохранения не удалось подтвердить PDF или неизменность источников. Проверьте файлы в папке назначения."),
            Self::TooLarge=>text!("Допускается до 32 файлов, 200 страниц, 64 МиБ исходных данных, 32 Мп на фото и 96 МиБ на результат."),
            Self::Verify=>text!("Проверка страниц или записанных данных не пройдена. PDF не опубликован."),
            Self::Helper=>text!("Системный обработчик PDF недоступен."),
            Self::Changed=>text!("Папка или исходный файл изменились. Откройте конструктор PDF заново."),
            Self::Read=>text!("Не удалось прочитать исходный файл PDF или изображение."),
            Self::Name=>text!("Введите одно имя файла с расширением .pdf."),
            Self::Sequence=>text!("Проверьте номера. Используйте номера строк из списка без повторов, например 4, 2-3, 1."),
            Self::Exists=>text!("Такое имя уже занято. Выберите другое имя для PDF."),
            Self::Write=>text!("Не удалось сохранить отдельный PDF в этой папке."),
            Self::Cleanup=>text!("PDF не опубликован. Проверьте временные файлы в папке назначения."),
            Self::Timeout=>text!("Время обработки PDF истекло. Попробуйте выбрать меньше файлов."),
            Self::Cancelled=>text!("Создание PDF остановлено."),
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Request {
    Add { pdf: bool, thumbs: bool },
    Export(Vec<usize>),
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Pages(usize),
    Data,
    Error(Problem),
}

#[derive(Clone)]
struct Source {
    path: PathBuf,
    revision: Revision,
    count: usize,
}
#[derive(Clone)]
pub(crate) struct Plan {
    folder: Folder,
    sources: Vec<Source>,
}
pub(crate) struct Page {
    pub(crate) file: usize,
    pub(crate) number: usize,
    pub(crate) pixels: Vec<u8>,
}
pub(crate) struct Saved {
    pub(crate) path: PathBuf,
    pub(crate) cleanup_warning: bool,
    pub(crate) pages: usize,
}

pub(crate) fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["pdf", "png", "jpg", "jpeg", "heic", "heif", "tif", "tiff"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        })
}
pub(crate) fn valid_name(name: &str) -> bool {
    crate::fs_ops::validate_name(name).is_ok()
        && name.len() <= 255
        && name == name.trim()
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch,':'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

fn validate(order: &[usize], pages: usize) -> Result<(), Problem> {
    let mut seen = [false; MAX_PAGES];
    if order.is_empty() || pages > MAX_PAGES || order.len() > pages {
        return Err(Problem::Invalid);
    }
    for &index in order {
        if index >= pages || seen[index] {
            return Err(Problem::Invalid);
        }
        seen[index] = true;
    }
    Ok(())
}

/// One-based row numbers in the current order. Bounds are checked before
/// expanding ranges, including descending ones.
pub(crate) fn sequence(input: &str, total: usize) -> Result<Vec<usize>, Problem> {
    let number = |raw: &str| {
        raw.trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=total).contains(n))
            .map(|n| n - 1)
            .ok_or(Problem::Sequence)
    };
    if input.len() > 2048 || !(1..=MAX_PAGES).contains(&total) {
        return Err(Problem::Sequence);
    }
    let mut order = Vec::new();
    for token in input.split(',') {
        let (first, last) = token.split_once('-').unwrap_or((token, token));
        let (first, last) = (number(first)?, number(last)?);
        if first <= last {
            order.extend(first..=last);
        } else {
            order.extend((last..=first).rev());
        }
        if order.len() > total {
            return Err(Problem::Sequence);
        }
    }
    validate(&order, total).map_err(|_| Problem::Sequence)?;
    Ok(order)
}

fn check(stop: &Cancellation) -> Result<(), Problem> {
    if stop.is_requested() {
        Err(Problem::Cancelled)
    } else {
        Ok(())
    }
}

struct Client(Process);
impl Client {
    fn start(stop: &Cancellation) -> Result<Self, Problem> {
        check(stop)?;
        Process::launch(WORKER_ARG)
            .map(Self)
            .map_err(|_| Problem::Helper)
    }
    fn exchange<T>(
        &mut self,
        stop: &Cancellation,
        action: impl FnOnce(&mut dyn Write, &mut dyn Read) -> io::Result<Result<T, Problem>>,
    ) -> Result<T, Problem> {
        check(stop)?;
        let (mut output, mut input) = self.0.pipes(Duration::from_secs(120), stop);
        let result = action(&mut output, &mut input);
        check(stop)?;
        result.map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                Problem::Timeout
            } else {
                Problem::Helper
            }
        })?
    }
    fn add(
        &mut self,
        bytes: &[u8],
        path: &Path,
        remaining: usize,
        thumbs: bool,
        stop: &Cancellation,
    ) -> Result<(usize, Vec<Vec<u8>>), Problem> {
        let pdf = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
        self.exchange(stop, |mut output, mut input| {
            write_message(&mut output, &Request::Add { pdf, thumbs })?;
            write_blob(&mut output, bytes)?;
            output.flush()?;
            let count = match read_message(&mut input)? {
                Reply::Pages(count) if (1..=remaining).contains(&count) => count,
                Reply::Error(error) => return Ok(Err(error)),
                _ => return Ok(Err(Problem::Invalid)),
            };
            let mut previews = Vec::new();
            if thumbs {
                for _ in 0..count {
                    match receive(input, THUMB, THUMB)? {
                        Ok(data) => previews.push(data),
                        Err(error) => return Ok(Err(error)),
                    }
                }
            }
            Ok(Ok((count, previews)))
        })
    }
    fn export(&mut self, order: Vec<usize>, stop: &Cancellation) -> Result<Vec<u8>, Problem> {
        self.exchange(stop, |mut output, input| {
            write_message(&mut output, &Request::Export(order))?;
            output.flush()?;
            receive(input, 1, OUTPUT_LIMIT)
        })
    }
}

fn receive(
    mut input: &mut dyn Read,
    min: usize,
    max: usize,
) -> io::Result<Result<Vec<u8>, Problem>> {
    match read_message(&mut input)? {
        Reply::Error(error) => return Ok(Err(error)),
        Reply::Data => {}
        _ => return Ok(Err(Problem::Helper)),
    }
    let size = read_size(&mut input)?;
    if !(min..=max).contains(&size) {
        return Ok(Err(Problem::Verify));
    }
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    Ok(Ok(data))
}

pub(crate) fn inspect(
    folder: &Path,
    paths: &[PathBuf],
    stop: &Cancellation,
    mut progress: impl FnMut(usize),
) -> Result<(Plan, Vec<Page>), Problem> {
    check(stop)?;
    if paths.is_empty() || paths.iter().any(|path| path.parent() != Some(folder)) {
        return Err(Problem::Local);
    }
    if paths.len() > MAX_FILES {
        return Err(Problem::TooLarge);
    }
    if !paths.iter().all(|path| supported(path)) {
        return Err(Problem::Invalid);
    }
    let folder = Folder::capture(folder)?;
    let dir = folder.reopen()?;
    let mut client = Client::start(stop)?;
    let (mut sources, mut pages) = (Vec::new(), Vec::new());
    let mut remaining = INPUT_LIMIT;
    for (file, path) in paths.iter().enumerate() {
        progress(file);
        let (revision, bytes) = Revision::read(&dir, path, remaining, stop)?;
        remaining -= bytes.len();
        let (count, previews) = client.add(&bytes, path, MAX_PAGES - pages.len(), true, stop)?;
        for (i, pixels) in previews.into_iter().enumerate() {
            pages.push(Page {
                file,
                number: i + 1,
                pixels,
            });
        }
        sources.push(Source {
            path: path.clone(),
            revision,
            count,
        });
    }
    folder.check(&sources, stop)?;
    Ok((Plan { folder, sources }, pages))
}

impl Plan {
    pub(crate) fn save(
        &self,
        order: Vec<usize>,
        name: &str,
        stop: &Cancellation,
        mut progress: impl FnMut(usize),
    ) -> Result<Saved, Problem> {
        check(stop)?;
        let pages = order.len();
        validate(&order, self.sources.iter().map(|file| file.count).sum())?;
        if !valid_name(name) {
            return Err(Problem::Name);
        }
        let dir = self.folder.reopen()?;
        storage::available(&dir, name)?;
        let mut client = Client::start(stop)?;
        let mut remaining = INPUT_LIMIT;
        for (index, file) in self.sources.iter().enumerate() {
            progress(index);
            let (current, bytes) = Revision::read(&dir, &file.path, remaining, stop)?;
            if current != file.revision {
                return Err(Problem::Changed);
            }
            remaining -= bytes.len();
            let (count, _) = client.add(&bytes, &file.path, file.count, false, stop)?;
            if count != file.count {
                return Err(Problem::Changed);
            }
        }
        progress(self.sources.len());
        let bytes = client.export(order, stop)?;
        drop(client);
        progress(self.sources.len() + 1);
        self.publish(&dir, name, pages, &bytes, stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_name_must_be_a_single_pdf_component() {
        for name in [
            "",
            "../out.pdf",
            "/out.pdf",
            "a\\out.pdf",
            "..",
            "a.jpg",
            "x.pdf ",
            "a\nb.pdf",
            ".pdf",
        ] {
            assert!(!valid_name(name), "{name:?}");
        }
        assert!(valid_name("Отчёт 2.PDF"));
        assert!(supported(Path::new("one.JpEg")));
        assert!(!supported(Path::new("unknown.zip")));
    }
    #[test]
    fn selections_keep_their_order_and_exclude_missing_or_repeated_pages() {
        assert_eq!(validate(&[3, 1, 0], 4), Ok(()));
        assert_eq!(validate(&[0], 1), Ok(()));
        for order in [vec![], vec![3, 3], vec![usize::MAX], vec![4, 1]] {
            assert_eq!(validate(&order, 4), Err(Problem::Invalid));
        }
    }
    #[test]
    fn accepts_sparse_reversed_ranges_without_duplicates_or_overflow() {
        assert_eq!(sequence("4, 2-3, 1", 5), Ok(vec![3, 1, 2, 0]));
        assert_eq!(sequence("5-3,1", 5), Ok(vec![4, 3, 2, 0]));
        for bad in [
            "",
            "0",
            "2,2",
            "1-,3",
            "5-6",
            "1-3,3",
            "1-9999999999999999999999",
        ] {
            assert_eq!(sequence(bad, 5), Err(Problem::Sequence));
        }
    }
    #[test]
    fn cancellation_and_bad_requests_require_no_helper() {
        let folder = Path::new("/synthetic");
        let stop = Cancellation::default();
        for (paths, reason) in [
            (vec![folder.join("bad.txt")], Problem::Invalid),
            (vec![PathBuf::from("/other/source.pdf")], Problem::Local),
            (
                vec![folder.join("large.pdf"); MAX_FILES + 1],
                Problem::TooLarge,
            ),
        ] {
            assert!(matches!(inspect(folder,&paths,&stop,|_|{}),Err(e) if e==reason));
        }
        stop.request();
        assert!(matches!(
            inspect(folder, &[folder.join("a.pdf")], &stop, |_| {}),
            Err(Problem::Cancelled)
        ));
    }
}
