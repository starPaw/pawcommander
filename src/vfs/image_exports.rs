//! Local still-image exports. Estimate by encoding in memory, then recheck
//! the source, encode again and publish only a verified new file.
mod privacy;
mod publish;
#[cfg(test)]
mod tests;
pub(crate) mod visual;
mod worker;

use crate::{
    i18n::{display::macos_path, text},
    name_match::normalize,
    operations::{Cancellation, Progress, TransferError},
    vfs::Location,
};
use rustix::fs::{openat, Mode, OFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{File, Metadata, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) use worker::run as run_worker;
pub(crate) const WORKER_ARG: &str = "--paw-image-export-worker";
pub(crate) const MAX_FILES: usize = 16;
const MAX_INPUT: usize = 32 * 1024 * 1024;
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
const MAX_TOTAL: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u32)]
pub(crate) enum Format {
    #[default]
    Png = 1,
    Jpeg = 2,
    Tiff = 3,
    CleanPng = 4,
}

impl Format {
    pub(crate) fn label(self) -> &'static str {
        if self == Self::CleanPng {
            text!("Копии без метаданных")
        } else {
            text!("Конвертация изображений")
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Self::Png | Self::CleanPng => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tiff",
        }
    }
    fn header(self, bytes: &[u8]) -> bool {
        match self {
            Self::Png | Self::CleanPng => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Self::Jpeg => bytes.starts_with(&[255, 216, 255]) && bytes.ends_with(&[255, 217]),
            Self::Tiff => bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Options {
    pub(crate) format: Format,
    pub(crate) edge: u32,
    pub(crate) quality: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            format: Format::Png,
            edge: 0,
            quality: 85,
        }
    }
}

impl Options {
    fn valid(self) -> bool {
        self.edge <= 8192
            && (1..=100).contains(&self.quality)
            && (self.format != Format::CleanPng || self.edge == 0)
    }
    fn name(self, source: &Path) -> Result<String, TransferError> {
        let leaf = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(unsupported)?;
        let name = if self.format == Format::CleanPng {
            format!("{leaf}.clean.png")
        } else {
            format!("{leaf}.export.{}", self.format.suffix())
        };
        if name.len() > 255 || name.chars().any(|c| c.is_control() || c == ':') {
            return Err(text!("Имя новой копии слишком длинное или недопустимое.").into());
        }
        Ok(name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Info {
    pub(crate) original: [u32; 2],
    pub(crate) size: [u32; 2],
    pub(crate) orientation: u32,
    pub(crate) transparent: bool,
    metadata: u8,
    pub(crate) bytes: usize,
}

impl Info {
    pub(crate) fn categories(&self) -> String {
        let labels = [
            (privacy::GPS, "GPS"),
            (privacy::PHOTO, "EXIF / TIFF"),
            (privacy::IPTC, "IPTC"),
            (privacy::OTHER, text!("Встроенные теги")),
        ];
        let found = labels
            .into_iter()
            .filter_map(|(bit, label)| (self.metadata & bit != 0).then_some(label))
            .collect::<Vec<_>>();
        if found.is_empty() {
            text!("Явные поля в оригинале не обнаружены.").into()
        } else {
            format!("{} · {}", text!("Поля оригинала"), found.join(" · "))
        }
    }
    fn valid(&self, options: Options, bytes: &[u8]) -> bool {
        let valid = |[w, h]: [u32; 2]| {
            (1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= 16 * 1024 * 1024
        };
        let edge = |[w, h]: [u32; 2]| w.max(h);
        valid(self.original)
            && valid(self.size)
            && (1..=8).contains(&self.orientation)
            && edge(self.size)
                == edge(self.original).min(if options.edge == 0 {
                    8192
                } else {
                    options.edge
                })
            && self.bytes == bytes.len()
            && self.bytes <= MAX_OUTPUT
            && options.format.header(bytes)
            && self.metadata & !privacy::KNOWN == 0
            && if options.format == Format::CleanPng {
                privacy::valid(bytes, self.size)
            } else {
                self.metadata == 0
            }
    }
}

pub(crate) fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "heic" | "heif" | "tif" | "tiff" | "bmp" | "gif" | "webp"
            )
        })
}

fn unsupported() -> TransferError {
    text!("Выберите от 1 до 16 локальных изображений из одной папки без ссылок.").into()
}
fn stale() -> TransferError {
    text!("Исходник, копия или папка изменились. Повторите оценку.").into()
}
fn limit() -> TransferError {
    text!("Лимит группы — 128 МиБ исходников и 128 МиБ копий.").into()
}
fn collision(path: &Path) -> TransferError {
    format!(
        "{} · {}",
        text!("Копия уже существует или имя повторяется"),
        macos_path(path)
    )
    .into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    id: (u64, u64),
    size: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

impl Stamp {
    fn file(file: &File) -> io::Result<Self> {
        Self::read(file.metadata()?)
    }
    fn read(data: Metadata) -> io::Result<Self> {
        if !data.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            id: (data.dev(), data.ino()),
            size: data.len(),
            changed: (data.ctime(), data.ctime_nsec()),
            modified: (data.mtime(), data.mtime_nsec()),
        })
    }
}

#[derive(Debug)]
struct Directory {
    path: PathBuf,
    id: (u64, u64),
}

impl Directory {
    fn read(path: &Path) -> Result<(Self, File), TransferError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(unsupported());
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC)
            .open(path)?;
        if rustix::fs::fstatfs(&dir).map_err(io::Error::from)?.f_flags & libc::MNT_LOCAL as u32 == 0
        {
            return Err(unsupported());
        }
        let data = dir.metadata()?;
        Ok((
            Self {
                path: path.to_owned(),
                id: (data.dev(), data.ino()),
            },
            dir,
        ))
    }

    fn reopen(&self) -> Result<File, TransferError> {
        let (current, file) = Self::read(&self.path)?;
        if current.id != self.id {
            return Err(stale());
        }
        Ok(file)
    }

    fn verify(&self) -> Result<(), TransferError> {
        self.reopen().map(|_| ())
    }
}

fn reader(folder: &File, name: &str) -> Result<(File, Stamp), TransferError> {
    use rustix::fs::{statat, AtFlags, FileType};
    let stat = statat(folder, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(unsupported());
    }
    let file = File::from(
        openat(
            folder,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?,
    );
    let stamp = Stamp::file(&file)?;
    if stamp.id != (stat.st_dev as u64, stat.st_ino) {
        return Err(stale());
    }
    if stamp.size > MAX_INPUT as u64 {
        return Err(text!("Размер исходного изображения превышает 32 МиБ.").into());
    }
    Ok((file, stamp))
}

fn source_bytes(
    parent: &File,
    name: &str,
    expected: Stamp,
    cancel: &Cancellation,
) -> Result<Vec<u8>, TransferError> {
    let (mut file, stamp) = reader(parent, name)?;
    if stamp != expected {
        return Err(stale());
    }
    let mut bytes = vec![0; stamp.size as usize];
    for chunk in bytes.chunks_mut(64 * 1024) {
        cancel.check()?;
        file.read_exact(chunk)?;
    }
    if Stamp::file(&file)? != expected || reader(parent, name)?.1 != expected {
        return Err(stale());
    }
    Ok(bytes)
}

fn absent(folder: &File, name: &str, path: &Path) -> Result<(), TransferError> {
    match rustix::fs::statat(folder, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => Ok(()),
        Ok(_) => Err(collision(path)),
        Err(error) => Err(io::Error::from(error).into()),
    }
}

#[derive(Debug)]
pub(crate) struct Item {
    pub(crate) source: PathBuf,
    pub(crate) target: PathBuf,
    pub(crate) info: Info,
    name: String,
    output: String,
    before: Stamp,
    source_digest: [u8; 32],
    output_digest: [u8; 32],
}
impl Item {
    pub(crate) fn input_size(&self) -> u64 {
        self.before.size
    }
}

#[derive(Debug)]
pub(crate) struct Plan {
    root: Directory,
    destination: Directory,
    options: Options,
    pub(crate) items: Vec<Item>,
    pub(crate) bytes: u64,
}

pub(crate) fn estimate(
    selection: Vec<Location>,
    folder: PathBuf,
    options: Options,
    progress: &mut Progress,
) -> Result<Plan, TransferError> {
    if !options.valid() || !(1..=MAX_FILES).contains(&selection.len()) {
        return Err(unsupported());
    }
    let cancel = progress.cancellation();
    cancel.check()?;
    let parent = selection[0]
        .local()
        .and_then(Path::parent)
        .ok_or_else(unsupported)?;
    let (root, dir) = Directory::read(parent)?;
    let (destination, out) = Directory::read(&folder)?;
    let mut names = HashSet::new();
    let mut total = 0;
    let mut bytes = 0;
    let mut items = Vec::new();
    for file in selection {
        cancel.check()?;
        let source = file
            .local()
            .filter(|p| p.parent() == Some(&root.path) && supported(p))
            .ok_or_else(unsupported)?;
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(unsupported)?;
        let output = options.name(source)?;
        let target = folder.join(&output);
        if !names.insert(normalize(&output).into_owned()) {
            return Err(collision(&target));
        }
        progress.item(source);
        absent(&out, &output, &target)?;
        let (_, before) = reader(&dir, name)?;
        total += before.size;
        if total > MAX_TOTAL {
            return Err(limit());
        }
        let data = source_bytes(&dir, name, before, &cancel)?;
        let (info, encoded) =
            worker::encode(&data, options, &cancel).map_err(|error| match error {
                TransferError::Cancelled => error,
                _ => format!(
                    "{} · {}",
                    macos_path(source),
                    crate::i18n::file_error(&error)
                )
                .into(),
            })?;
        bytes += info.bytes as u64;
        if bytes > MAX_TOTAL {
            return Err(limit());
        }
        if reader(&dir, name)?.1 != before {
            return Err(stale());
        }
        items.push(Item {
            source: source.into(),
            target,
            info,
            name: name.into(),
            output,
            before,
            source_digest: Sha256::digest(&data).into(),
            output_digest: Sha256::digest(&encoded).into(),
        });
    }
    cancel.check()?;
    let plan = Plan {
        root,
        destination,
        options,
        items,
        bytes,
    };
    plan.preflight(&cancel)?;
    Ok(plan)
}

impl Plan {
    pub(crate) fn label(&self) -> &'static str {
        self.options.format.label()
    }
    fn preflight(&self, cancel: &Cancellation) -> Result<(File, File), TransferError> {
        let input = self.root.reopen()?;
        let output = self.destination.reopen()?;
        for item in &self.items {
            cancel.check()?;
            absent(&output, &item.output, &item.target)?;
            if reader(&input, &item.name)?.1 != item.before {
                return Err(stale());
            }
        }
        Ok((input, output))
    }
}
