//! Read-only archive search on macOS. One bounded helper per local archive.
//! No archive member becomes a filesystem path or a temporary file.
#[cfg(test)]
mod tests;
mod worker;

use super::content::Scanner;
use crate::{
    i18n::{
        display::{integer, macos_path},
        text,
    },
    operations::{Cancellation, Progress, TransferError},
    preview::helper::{read_message, write_blob, write_message, Process},
    vfs::Location,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) use worker::run as run_worker;
pub(crate) const WORKER_ARG: &str = "--paw-archive-search-worker";
pub(crate) const MAX_ARCHIVES: usize = 32;
const MAX_ARCHIVE_BYTES: usize = 32 * 1024 * 1024;
const MAX_INPUT: usize = 128 * 1024 * 1024;
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;
const MAX_RESULTS: usize = 250;
const MAX_FOLDER: usize = 5000;
const DEADLINE: Duration = Duration::from_secs(30);
const ONE_FILE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum Format {
    Zip,
    Tar,
    Seven,
    Rar,
    Gzip,
    Xz,
    Bzip2,
}

impl Format {
    fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        [
            (".zip", Self::Zip),
            (".tar", Self::Tar),
            (".7z", Self::Seven),
            (".rar", Self::Rar),
            (".tar.gz", Self::Gzip),
            (".tgz", Self::Gzip),
            (".tar.xz", Self::Xz),
            (".txz", Self::Xz),
            (".tar.bz2", Self::Bzip2),
            (".tbz2", Self::Bzip2),
        ]
        .into_iter()
        .find_map(|(suffix, kind)| name.ends_with(suffix).then_some(kind))
    }
}

pub(crate) fn supported(path: &Path) -> bool {
    Format::of(path).is_some()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Target {
    #[default]
    Name,
    Text,
    Regex,
}

#[derive(Clone, Debug)]
pub(crate) enum Scope {
    Selected(Vec<PathBuf>),
    Folder(PathBuf),
    Inside(PathBuf, PathBuf),
}

impl Scope {
    /// The search form can target another folder without navigating the pane.
    pub(crate) fn resolve(
        pane: &Location,
        requested: Option<&Location>,
        selected: impl FnOnce() -> Vec<Location>,
    ) -> Option<(Self, Vec<PathBuf>)> {
        let root = requested.unwrap_or(pane);
        match root {
            Location::Archive { archive, path } => Some((
                Self::Inside(archive.as_ref().clone(), path.clone()),
                Vec::new(),
            )),
            Location::Local(folder) => {
                let selection = if root == pane {
                    selected()
                        .into_iter()
                        .filter_map(|item| match item {
                            Location::Local(path) if supported(&path) => Some(path),
                            _ => None,
                        })
                        .take(MAX_ARCHIVES + 1)
                        .collect()
                } else {
                    Vec::new()
                };
                Some((Self::Folder(folder.clone()), selection))
            }
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Request {
    format: Format,
    target: Target,
    query: String,
    prefix: PathBuf,
    entries: usize,
    expanded: u64,
    hits: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct Match {
    path: String,
    line: Option<usize>,
    excerpt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Stop {
    Corrupt,
    ContentLimit,
    EntryLimit,
    MatchLimit,
    MetadataLimit,
}

#[derive(Default, Debug, Serialize, Deserialize)]
struct Reply {
    results: Vec<Match>,
    scanned: usize,
    expanded: u64,
    unsafe_paths: usize,
    links: usize,
    encrypted: usize,
    binary: usize,
    large: usize,
    long_lines: usize,
    stop: Option<Stop>,
}

impl Reply {
    fn warning(&self) -> String {
        let mut notes = Vec::new();
        if let Some(reason) = self.stop {
            notes.push(
                match reason {
                    Stop::Corrupt => {
                        text!("Архив повреждён, зашифрован или использует неподдерживаемый метод.")
                    }
                    Stop::ContentLimit => text!("Достигнут предел распаковки."),
                    Stop::EntryLimit => text!("Достигнут предел числа элементов."),
                    Stop::MatchLimit => text!("Достигнут предел результатов. Уточните запрос."),
                    Stop::MetadataLimit => text!("Слишком большой объём метаданных."),
                }
                .to_owned(),
            );
        }
        for (total, label) in [
            (
                self.unsafe_paths,
                text!("Небезопасные, повторные или нечитаемые пути"),
            ),
            (self.links, text!("Ссылки и специальные файлы")),
            (self.encrypted, text!("Зашифрованные файлы")),
            (self.binary, text!("Двоичные файлы или другая кодировка")),
            (self.large, text!("Файлы больше 1 МиБ")),
            (
                self.long_lines,
                text!("Длинные строки для регулярного выражения"),
            ),
        ] {
            if total > 0 {
                notes.push(format!("{label} · {}", integer(total)));
            }
        }
        notes.join(" · ")
    }
}

#[derive(Clone)]
pub(crate) struct Hit {
    original: Arc<Metadata>,
    pub(crate) archive: PathBuf,
    pub(crate) member: PathBuf,
    pub(crate) line: Option<usize>,
    pub(crate) excerpt: String,
}

impl Hit {
    pub(crate) fn browsable(&self) -> bool {
        crate::archive::Format::from_path(&self.archive).is_some()
    }

    pub(crate) fn reveal(
        self,
        inside: bool,
        progress: &mut Progress,
    ) -> Result<Location, TransferError> {
        let changed = || text!("Архив или путь внутри него изменился. Повторите поиск.");
        let cancel = progress.cancellation();
        let verify = || -> Result<(), TransferError> {
            cancelled(&cancel)?;
            if !same_file(&self.original, &open(&self.archive)?.1) {
                return Err(changed().into());
            }
            Ok(())
        };
        verify()?;
        if !inside {
            return Ok(Location::Local(self.archive));
        }
        let location = Location::Archive {
            archive: Arc::new(self.archive.clone()),
            path: self.member,
        };
        let index = crate::archive::Index::load(&self.archive, &|| cancel.is_requested())?;
        let directory = location.parent().ok_or_else(changed)?;
        let entries = index.list(&directory, &|| cancel.is_requested())?;
        verify()?;
        if !entries
            .iter()
            .any(|entry| entry.path == location && !entry.is_symlink)
        {
            return Err(changed().into());
        }
        Ok(location)
    }
}

#[derive(Default)]
pub(crate) struct Report {
    pub(crate) results: Vec<Hit>,
    pub(crate) warnings: Vec<String>,
    pub(crate) archives: usize,
    pub(crate) entries: usize,
    expanded: u64,
    input: usize,
}

fn cancelled(cancel: &Cancellation) -> Result<(), TransferError> {
    cancel.check().map_err(Into::into)
}

fn collect(
    scope: Scope,
    report: &mut Report,
    cancel: &Cancellation,
) -> Result<(Vec<PathBuf>, PathBuf), TransferError> {
    match scope {
        Scope::Selected(paths)
            if !paths.is_empty()
                && paths.len() <= MAX_ARCHIVES
                && paths.iter().all(|p| supported(p)) =>
        {
            Ok((paths, PathBuf::new()))
        }
        Scope::Inside(archive, prefix) if supported(&archive) && valid_prefix(&prefix) => {
            Ok((vec![archive], prefix))
        }
        Scope::Folder(root) if root.is_absolute() => {
            let parent = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC)
                .open(&root)?;
            require_local(&parent)?;
            let mut paths = Vec::new();
            for (index, result) in rustix::fs::Dir::read_from(&parent)
                .map_err(io::Error::from)?
                .enumerate()
            {
                use std::os::unix::ffi::OsStrExt;
                cancelled(cancel)?;
                if index >= MAX_FOLDER {
                    report
                        .warnings
                        .push(text!("В папке просмотрены только первые 5000 записей.").into());
                    break;
                }
                let item = result.map_err(io::Error::from)?;
                let leaf = std::ffi::OsStr::from_bytes(item.file_name().to_bytes());
                let path = root.join(leaf);
                if supported(&path) {
                    if paths.len() == MAX_ARCHIVES {
                        report
                            .warnings
                            .push(text!("Выбраны первые 32 архива папки.").into());
                        break;
                    }
                    paths.push(path);
                }
            }
            paths.sort();
            Ok((paths, PathBuf::new()))
        }
        _ => Err(text!("Выберите до 32 локальных архивов или текущую папку.").into()),
    }
}

fn valid_prefix(path: &Path) -> bool {
    path.as_os_str().is_empty()
        || path
            .to_str()
            .is_some_and(|s| valid_member(s).as_deref() == Some(path))
}

fn valid_member(path: &str) -> Option<PathBuf> {
    let parsed = crate::archive::member_path(path.as_bytes()).ok()?;
    (!parsed.as_os_str().is_empty() && parsed.as_os_str() == path).then_some(parsed)
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    let key = |s: &Metadata| {
        (
            s.dev(),
            s.ino(),
            s.len(),
            s.mtime(),
            s.mtime_nsec(),
            s.ctime(),
            s.ctime_nsec(),
        )
    };
    a.is_file() && b.is_file() && key(a) == key(b)
}

fn require_local(file: &File) -> io::Result<()> {
    if rustix::fs::fstatfs(file).map_err(io::Error::from)?.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            text!("Для поиска в архивах нужен локальный диск."),
        ));
    }
    Ok(())
}

fn open(path: &Path) -> io::Result<(File, Metadata)> {
    let info = fs::symlink_metadata(path)?;
    if !path.is_absolute() || !info.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    require_local(&file)?;
    if !same_file(&info, &file.metadata()?) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((file, info))
}

fn execute(
    request: &Request,
    bytes: &[u8],
    timeout: Duration,
    cancel: &Cancellation,
) -> io::Result<Reply> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg(WORKER_ARG).env_clear().current_dir("/");
    let mut process = Process::spawn(&mut command)?;
    let (mut send, mut receive) = process.pipes(timeout, cancel);
    write_message(&mut send, request)?;
    write_blob(&mut send, bytes)?;
    read_message(&mut receive)
}

impl Report {
    fn add(
        &mut self,
        path: &Path,
        original: Metadata,
        request: &Request,
        reply: Reply,
    ) -> Result<(), TransferError> {
        let invalid = || text!("Некорректный ответ процесса поиска в архиве.");
        if reply.results.len() > request.hits
            || reply.scanned > request.entries
            || reply.expanded > request.expanded
        {
            return Err(invalid().into());
        }
        let original = Arc::new(original);
        let mut matches = Vec::with_capacity(reply.results.len());
        let warning = reply.warning();
        for found in reply.results {
            let member = valid_member(&found.path).ok_or_else(invalid)?;
            if !member.starts_with(&request.prefix)
                || member == request.prefix
                || found.line.is_some() != (request.target != Target::Name)
                || found.line.is_some_and(|line| {
                    line == 0 || line > super::content::MAX_FILE_BYTES as usize + 1
                })
                || found.excerpt.len() > 256
            {
                return Err(invalid().into());
            }
            matches.push(Hit {
                original: Arc::clone(&original),
                archive: path.to_owned(),
                member,
                line: found.line,
                excerpt: found.excerpt,
            });
        }
        self.archives += 1;
        self.entries += reply.scanned;
        self.expanded += reply.expanded;
        self.results.extend(matches);
        if !warning.is_empty() {
            self.warnings
                .push(format!("{} · {warning}", macos_path(path)));
        }
        Ok(())
    }

    fn one(
        &mut self,
        path: &Path,
        request: &Request,
        deadline: Instant,
        cancel: &Cancellation,
    ) -> Result<(), TransferError> {
        let (mut file, before) = open(path)?;
        if before.len() > MAX_ARCHIVE_BYTES as u64 {
            return Err(text!("Архив больше 32 МиБ.").into());
        }
        let size = before.len() as usize;
        if size > MAX_INPUT - self.input {
            return Err(text!("Достигнут общий предел чтения архивов.").into());
        }
        self.input += size;
        let mut bytes = vec![0; size];
        for chunk in bytes.chunks_mut(64 * 1024) {
            cancelled(cancel)?;
            if Instant::now() >= deadline {
                return Err(text!("Время поиска в архивах истекло.").into());
            }
            file.read_exact(chunk)?;
        }
        cancelled(cancel)?;
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(ONE_FILE);
        let reply = execute(request, &bytes, timeout, cancel);
        cancelled(cancel)?;
        let reply = reply.map_err(|e| {
            // A failed helper cannot account for completed decompression.
            // There is no safe remaining allowance to pass to another child.
            self.expanded = MAX_OUTPUT;
            if e.kind() == io::ErrorKind::TimedOut {
                text!("Время поиска в архивах истекло.")
            } else {
                text!("Процесс чтения архива остановлен или превысил лимит ресурсов.")
            }
        })?;
        if !file.metadata().is_ok_and(|info| same_file(&before, &info))
            || !open(path).is_ok_and(|(_, info)| same_file(&before, &info))
        {
            self.expanded = MAX_OUTPUT;
            return Err(
                text!("Архив изменился во время поиска. Результаты для него отброшены.").into(),
            );
        }
        let result = self.add(path, before, request, reply);
        if result.is_err() {
            self.expanded = MAX_OUTPUT;
        }
        result
    }
}

pub(crate) fn find(
    scope: Scope,
    target: Target,
    query: String,
    progress: &mut Progress,
) -> Result<Report, TransferError> {
    let cancel = progress.cancellation();
    cancelled(&cancel)?;
    let deadline = Instant::now() + DEADLINE;
    if query.is_empty() || query.len() > super::MAX_PATTERN_BYTES {
        return Err(text!("Введите запрос до 1024 байт.").into());
    }
    if target == Target::Regex {
        Scanner::new(&query, true)?;
    }
    let mut report = Report::default();
    let (paths, prefix) = collect(scope, &mut report, &cancel)?;
    for path in paths {
        cancelled(&cancel)?;
        if Instant::now() >= deadline {
            report
                .warnings
                .push(text!("Время поиска в архивах истекло.").into());
            break;
        }
        if report.entries >= MAX_ENTRIES
            || report.expanded >= MAX_OUTPUT
            || report.input >= MAX_INPUT
            || report.results.len() >= MAX_RESULTS
        {
            report.warnings.push(
                text!("Достигнут общий предел поиска. Показаны частичные результаты.").into(),
            );
            break;
        }
        let request = Request {
            format: Format::of(&path).expect("filtered archive"),
            target,
            query: query.clone(),
            prefix: prefix.clone(),
            entries: MAX_ENTRIES - report.entries,
            expanded: MAX_OUTPUT - report.expanded,
            hits: MAX_RESULTS - report.results.len(),
        };
        progress.item(&path);
        if let Err(error) = report.one(&path, &request, deadline, &cancel) {
            cancelled(&cancel)?;
            report.warnings.push(format!(
                "{} · {}",
                macos_path(&path),
                crate::i18n::file_error(&error)
            ));
        }
    }
    cancelled(&cancel)?;
    Ok(report)
}
