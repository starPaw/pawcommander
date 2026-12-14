//! A rule can only move a regular direct child one level down. The scanner
//! never enters a destination. The planner performs no writes.
mod execute;
pub(crate) mod file_macros;
mod scan;
#[cfg(test)]
mod tests;

use crate::{
    i18n::text,
    name_match::{normalize, Mask},
    operations::TransferError,
};
pub(crate) use scan::preview;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

pub(crate) const MAX_RULES: usize = 24;
pub(crate) const MAX_PROFILES: usize = 32;
const MAX_ENTRIES: usize = 20_000;
const MAX_MATCHES: usize = 2_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub(crate) enum Kind {
    #[default]
    Any,
    Image,
    Document,
    Archive,
    Audio,
    Video,
    Installer,
    Other,
}

impl Kind {
    pub(crate) const ALL: [Self; 8] = [
        Self::Any,
        Self::Image,
        Self::Document,
        Self::Archive,
        Self::Audio,
        Self::Video,
        Self::Installer,
        Self::Other,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Any => text!("Любой тип"),
            Self::Image => text!("Изображения"),
            Self::Document => text!("Документы"),
            Self::Archive => text!("Архивы"),
            Self::Audio => text!("Аудио"),
            Self::Video => text!("Видео"),
            Self::Installer => text!("Установщики"),
            Self::Other => text!("Другие типы"),
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
            "part" | "partial" | "download" | "crdownload" | "tmp" | "opdownload" | "filepart" => {
                return None
            }
            "jpg" | "jpeg" | "heic" | "heif" | "png" | "gif" | "webp" | "bmp" | "avif" | "svg"
            | "tif" | "tiff" | "dng" => Self::Image,
            "pdf" | "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "csv"
            | "ods" | "ppt" | "pptx" | "pages" | "numbers" | "key" | "epub" => Self::Document,
            "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" => Self::Archive,
            "mp3" | "aac" | "m4a" | "flac" | "wav" | "aif" | "aiff" | "ogg" | "opus" => Self::Audio,
            "mov" | "mp4" | "m4v" | "mkv" | "avi" | "webm" | "mpg" | "mpeg" => Self::Video,
            "dmg" | "pkg" | "mpkg" => Self::Installer,
            _ => Self::Other,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Rule {
    pub(crate) enabled: bool,
    pub(crate) mask: String,
    pub(crate) kind: Kind,
    pub(crate) min_bytes: String,
    pub(crate) max_bytes: String,
    pub(crate) min_hours: String,
    pub(crate) max_hours: String,
    pub(crate) folder: String,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            enabled: true,
            mask: "*".into(),
            kind: Kind::Any,
            min_bytes: String::new(),
            max_bytes: String::new(),
            min_hours: String::new(),
            max_hours: String::new(),
            folder: String::new(),
        }
    }
}

pub(crate) fn downloads() -> Vec<Rule> {
    Kind::ALL
        .into_iter()
        .filter(|kind| !matches!(kind, Kind::Any | Kind::Other))
        .map(|kind| Rule {
            kind,
            folder: kind.label().into(),
            ..Rule::default()
        })
        .collect()
}

/// Only explicitly saved editing choices persist. No approvals, selections,
/// file lists or scheduler state cross a launch boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Profile {
    pub(crate) path: PathBuf,
    pub(crate) rules: Vec<Rule>,
}

fn valid_text(value: &str) -> bool {
    !value.is_empty() && value.trim()==value && !value.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && path.as_os_str().len() <= 1024
        && path.to_str().is_some_and(valid_text)
        && path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}

fn invalid() -> TransferError {
    text!("Проверьте маску, диапазоны и имя подпапки. Путь и скрытые имена недопустимы.").into()
}
fn changed() -> TransferError {
    text!("Папка, файл или условия изменились. Обновите план разбора.").into()
}
fn limit() -> TransferError {
    text!("Слишком много объектов. До 20 000 записей и 2 000 совпадений. Сузьте условия или выберите другую папку.").into()
}

struct Bounds {
    min: u64,
    max: u64,
}

impl Bounds {
    fn new(lo: &str, hi: &str) -> Result<Self, TransferError> {
        let value = |s: &str, default| {
            if s.is_empty() {
                Some(default)
            } else if s.len() <= 20 && s.bytes().all(|c| c.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        let min = value(lo, 0).ok_or_else(invalid)?;
        let max = value(hi, u64::MAX).ok_or_else(invalid)?;
        if min > max {
            return Err(invalid());
        }
        Ok(Self { min, max })
    }

    fn contains(&self, value: u64) -> bool {
        (self.min..=self.max).contains(&value)
    }
}

struct Filter {
    index: usize,
    kind: Kind,
    mask: Mask,
    bytes: Bounds,
    hours: Bounds,
    active: bool,
}

impl Profile {
    pub(crate) fn validate(&self) -> Result<(), TransferError> {
        self.compile().map(|_| ())
    }

    fn compile(&self) -> Result<Vec<Filter>, TransferError> {
        if self.rules.len() > MAX_RULES
            || !valid_path(&self.path)
            || !self.rules.iter().any(|r| r.enabled)
        {
            return Err(invalid());
        }
        let mut names = std::collections::BTreeMap::new();
        self.rules
            .iter()
            .enumerate()
            .map(|(index, rule)| {
                let folder = &rule.folder;
                if !valid_text(folder)
                    || folder.starts_with('.')
                    || folder.contains(['/', ':'])
                    || folder.len() > 240
                    || !valid_text(&rule.mask)
                    || rule.mask.contains('/')
                    || rule.mask.len() > 255
                    || names
                        .insert(normalize(folder), folder)
                        .is_some_and(|other| other != folder)
                {
                    return Err(invalid());
                }
                Ok(Filter {
                    index,
                    kind: rule.kind,
                    mask: Mask::new(&normalize(&rule.mask)),
                    bytes: Bounds::new(&rule.min_bytes, &rule.max_bytes)?,
                    hours: Bounds::new(&rule.min_hours, &rule.max_hours)?,
                    active: rule.enabled,
                })
            })
            .collect()
    }
}

fn first_match(filters: &[Filter], name: &str, file: &Stamp, now: i64) -> Option<usize> {
    let folded = normalize(name);
    let kind = Kind::from_name(&folded)?;
    let hours = u64::try_from(now.checked_sub(file.modified.0)?).ok()? / 3600;
    filters
        .iter()
        .find(|f| {
            f.active
                && (f.kind == Kind::Any || f.kind == kind)
                && f.bytes.contains(file.bytes)
                && f.hours.contains(hours)
                && f.mask.matches(&folded)
        })
        .map(|f| f.index)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: i32,
    inode: u64,
    birth: (i64, i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Root {
    dir: Identity,
    mount: [i32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    id: Identity,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Create,
    Existing,
    Conflict,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) rule: usize,
    pub(crate) destination: Destination,
    stamp: Stamp,
    parent: Option<Identity>,
}
impl Row {
    pub(crate) fn allowed(&self) -> bool {
        matches!(
            self.destination,
            Destination::Create | Destination::Existing
        )
    }
    pub(crate) fn bytes(&self) -> u64 {
        self.stamp.bytes
    }
    pub(crate) fn modified(&self) -> i64 {
        self.stamp.modified.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    profile: Profile,
    pub(crate) root: Root,
    pub(crate) rows: Vec<Row>,
    pub(crate) inspected: usize,
}

impl Preview {
    pub(crate) fn select(&self, selected: &std::collections::BTreeSet<usize>) -> Option<Plan> {
        if selected.is_empty() {
            return None;
        }
        let rows = selected
            .iter()
            .map(|&index| self.rows.get(index).filter(|r| r.allowed()).cloned())
            .collect::<Option<Vec<_>>>()?;
        Some(Plan {
            profile: self.profile.clone(),
            root: self.root,
            rows,
        })
    }
}

/// A plan has no public constructor or deserializer. Reuse requires a fresh
/// preview against the current folder and a new explicit selection.
pub(crate) struct Plan {
    profile: Profile,
    root: Root,
    rows: Vec<Row>,
}

impl Plan {
    pub(crate) fn path(&self) -> &Path {
        &self.profile.path
    }
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
}
