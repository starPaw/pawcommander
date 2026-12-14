//! Compare one selected picture to the visible images directly in a local
//! folder. Every result is read-only and scores are suggestions, not identity.
mod score;
#[cfg(test)]
mod tests;

use super::{load, reader, supported, Directory, Picture, Stamp};
use crate::{
    i18n::{display::macos_path, text},
    operations::{Progress, TransferError},
};
use image::RgbaImage;
use rustix::fs::{statat, AtFlags, FileType};
use score::{Score, Table};
use std::{
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const EDGE: u32 = 180;
const MAX_IMAGES: usize = 64;
const MAX_ENTRIES: usize = 4096;
const MAX_INPUT: u64 = 256 * 1024 * 1024;
const BUDGET: Duration = Duration::from_secs(60);
pub(crate) const MIN_SCORE: u8 = score::FLOOR;

fn small() -> TransferError {
    text!("Миниатюра должна быть не меньше 16 пикселей по каждой стороне.").into()
}
fn stale() -> TransferError {
    text!("Изображение или папка изменились. Повторите поиск похожих фото.").into()
}

#[derive(Clone)]
pub(super) struct Version {
    path: PathBuf,
    stamp: Stamp,
    folder: (u64, u64),
}

impl Version {
    fn of(picture: &Picture) -> Self {
        Self {
            path: picture.folder.path.join(&picture.name),
            stamp: picture.stamp,
            folder: picture.folder.id,
        }
    }

    pub(super) fn verify_opened(
        &self,
        folder: &Directory,
        stamp: Stamp,
    ) -> Result<(), TransferError> {
        if folder.id != self.folder || stamp != self.stamp {
            return Err(stale());
        }
        Ok(())
    }

    fn load(&self, edge: u32, progress: &mut Progress) -> Result<Picture, TransferError> {
        super::load_checked(&self.path, edge, progress, Some(self))
    }

    fn verify(&self) -> Result<(), TransferError> {
        let (current, file) = Directory::read(self.path.parent().ok_or_else(stale)?)?;
        let name = self
            .path
            .file_name()
            .and_then(|p| p.to_str())
            .ok_or_else(stale)?;
        self.verify_opened(&current, reader(&file, name)?.1)
    }
}

pub(crate) struct Hit {
    source: Version,
    pub(crate) preview: RgbaImage,
    pub(crate) score: Score,
}

impl Hit {
    pub(crate) fn path(&self) -> &Path {
        &self.source.path
    }
}

pub(crate) struct Report {
    reference: Version,
    pub(crate) preview: RgbaImage,
    pub(crate) hits: Vec<Hit>,
    pub(crate) scanned: usize,
    pub(crate) warnings: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Review([Version; 2]);

impl Review {
    pub(crate) fn check(self, progress: &mut Progress) -> Result<Self, TransferError> {
        for version in &self.0 {
            progress.check_cancelled()?;
            version.verify().map_err(|_| stale())?;
        }
        progress.check_cancelled()?;
        Ok(self)
    }

    pub(crate) fn paths(&self) -> [PathBuf; 2] {
        self.0.each_ref().map(|version| version.path.clone())
    }

    pub(crate) fn compare(&self, progress: &mut Progress) -> Result<super::Pair, TransferError> {
        // Keep the search versions through decoding and refresh. Each input
        // is checked before reading its bytes, then both are checked again
        // after calculating the pixel differences.
        let a = self.0[0].load(0, progress)?;
        let b = self.0[1].load(0, progress)?;
        super::compare_loaded(a, b, progress)
    }
}

impl Report {
    pub(crate) fn review(&self, hit: &Hit) -> Review {
        Review([self.reference.clone(), hit.source.clone()])
    }

    fn skip(&mut self, path: &Path, error: TransferError) {
        if self.warnings.len() >= MAX_IMAGES {
            if self.warnings.len() == MAX_IMAGES {
                self.warnings
                    .push(text!("Показаны первые 64 причины пропуска фотографий.").into());
            }
            return;
        }
        self.warnings.push(format!(
            "{} · {}",
            macos_path(path),
            crate::i18n::file_error(&error)
        ));
    }
}

pub(crate) fn find(
    reference: PathBuf,
    folder: PathBuf,
    hidden: bool,
    progress: &mut Progress,
) -> Result<Report, TransferError> {
    let deadline = Instant::now() + BUDGET;
    let cancel = progress.cancellation();
    cancel.check()?;
    let (parent, dir) = Directory::read(&folder)?;
    let source = load(&reference, EDGE, progress)?;
    let query = Table::build(&source.image, &cancel)?;
    let mut report = Report {
        reference: Version::of(&source),
        preview: source.image,
        hits: Vec::new(),
        scanned: 0,
        warnings: Vec::new(),
    };
    let mut inputs = Vec::new();
    for (count, entry) in rustix::fs::Dir::read_from(&dir)
        .map_err(io::Error::from)?
        .enumerate()
    {
        cancel.check()?;
        if Instant::now() >= deadline {
            inputs.clear();
            report
                .warnings
                .push(text!("Достигнут предел времени поиска похожих фото.").into());
            break;
        }
        if count >= MAX_ENTRIES {
            report
                .warnings
                .push(text!("Просмотрены только первые 4096 записей папки.").into());
            break;
        }
        let entry = entry.map_err(io::Error::from)?;
        let name = std::ffi::OsStr::from_bytes(entry.file_name().to_bytes());
        if !hidden && name.as_bytes().starts_with(b".") {
            continue;
        }
        let path = folder.join(name);
        if path == reference || !supported(&path) {
            continue;
        }
        // Links, special files and directories named like photos must not
        // consume the regular-image budget. Never follow a candidate link.
        let stat = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(error) => {
                report.skip(&path, io::Error::from(error).into());
                continue;
            }
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || name.to_str().is_none()
        {
            report.skip(&path, super::unsupported());
            continue;
        }
        let id = (stat.st_dev as u64, stat.st_ino);
        if id == report.reference.stamp.id {
            continue;
        }
        if inputs.len() == MAX_IMAGES {
            report
                .warnings
                .push(text!("Выбраны первые 64 изображения папки.").into());
            break;
        }
        inputs.push((path, id));
    }
    inputs.sort();
    let mut bytes = 0;
    for (path, id) in inputs {
        cancel.check()?;
        if Instant::now() >= deadline {
            report
                .warnings
                .push(text!("Достигнут предел времени поиска похожих фото.").into());
            break;
        }
        parent.verify().map_err(|_| stale())?;
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            report.skip(&path, super::unsupported());
            continue;
        };
        let stamp = match reader(&dir, name) {
            Ok((_, s)) if s.id != id => {
                report.skip(&path, stale());
                continue;
            }
            Ok((_, s)) => s,
            Err(error) => {
                report.skip(&path, error);
                continue;
            }
        };
        if bytes + stamp.size > MAX_INPUT {
            report
                .warnings
                .push(text!("Достигнут предел чтения фотографий — 256 МиБ.").into());
            break;
        }
        bytes += stamp.size;
        let source = Version {
            path: path.clone(),
            stamp,
            folder: parent.id,
        };
        let result = source.load(EDGE, progress).and_then(|photo| {
            let sample = Table::build(&photo.image, &cancel)?;
            let score = query.compare(&sample, &cancel)?;
            photo.verify()?;
            Ok(score.map(|score| Hit {
                source,
                preview: photo.image,
                score,
            }))
        });
        match result {
            Ok(item) => {
                report.scanned += 1;
                report.hits.extend(item);
            }
            Err(TransferError::Cancelled) => return Err(TransferError::Cancelled),
            Err(error) => report.skip(&path, error),
        }
    }
    cancel.check()?;
    parent.verify().map_err(|_| stale())?;
    report.reference.verify().map_err(|_| stale())?;
    report.hits.sort_by(|a, b| {
        b.score
            .percent
            .cmp(&a.score.percent)
            .then_with(|| a.path().cmp(b.path()))
    });
    Ok(report)
}
