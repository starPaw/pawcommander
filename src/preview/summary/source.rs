use super::{
    pipeline::{append, check, Input, Issue, Progress, Scope, TEXT_LIMIT},
    Cancellation,
};
use crate::{
    fs_ops::LocalFileIdentity,
    preview::{
        encoding::Codec,
        ocr::{read_document, Mode, Problem, Reader},
        source::Target,
        Fingerprint,
    },
    vfs::Location,
};
use std::{fs, path::Path};

const PAGE_LIMIT: usize = 160;
const RAW_LIMIT: usize = 512 * 1024;

pub(super) fn read(
    path: &Path,
    expected: Fingerprint,
    encoding: Option<Codec>,
    stop: &Cancellation,
    update: impl Fn(Progress),
) -> Result<Input, Issue> {
    check(stop)?;
    if !path.is_absolute() {
        return Err(Issue::Unreadable);
    }
    if let Some(codec) = encoding {
        return text(path, expected, codec, stop);
    }
    let mut reader = Reader::open(path, Some(expected), stop).map_err(page_error)?;
    let total = reader.pages;
    let mut input = String::new();
    let mut clipped = false;
    let mut failure = None;
    let (mut pages, mut optical, mut blank) = (0, 0, 0);
    for index in 0..total.min(PAGE_LIMIT) {
        check(stop)?;
        update(Progress::Reading { done: index, total });
        let page = match reader.page(index, Mode::PreferEmbedded, stop) {
            Ok(page) => page,
            Err(error) => {
                check(stop)?;
                if input.trim().is_empty() {
                    return Err(page_error(error));
                }
                failure = Some(page_error(error));
                break;
            }
        };
        pages += 1;
        optical += usize::from(!page.embedded);
        clipped |= page.clipped;
        if page.text.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !input.is_empty() {
            clipped |= append(&mut input, "\n\n");
        }
        clipped |= append(&mut input, &page.text);
        if input.len() >= TEXT_LIMIT.saturating_sub(3) {
            break;
        }
    }
    Ok(Input {
        text: input,
        scope: Scope::Pdf {
            pages,
            total,
            optical,
            blank,
        },
        clipped,
        limited_language: optical > 0 && !(reader.english && reader.russian),
        failure,
    })
}

fn page_error(error: Problem) -> Issue {
    if error == Problem::Cancelled {
        Issue::Cancelled
    } else {
        Issue::Page(error)
    }
}

fn matches(path: &fs::Metadata, expected: Fingerprint) -> bool {
    path.is_file()
        && path.len() == expected.size
        && path.modified().ok() == expected.modified
        && LocalFileIdentity::from_metadata(path) == expected.local_file
}

fn text(
    path: &Path,
    expected: Fingerprint,
    codec: Codec,
    stop: &Cancellation,
) -> Result<Input, Issue> {
    check(stop)?;
    if crate::smb::is_smb_path(path) {
        return Err(page_error(Problem::NotLocal));
    }
    let target = Target::from(Location::Local(path.to_owned()));
    let same = || fs::symlink_metadata(path).is_ok_and(|meta| matches(&meta, expected));
    if !same() {
        return Err(Issue::Changed);
    }
    let mut file = target.open_local(path).map_err(|_| Issue::Unreadable)?;
    if !file.metadata().is_ok_and(|meta| matches(&meta, expected)) {
        return Err(Issue::Changed);
    }
    let flags = rustix::fs::fstatfs(&file)
        .map_err(|_| Issue::Unreadable)?
        .f_flags;
    let raw =
        read_document(&mut file, flags, RAW_LIMIT, stop).map_err(|problem| match problem {
            Problem::Read => Issue::Unreadable,
            other => page_error(other),
        })?;
    check(stop)?;
    let bytes = raw.len() as u64;
    let total = expected.size;
    if bytes != total.min(RAW_LIMIT as u64)
        || !file.metadata().is_ok_and(|meta| matches(&meta, expected))
        || !same()
    {
        return Err(Issue::Changed);
    }
    target.checked(Ok(())).map_err(|_| Issue::Changed)?;
    let body = codec.prefix(&raw, bytes < total).ok_or(Issue::Decoding)?;
    if crate::preview::invalid_preview_text_char(&body).is_some() {
        return Err(Issue::Decoding);
    }
    let mut text = String::new();
    let clipped = append(&mut text, &body);
    Ok(Input {
        text,
        scope: Scope::Text { bytes, total },
        clipped,
        limited_language: false,
        failure: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(path: &Path) -> Fingerprint {
        let meta = fs::metadata(path).unwrap();
        Fingerprint {
            size: meta.len(),
            modified: meta.modified().ok(),
            local_file: LocalFileIdentity::from_metadata(&meta),
        }
    }
    #[test]
    fn large_markdown_reports_partial_input_and_replacement() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("sample.md");
        let body = "# Header\n".to_owned() + &"abc".repeat(RAW_LIMIT / 3 + 10);
        fs::write(&file, body).unwrap();
        let version = stamp(&file);
        let stop = Cancellation::default();
        let result = text(&file, version, Codec::Utf8, &stop).unwrap();
        assert!(result.incomplete() && result.clipped);
        assert!(result.text.starts_with("# Header"));
        assert!(matches!(result.scope,Scope::Text{bytes,..} if bytes==RAW_LIMIT as u64));
        fs::write(&file, "different").unwrap();
        assert!(matches!(
            text(&file, version, Codec::Utf8, &stop),
            Err(Issue::Changed)
        ));
    }

    #[test]
    fn manual_decoding_is_respected_and_binary_input_is_rejected() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("synthetic.txt");
        let stop = Cancellation::default();
        fs::write(&path, [0xcc, 0xe8, 0xf0]).unwrap();
        let version = stamp(&path);
        assert_eq!(
            text(&path, version, Codec::Windows1251, &stop)
                .unwrap()
                .text,
            "Мир"
        );
        assert!(matches!(
            text(&path, version, Codec::Utf8, &stop),
            Err(Issue::Decoding)
        ));
        fs::write(&path, [0, 1, 2, 3]).unwrap();
        assert!(matches!(
            text(&path, stamp(&path), Codec::Utf8, &stop),
            Err(Issue::Decoding)
        ));
    }
}
