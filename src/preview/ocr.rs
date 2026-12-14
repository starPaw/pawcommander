//! Shared, local page-text reader. PDFKit, ImageIO and Vision run in a
//! dedicated child, separate from the live Quick Look raster process.
use super::{
    helper::{read_message, read_size, write_blob, write_message, Process},
    source::Target,
    Fingerprint,
};
use crate::{fs_ops::LocalFileIdentity, i18n::text, operations::Cancellation, vfs::Location};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    time::Duration,
};

mod panel;
mod worker;
pub(super) use panel::Panel;
pub(crate) use worker::run;
pub(crate) const WORKER_ARG: &str = "--paw-page-text-worker";
const FILE_LIMIT: usize = 64 * 1024 * 1024;
const PAGE_LIMIT: usize = 10_000;
const PAGE_BYTES: usize = 64 * 1024;
const PAGE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Mode {
    Optical,
    PreferEmbedded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Problem {
    Invalid,
    Protected,
    Redaction,
    Language,
    Render,
    Recognition,
    TooLarge,
    Changed,
    Read,
    NotLocal,
    Timeout,
    Helper,
    Cancelled,
}

impl Problem {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Invalid => text!("Не удалось прочитать документ для OCR."),
            Self::Protected => text!("PDF закрыт паролем или запрещает копирование текста."),
            Self::Redaction => text!("Страница содержит пометки для удаления данных. Сначала примените их в редакторе PDF."),
            Self::Language => text!("Vision на этом Mac не поддерживает запрошенный язык."),
            Self::Render => text!("Не удалось получить изображение страницы для OCR."),
            Self::Recognition => text!("Vision не смог распознать страницу."),
            Self::TooLarge => text!("Предел OCR — 64 МиБ и 10 000 страниц."),
            Self::Changed => text!("Документ изменился. Откройте его заново."),
            Self::Read => text!("Не удалось прочитать локальный файл для OCR."),
            Self::NotLocal => text!("Для распознавания откройте копию файла на локальном диске."),
            Self::Timeout => text!("Время распознавания страницы истекло."),
            Self::Helper => text!("Процесс распознавания недоступен или завершился."),
            Self::Cancelled => text!("Распознавание остановлено."),
        }
    }

    fn io(error: io::Error, cancel: &Cancellation) -> Self {
        if cancel.is_requested() {
            Self::Cancelled
        } else if error.kind() == io::ErrorKind::TimedOut {
            Self::Timeout
        } else {
            Self::Helper
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Request {
    page: usize,
    mode: Mode,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Opened { pages: usize, languages: u32 },
    Page { embedded: bool, clipped: bool },
    Failed(Problem),
}

pub(crate) struct PageText {
    pub(crate) text: String,
    pub(crate) embedded: bool,
    pub(crate) clipped: bool,
}

fn version(metadata: &fs::Metadata) -> Fingerprint {
    Fingerprint {
        size: metadata.len(),
        modified: metadata.modified().ok(),
        local_file: LocalFileIdentity::from_metadata(metadata),
    }
}

fn check(cancel: &Cancellation) -> Result<(), Problem> {
    cancel.check().map_err(|_| Problem::Cancelled)
}

pub(super) fn read_document(
    input: &mut impl Read,
    flags: u32,
    limit: usize,
    cancel: &Cancellation,
) -> Result<Vec<u8>, Problem> {
    if flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(Problem::NotLocal);
    }
    cancel.read_up_to(input, limit).map_err(|_| {
        if cancel.is_requested() {
            Problem::Cancelled
        } else {
            Problem::Read
        }
    })
}

fn snapshot(
    path: &Path,
    expected: Option<Fingerprint>,
    cancel: &Cancellation,
) -> Result<Vec<u8>, Problem> {
    check(cancel)?;
    if !path.is_absolute() {
        return Err(Problem::Read);
    }
    // The local path namespace includes mounted shares. Reject known SMB paths
    // from the mount table before requesting file metadata.
    if crate::smb::is_smb_path(path) {
        return Err(Problem::NotLocal);
    }
    let target = Target::from(Location::Local(path.to_owned()));
    let before = fs::symlink_metadata(path).map_err(|_| Problem::Read)?;
    if !before.is_file() {
        return Err(Problem::Read);
    }
    let stamp = version(&before);
    if stamp.size > FILE_LIMIT as u64 {
        return Err(Problem::TooLarge);
    }
    if stamp.size == 0 {
        return Err(Problem::Invalid);
    }
    if expected.is_some_and(|wanted| wanted != stamp) {
        return Err(Problem::Changed);
    }
    let mut input = target.open_local(path).map_err(|_| Problem::Read)?;
    // Check the actual descriptor as well, including NFS and aliased mounts.
    let flags = rustix::fs::fstatfs(&input)
        .map_err(|_| Problem::Read)?
        .f_flags;
    let same = |meta: io::Result<fs::Metadata>| meta.is_ok_and(|m| version(&m) == stamp);
    if !same(input.metadata()) {
        return Err(Problem::Changed);
    }
    let bytes = read_document(&mut input, flags, FILE_LIMIT + 1, cancel)?;
    if bytes.len() as u64 != stamp.size
        || !same(input.metadata())
        || !same(fs::symlink_metadata(path))
    {
        return Err(Problem::Changed);
    }
    target.checked(Ok(bytes)).map_err(|_| Problem::Changed)
}

pub(crate) struct Reader {
    process: Process,
    pub(crate) pages: usize,
    pub(crate) english: bool,
    pub(crate) russian: bool,
}

impl Reader {
    /// Call on a background worker. The child receives only a byte snapshot.
    pub(crate) fn open(
        path: &Path,
        expected: Option<Fingerprint>,
        cancel: &Cancellation,
    ) -> Result<Self, Problem> {
        let bytes = snapshot(path, expected, cancel)?;
        let pdf = super::pdf::is_pdf(path);
        check(cancel)?;
        let io = |error| Problem::io(error, cancel);
        let mut process = Process::launch(WORKER_ARG).map_err(io)?;
        let (mut input, mut output) = process.pipes(PAGE_TIMEOUT, cancel);
        write_message(&mut input, &pdf).map_err(io)?;
        write_blob(&mut input, &bytes).map_err(io)?;
        drop(bytes);
        match read_message(&mut output).map_err(io)? {
            Reply::Opened { pages, languages }
                if (1..=PAGE_LIMIT).contains(&pages) && (pdf || pages == 1) && languages <= 3 =>
            {
                Ok(Self {
                    process,
                    pages,
                    english: languages & 1 != 0,
                    russian: languages & 2 != 0,
                })
            }
            Reply::Failed(reason) => Err(reason),
            _ => Err(Problem::Helper),
        }
    }

    /// The page index starts at zero. PreferEmbedded falls back to OCR on
    /// a blank text layer. A clipped result contains only a prefix.
    pub(crate) fn page(
        &mut self,
        index: usize,
        mode: Mode,
        cancel: &Cancellation,
    ) -> Result<PageText, Problem> {
        check(cancel)?;
        if index >= self.pages {
            return Err(Problem::Invalid);
        }
        let io = |error| Problem::io(error, cancel);
        let (mut input, mut output) = self.process.pipes(PAGE_TIMEOUT, cancel);
        write_message(&mut input, &Request { page: index, mode }).map_err(io)?;
        receive(&mut output, mode, cancel)
    }
}

fn receive(input: &mut impl Read, mode: Mode, cancel: &Cancellation) -> Result<PageText, Problem> {
    let io = |error| Problem::io(error, cancel);
    match read_message(input).map_err(io)? {
        Reply::Page { embedded, clipped } if !embedded || mode == Mode::PreferEmbedded => {
            let length = read_size(input).map_err(io)?;
            if length > PAGE_BYTES {
                return Err(Problem::Helper);
            }
            let mut bytes = vec![0; length];
            input.read_exact(&mut bytes).map_err(io)?;
            check(cancel)?;
            let text = String::from_utf8(bytes).map_err(|_| Problem::Helper)?;
            Ok(PageText {
                text,
                embedded,
                clipped,
            })
        }
        Reply::Failed(reason) => Err(reason),
        _ => Err(Problem::Helper),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, os::unix::fs::symlink};

    #[test]
    fn optical_results_do_not_silently_substitute_pdf_text() {
        let mut bytes = Vec::new();
        write_message(
            &mut bytes,
            &Reply::Page {
                embedded: true,
                clipped: true,
            },
        )
        .unwrap();
        write_blob(&mut bytes, "Весна".as_bytes()).unwrap();
        let stop = Cancellation::default();
        let page = receive(&mut Cursor::new(&bytes), Mode::PreferEmbedded, &stop).unwrap();
        assert_eq!(page.text, "Весна");
        assert!(page.embedded && page.clipped);
        assert!(matches!(
            receive(&mut Cursor::new(&bytes), Mode::Optical, &stop),
            Err(Problem::Helper)
        ));
        stop.request();
        assert!(matches!(
            receive(&mut Cursor::new(&bytes), Mode::PreferEmbedded, &stop),
            Err(Problem::Cancelled)
        ));
    }

    #[test]
    fn helper_responses_are_bounded_and_valid_utf8() {
        for blob in [&[255u8][..], &vec![b'a'; PAGE_BYTES + 1]] {
            let mut bytes = Vec::new();
            write_message(
                &mut bytes,
                &Reply::Page {
                    embedded: false,
                    clipped: false,
                },
            )
            .unwrap();
            write_blob(&mut bytes, blob).unwrap();
            assert!(matches!(
                receive(
                    &mut Cursor::new(&bytes),
                    Mode::Optical,
                    &Cancellation::default()
                ),
                Err(Problem::Helper)
            ));
        }
    }

    #[test]
    fn nonlocal_volume_is_rejected_before_reading_any_document_bytes() {
        let mut file = Cursor::new(b"synthetic");
        let stop = Cancellation::default();
        for flags in [0, libc::MNT_RDONLY as u32] {
            assert_eq!(
                read_document(&mut file, flags, 3, &stop),
                Err(Problem::NotLocal)
            );
            assert_eq!(file.position(), 0);
        }
        let local_read_only = (libc::MNT_LOCAL | libc::MNT_RDONLY) as u32;
        assert_eq!(
            read_document(&mut file, local_read_only, 3, &stop).unwrap(),
            b"syn"
        );
    }

    #[test]
    fn local_snapshot_rejects_replaced_links_empty_or_oversized_input_before_recognition() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("synthetic.png");
        let link = temp.path().join("redirect.png");
        let stop = Cancellation::default();
        fs::write(&path, b"synthetic").unwrap();
        let initial = version(&fs::metadata(&path).unwrap());
        assert_eq!(snapshot(&path, Some(initial), &stop).unwrap(), b"synthetic");
        symlink(&path, &link).unwrap();
        assert_eq!(snapshot(&link, None, &stop), Err(Problem::Read));
        fs::rename(&path, temp.path().join("backup")).unwrap();
        fs::write(&path, b"synthetic").unwrap();
        assert_eq!(snapshot(&path, Some(initial), &stop), Err(Problem::Changed));
        let file = fs::File::create(&path).unwrap();
        assert_eq!(snapshot(&path, None, &stop), Err(Problem::Invalid));
        file.set_len(FILE_LIMIT as u64 + 1).unwrap();
        assert_eq!(snapshot(&path, None, &stop), Err(Problem::TooLarge));
        stop.request();
        assert_eq!(snapshot(&path, None, &stop), Err(Problem::Cancelled));
    }
}
