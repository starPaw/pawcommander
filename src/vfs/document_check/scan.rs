use super::{rules, Rule, Template};
use crate::{
    i18n::text,
    name_match::normalize,
    operations::{Progress, TransferError},
    vfs::{
        read_scope::{local_subdirectory, visit_local_entries},
        Location,
    },
};
use rustix::fs::{fstat, open, openat, statat, AtFlags, FileType, Mode, OFlags, Stat};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io,
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
};

const MAX_FILES: usize = 100_000;
const MAX_SAMPLES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Present,
    Missing,
    Ambiguous,
    Unavailable,
}
impl Status {
    pub(crate) const ALL: [Self; 4] = [
        Self::Present,
        Self::Missing,
        Self::Ambiguous,
        Self::Unavailable,
    ];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Present => text!("Присутствует"),
            Self::Missing => text!("Отсутствует"),
            Self::Ambiguous => text!("Неоднозначно"),
            Self::Unavailable => text!("Недоступно"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Folder,
    Changed,
    Entry,
    Kind,
    Limit,
}
impl Reason {
    fn message(self) -> &'static str {
        match self {
            Self::Folder => text!("Папка недоступна или ведёт на другой том"),
            Self::Changed => text!("Во время проверки файл или папка изменились"),
            Self::Entry => text!("Нет доступа к файлу или не удалось прочитать его имя"),
            Self::Kind => text!("Вместо обычного файла найдена ссылка, папка или другой объект"),
            Self::Limit => text!("В папке больше 100 000 записей"),
        }
    }
}

pub(crate) struct Row {
    pub(crate) line: usize,
    pub(crate) title: String,
    pub(crate) pattern: String,
    pub(crate) status: Status,
    pub(crate) count: usize,
    pub(crate) names: Vec<String>,
    reason: Option<Reason>,
}
impl Row {
    fn new(rule: &Rule) -> Self {
        Self {
            line: rule.line,
            title: rule.title.clone(),
            pattern: rule.pattern.clone(),
            status: Status::Missing,
            count: 0,
            names: Vec::new(),
            reason: None,
        }
    }

    fn fail(&mut self, reason: Reason) {
        self.status = Status::Unavailable;
        self.count = 0;
        self.names.clear();
        self.reason = Some(reason);
    }
    pub(crate) fn reason(&self) -> Option<&'static str> {
        self.reason.map(Reason::message)
    }
}

pub(crate) struct Report {
    pub(crate) rows: Vec<Row>,
}
impl Report {
    pub(crate) fn count(&self, status: Status) -> usize {
        self.rows.iter().filter(|row| row.status == status).count()
    }
}

#[derive(Default)]
struct Matches {
    count: usize,
    first: Option<(OsString, Result<Stat, Reason>)>,
    names: Vec<String>,
}
impl Matches {
    fn record(&mut self, name: &OsStr, metadata: Result<Stat, Reason>) {
        self.count += 1;
        if self.count == 1 {
            self.first = Some((name.to_os_string(), metadata));
        }
        let printable = name.to_string_lossy().escape_debug().to_string();
        let index = self.names.partition_point(|other| other < &printable);
        if index < MAX_SAMPLES {
            self.names.insert(index, printable);
            self.names.truncate(MAX_SAMPLES);
        }
    }

    fn finish(self, row: &mut Row, dir: &OwnedFd) -> Option<(OsString, Stat)> {
        row.count = self.count;
        row.names = self.names;
        if row.count > 1 {
            row.status = Status::Ambiguous;
            return None;
        }
        if let Some((name, stat)) = self.first {
            match stat.and_then(|expected| readable(dir, &name, &expected).map(|()| expected)) {
                Ok(expected) => {
                    row.status = Status::Present;
                    return Some((name, expected));
                }
                Err(reason) => {
                    row.status = Status::Unavailable;
                    row.reason = Some(reason);
                }
            }
        }
        None
    }
}

fn readable(dir: &OwnedFd, name: &OsStr, expected: &Stat) -> Result<(), Reason> {
    if FileType::from_raw_mode(expected.st_mode) != FileType::RegularFile {
        return Err(Reason::Kind);
    }
    let named = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| Reason::Entry)?;
    if !unchanged(expected, &named) {
        return Err(Reason::Changed);
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let fd = openat(dir, name, flags, Mode::empty()).map_err(|_| Reason::Entry)?;
    let actual = fstat(fd).map_err(|_| Reason::Entry)?;
    if !unchanged(expected, &actual) {
        return Err(Reason::Changed);
    }
    Ok(())
}

fn same_entry(before: &Stat, after: &Stat) -> bool {
    before.st_dev == after.st_dev
        && before.st_ino == after.st_ino
        && before.st_mode == after.st_mode
        && before.st_birthtime == after.st_birthtime
        && before.st_birthtime_nsec == after.st_birthtime_nsec
}

fn unchanged(before: &Stat, after: &Stat) -> bool {
    same_entry(before, after)
        && before.st_size == after.st_size
        && before.st_ctime == after.st_ctime
        && before.st_ctime_nsec == after.st_ctime_nsec
        && before.st_mtime == after.st_mtime
        && before.st_mtime_nsec == after.st_mtime_nsec
}

fn root(location: &Location) -> Result<(OwnedFd, Stat), Reason> {
    let path = location
        .local()
        .filter(|path| path.is_absolute())
        .ok_or(Reason::Folder)?;
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Reason::Folder)?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fd stays open and info has space for exactly one statfs.
    if unsafe { libc::fstatfs(fd.as_raw_fd(), info.as_mut_ptr()) } != 0 {
        return Err(Reason::Folder);
    }
    // SAFETY: fstatfs succeeded and initialized the buffer.
    if unsafe { info.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(Reason::Folder);
    }
    let stat = fstat(&fd).map_err(|_| Reason::Folder)?;
    Ok((fd, stat))
}

// Only metadata from the current scan is retained. The final pass never
// needs more than one file observation per requirement or one open group.
#[derive(Default)]
struct Observations {
    version: Option<Stat>,
    files: Vec<(usize, OsString, Stat)>,
}

struct Folder<'a> {
    root: &'a OwnedFd,
    device: libc::dev_t,
    location: &'a Location,
    path: &'a Path,
}
impl Folder<'_> {
    fn scan(
        &self,
        indices: &[usize],
        rules: &[Rule],
        rows: &mut [Row],
        progress: &mut Progress,
    ) -> Result<Observations, Reason> {
        let cancel = progress.cancellation().pausable_scan();
        let held = match local_subdirectory(self.root, self.path, &cancel) {
            Ok(held) => held,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Observations::default())
            }
            Err(_) => return Err(Reason::Folder),
        };
        let dir = held.as_ref().unwrap_or(self.root);
        let before = fstat(dir).map_err(|_| Reason::Folder)?;
        if before.st_dev != self.device {
            return Err(Reason::Folder);
        }
        let mut results: Vec<Matches> = indices.iter().map(|_| Matches::default()).collect();
        let selected = self.location.join(self.path);
        progress.item(selected.path());
        let mut count = 0usize;
        visit_local_entries(&selected, dir, &cancel, |name, stat| {
            count += 1;
            if count > MAX_FILES {
                return Err(Reason::Limit.message().to_owned().into());
            }
            let raw = name.to_string_lossy();
            let text = normalize(&raw);
            for (index, matches) in indices.iter().zip(&mut results) {
                if rules[*index].mask.matches(&text) {
                    let metadata = if name.to_str().is_none() {
                        Err(Reason::Entry)
                    } else {
                        stat.as_ref().copied().map_err(|_| Reason::Entry)
                    };
                    matches.record(name, metadata);
                }
            }
            Ok(())
        })
        .map_err(|_| {
            if count > MAX_FILES {
                Reason::Limit
            } else {
                Reason::Folder
            }
        })?;
        let mut files = Vec::new();
        for (index, result) in indices.iter().zip(results) {
            if let Some((name, expected)) = result.finish(&mut rows[*index], dir) {
                files.push((*index, name, expected));
            }
        }
        let current =
            local_subdirectory(self.root, self.path, &cancel).map_err(|_| Reason::Changed)?;
        let after = fstat(current.as_ref().unwrap_or(self.root)).map_err(|_| Reason::Changed)?;
        if !unchanged(&before, &after) {
            return Err(Reason::Changed);
        }
        Ok(Observations {
            version: Some(before),
            files,
        })
    }

    fn verify(
        &self,
        observed: &Observations,
        rows: &mut [Row],
        progress: &Progress,
    ) -> Result<(), Reason> {
        let cancel = progress.cancellation().pausable_scan();
        let held = local_subdirectory(self.root, self.path, &cancel);
        let Some(expected) = &observed.version else {
            // A previously missing directory must still be missing. A new
            // symlink, permission error or directory invalidates the group.
            return match held {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                _ => Err(Reason::Changed),
            };
        };
        let held = held.map_err(|_| Reason::Changed)?;
        let dir = held.as_ref().unwrap_or(self.root);
        let stable = |dir: &OwnedFd| fstat(dir).is_ok_and(|now| unchanged(expected, &now));
        if !stable(dir) {
            return Err(Reason::Changed);
        }
        for (index, name, metadata) in &observed.files {
            cancel.check().map_err(|_| Reason::Changed)?;
            if readable(dir, name, metadata).is_err() {
                rows[*index].fail(Reason::Changed);
            }
        }
        let current =
            local_subdirectory(self.root, self.path, &cancel).map_err(|_| Reason::Changed)?;
        if !stable(current.as_ref().unwrap_or(self.root)) {
            return Err(Reason::Changed);
        }
        Ok(())
    }
}

/// A failure to inspect one subfolder affects only requirements in that
/// subfolder. A missing parent makes its children missing. An unreadable root
/// means the entire report is unknown, never that all documents are absent.
pub(crate) fn check(
    location: Location,
    template: Template,
    progress: &mut Progress,
) -> Result<Report, TransferError> {
    check_groups(location, template, progress, |_| {})
}

pub(super) fn check_groups(
    location: Location,
    template: Template,
    progress: &mut Progress,
    mut before_group: impl FnMut(&Path),
) -> Result<Report, TransferError> {
    progress.checkpoint()?;
    let rules = rules(&template.rules).map_err(|problem| TransferError::from(problem.message()))?;
    let mut rows: Vec<Row> = rules.iter().map(Row::new).collect();
    let mut groups = BTreeMap::<&Path, Vec<usize>>::new();
    for (index, rule) in rules.iter().enumerate() {
        groups.entry(&rule.folder).or_default().push(index);
    }
    if let Ok((fd, version)) = root(&location) {
        let mut observed = Vec::new();
        for (path, indices) in groups {
            progress.checkpoint()?;
            before_group(path);
            let folder = Folder {
                root: &fd,
                device: version.st_dev,
                location: &location,
                path,
            };
            match folder.scan(&indices, &rules, &mut rows, progress) {
                Ok(state) => observed.push((folder, indices, state)),
                Err(reason) => {
                    for index in indices {
                        rows[index].fail(reason);
                    }
                }
            }
        }
        // A change under a nested directory need not change the root.
        for (folder, indices, state) in observed {
            progress.checkpoint()?;
            if let Err(reason) = folder.verify(&state, &mut rows, progress) {
                for index in indices {
                    rows[index].fail(reason);
                }
            }
        }
        // A replaced root invalidates every group. A new child only
        // invalidates its own group and requirements on the root itself,
        // whose listing version was already checked above.
        if !root(&location).is_ok_and(|(_, after)| same_entry(&version, &after)) {
            for row in &mut rows {
                row.fail(Reason::Changed);
            }
        }
    } else {
        for row in &mut rows {
            row.fail(Reason::Folder);
        }
    }
    progress.checkpoint()?;
    Ok(Report { rows })
}
