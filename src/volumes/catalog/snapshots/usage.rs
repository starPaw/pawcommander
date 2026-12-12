//! Read-only comparisons of two stored measurements. No path is reopened.
#[cfg(test)]
mod tests;

use super::{storage, Error, Kind, Measurement, Progress, Result, Row, Store};
use chrono::{Days, Local, Months, NaiveDate};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Period {
    Day,
    Week,
    Month,
}

impl Period {
    fn prior(self, end: NaiveDate) -> Option<NaiveDate> {
        match self {
            Self::Day => end.checked_sub_days(Days::new(1)),
            Self::Week => end.checked_sub_days(Days::new(7)),
            Self::Month => end.checked_sub_months(Months::new(1)),
        }
    }
}

fn local_date(millis: i64) -> Result<NaiveDate> {
    let instant = chrono::DateTime::from_timestamp_millis(millis).ok_or(Error::Invalid)?;
    // Reject values too close to chrono's limits for a local time conversion.
    if instant.date_naive() >= NaiveDate::MAX.pred_opt().ok_or(Error::Invalid)? {
        return Err(Error::Invalid);
    }
    Ok(instant.with_timezone(&Local).date_naive())
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Totals {
    pub(crate) allocated: u128,
    pub(crate) logical: u128,
    pub(crate) unreadable: usize,
}

impl Totals {
    fn add(&mut self, item: Self) {
        // At most MAX_ENTRIES * u64::MAX bytes can occur in an input.
        self.logical += item.logical;
        self.allocated += item.allocated;
        self.unreadable += item.unreadable;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Present(Totals),
    Missing,
    Unknown,
}

impl Value {
    pub(crate) fn amount(self, logical: bool) -> Option<u128> {
        match self {
            Value::Present(n) if n.unreadable == 0 => {
                Some(if logical { n.logical } else { n.allocated })
            }
            Value::Missing => Some(0),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Pair {
    pub(crate) before: Value,
    pub(crate) after: Value,
}

impl Pair {
    pub(crate) fn delta(self, logical: bool) -> Option<i128> {
        Some(self.after.amount(logical)? as i128 - self.before.amount(logical)? as i128)
    }
}

pub(crate) struct Data {
    pub(crate) start: i64,
    pub(crate) total: Pair,
    pub(crate) direct: Pair,
    pub(crate) folders: Vec<(PathBuf, Pair)>,
    pub(crate) first_level: Vec<usize>,
    pub(crate) shared_links: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Gap {
    Missing,
    OtherFolder,
    NoIdentity,
}

fn identifiable(folder: &super::Folder) -> bool {
    // A Darwin device number can be recycled after a disk is unplugged.
    folder.volume.is_some_and(|id| id != [0; 16]) && folder.inode != 0 && folder.birth != (0, 0)
}

pub(crate) struct Trend {
    pub(crate) period: Period,
    pub(crate) target: NaiveDate,
    pub(crate) end: Box<Row>,
    pub(crate) data: std::result::Result<Data, Gap>,
    pub(crate) invalid: usize,
}

#[derive(Default)]
struct Usage {
    folders: BTreeMap<PathBuf, Totals>,
    unknown: HashSet<PathBuf>,
    direct: Totals,
    shared_links: bool,
}

impl Usage {
    fn from(measurement: Measurement, progress: &Progress) -> Result<Self> {
        let mut usage = Self::default();
        usage.folders.insert(PathBuf::new(), Totals::default());
        let mut sizes = HashMap::new();
        // An inode with inconsistent observations was changing during capture.
        // Mark every affected path incomplete instead of choosing one version.
        for item in measurement.tree.values().flatten() {
            progress.check()?;
            if item.kind == Kind::File {
                let size = Some((item.size, item.allocated));
                let prior = sizes.entry(item.inode).or_insert(size);
                if item.inode == 0 || *prior != size {
                    *prior = None;
                }
            }
        }
        let mut last = HashMap::new();
        let mut direct = HashSet::new();
        for (path, item) in &measurement.tree {
            progress.check()?;
            progress.count.fetch_add(1, Ordering::Relaxed);
            let parent = path.parent().ok_or(Error::Invalid)?;
            if !usage.folders.contains_key(parent) {
                return Err(Error::Invalid);
            }
            let (add, seen_in) = match item {
                Some(x) if x.kind == Kind::Folder => {
                    usage.folders.insert(path.clone(), Totals::default());
                    continue;
                }
                Some(x) if x.kind == Kind::Link => continue,
                Some(x) if sizes.get(&x.inode).is_some_and(Option::is_some) => {
                    let value = Totals {
                        logical: x.size.into(),
                        allocated: x.allocated.into(),
                        unreadable: 0,
                    };
                    if parent.as_os_str().is_empty() && direct.insert(x.inode) {
                        usage.direct.add(value);
                    }
                    let previous = last.insert(x.inode, parent);
                    if previous.is_some() {
                        usage.shared_links = true;
                    }
                    (value, previous)
                }
                _ => {
                    usage.unknown.insert(path.clone());
                    let value = Totals {
                        unreadable: 1,
                        ..Totals::default()
                    };
                    if parent.as_os_str().is_empty() {
                        usage.direct.add(value);
                    }
                    (value, None)
                }
            };
            // BTreeMap<PathBuf, _> visits a whole subtree contiguously. An inode
            // was already counted at every ancestor shared with its last path.
            for dir in parent.ancestors() {
                if seen_in.is_some_and(|last| last.starts_with(dir)) {
                    break;
                }
                usage.folders.get_mut(dir).ok_or(Error::Invalid)?.add(add);
            }
        }
        Ok(usage)
    }

    fn value(&self, path: &Path) -> Value {
        if let Some(size) = self.folders.get(path) {
            return Value::Present(*size);
        }
        if path.ancestors().any(|parent| self.unknown.contains(parent)) {
            Value::Unknown
        } else {
            Value::Missing
        }
    }
}

fn compare(start: Measurement, end: Measurement, progress: &Progress) -> Result<Data> {
    if start.summary.folder != end.summary.folder || start.summary.millis >= end.summary.millis {
        return Err(Error::Changed);
    }
    let millis = start.summary.millis;
    let a = Usage::from(start, progress)?;
    let b = Usage::from(end, progress)?;
    let pair = |path: &Path| Pair {
        before: a.value(path),
        after: b.value(path),
    };
    let mut data = Data {
        start: millis,
        total: pair(Path::new("")),
        direct: Pair {
            before: Value::Present(a.direct),
            after: Value::Present(b.direct),
        },
        shared_links: a.shared_links || b.shared_links,
        folders: Vec::new(),
        first_level: Vec::new(),
    };
    let mut old = a.folders.keys().peekable();
    let mut new = b.folders.keys().peekable();
    loop {
        progress.check()?;
        let path = match (old.peek(), new.peek()) {
            (None, None) => break,
            (Some(_), None) => old.next(),
            (None, Some(_)) => new.next(),
            (Some(left), Some(right)) if left < right => old.next(),
            (Some(left), Some(right)) if left > right => new.next(),
            _ => {
                old.next();
                new.next()
            }
        }
        .ok_or(Error::Invalid)?;
        if path.as_os_str().is_empty() {
            continue;
        }
        if path.parent() == Some(Path::new("")) {
            data.first_level.push(data.folders.len());
        }
        data.folders.push((path.clone(), pair(path)));
    }
    Ok(data)
}

pub(super) fn read(
    store: &Store,
    rows: &[Row],
    end: Box<Row>,
    period: Period,
    progress: &Progress,
) -> Result<Trend> {
    progress.check()?;
    // The chosen endpoint is a revision, not just a timestamp. Never silently
    // change the endpoint if another window saved or replaced a measurement.
    if !rows
        .iter()
        .any(|row| row.id == end.id && row.revision == end.revision && row.summary == end.summary)
    {
        return Err(Error::Changed);
    }
    let chosen = end.summary.as_ref().ok_or(Error::Invalid)?;
    let target = period
        .prior(local_date(chosen.millis)?)
        .ok_or(Error::Invalid)?;
    let mut gap = Gap::Missing;
    let mut invalid = 0;
    let mut candidates = Vec::new();
    for row in rows {
        progress.check()?;
        let Some(info) = &row.summary else {
            invalid += 1;
            continue;
        };
        if info.folder.path != chosen.folder.path
            || info.millis >= chosen.millis
            || local_date(info.millis)? != target
        {
            continue;
        }
        if !identifiable(&info.folder) {
            gap = Gap::NoIdentity;
            continue;
        }
        if info.folder != chosen.folder {
            if gap == Gap::Missing {
                gap = Gap::OtherFolder;
            }
            continue;
        }
        candidates.push((info.millis, &row.id, row));
    }
    let latest = candidates
        .into_iter()
        .max_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let selected = storage::load(store, &end, progress)?;
    let data = if !identifiable(&chosen.folder) {
        Err(Gap::NoIdentity)
    } else if let Some((_, _, row)) = latest {
        let start = storage::load(store, row, progress)?;
        Ok(compare(start, selected, progress)?)
    } else {
        Err(gap)
    };
    Ok(Trend {
        period,
        target,
        end,
        data,
        invalid,
    })
}
