use crate::name_match::{normalize, Mask};
use crate::vfs::{FileEntry, Location};
use std::collections::{BTreeSet, HashSet};
use std::ops::{Deref, DerefMut};
use std::rc::{Rc, Weak};
use std::time::SystemTime;

/// The preview needs only the first visible selection and the visible count.
/// Keep neither a copy of the paths nor an old directory listing alive.
#[derive(Default)]
pub(super) struct SelectedPaths {
    paths: BTreeSet<Location>,
    preview: Option<PreviewSelection>,
}

struct PreviewSelection {
    rows: Weak<Vec<usize>>,
    first: Option<usize>,
    count: usize,
}

impl Deref for SelectedPaths {
    type Target = BTreeSet<Location>;

    fn deref(&self) -> &Self::Target {
        &self.paths
    }
}

impl DerefMut for SelectedPaths {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.preview = None;
        &mut self.paths
    }
}

impl SelectedPaths {
    pub(super) fn indices<'a>(
        &'a self,
        entries: &'a [FileEntry],
        visible: &'a [usize],
    ) -> impl Iterator<Item = usize> + 'a {
        let rows = if self.paths.is_empty() { &[] } else { visible };
        // Most rows share a parent. For one selected item, reject different
        // filenames before comparing the full path and connection.
        let single = self
            .paths
            .first()
            .filter(|_| self.paths.len() == 1)
            .map(|path| (path, path.path().file_name()));
        // Avoid repeated ordered comparisons of long common path prefixes
        // during a bulk selection. Never index more paths than visible rows.
        let lookup = (self.paths.len() > 1 && self.paths.len() <= rows.len())
            .then(|| self.paths.iter().collect::<HashSet<_>>());
        rows.iter().copied().filter(move |&i| {
            let path = &entries[i].path;
            if let Some((selected, name)) = single {
                return path.path().file_name() == name && path == selected;
            }
            match &lookup {
                Some(paths) => paths.contains(path),
                None => self.paths.contains(path),
            }
        })
    }

    pub(super) fn preview<'a>(
        &mut self,
        entries: &'a [FileEntry],
        rows: &Rc<Vec<usize>>,
    ) -> (Option<&'a FileEntry>, usize) {
        // DirectoryEntries changes the row snapshot on query changes, appends
        // and replacement. Any write to the selection clears this cache too.
        if let Some(cached) = &self.preview
            && cached.rows.ptr_eq(&Rc::downgrade(rows))
        {
            return (cached.first.map(|i| &entries[i]), cached.count);
        }
        let mut first: Option<usize> = None;
        let mut count = 0;
        for index in self.indices(entries, rows) {
            // A listing may repeat a path. Keep the first visible path but
            // use its earliest listed metadata, independent of sort order.
            if first.is_none_or(|i| index < i && entries[index].path == entries[i].path) {
                first = Some(index);
            }
            count += 1;
        }
        self.preview = Some(PreviewSelection {
            rows: Rc::downgrade(rows),
            first,
            count,
        });
        (first.map(|i| &entries[i]), count)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum RuleKind {
    Mask,
    Extension,
}

impl RuleKind {
    pub(super) fn pattern(self, input: &str) -> Option<&str> {
        // Reject oversized input instead of truncating a mask and widening its match.
        if input.is_empty() || input.len() > 1024 {
            return None;
        }
        match self {
            Self::Mask => Some(input),
            Self::Extension => {
                let input = input.trim();
                let extension = input.strip_prefix('.').unwrap_or(input);
                (!extension.is_empty() && !extension.contains(['.', '*', '?', '/', '\\']))
                    .then_some(extension)
            }
        }
    }

    pub(super) fn compile(self, input: &str) -> Option<Rule> {
        let pattern = normalize(self.pattern(input)?).into_owned();
        Some(match self {
            Self::Mask => Rule::Mask(Mask::new(&pattern)),
            Self::Extension => Rule::Extension(pattern),
        })
    }
}

pub(super) enum Rule {
    Mask(Mask),
    Extension(String),
}

impl Rule {
    pub(super) fn matches(&self, entry: &FileEntry) -> bool {
        match self {
            Self::Mask(mask) => mask.matches(&normalize(&entry.name)),
            Self::Extension(wanted) => {
                !entry.is_dir
                    && entry
                        .name
                        .rsplit_once('.')
                        .is_some_and(|(stem, extension)| {
                            !stem.is_empty() && normalize(extension) == wanted.as_str()
                        })
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EntryIdentity {
    is_dir: bool,
    is_symlink: bool,
    #[cfg(target_os = "macos")]
    local_file_id: Option<(u64, u64)>,
    created: Option<SystemTime>,
    // The server may only provide timestamps and size, with no creation time or file ID.
    fallback: Option<(Option<SystemTime>, u64)>,
}

impl From<&FileEntry> for EntryIdentity {
    fn from(entry: &FileEntry) -> Self {
        let needs_fallback = entry.metadata.created.is_none();
        #[cfg(target_os = "macos")]
        let local_file_id = entry.metadata.local_file.map(|id| id.device_and_inode());
        #[cfg(target_os = "macos")]
        let needs_fallback = needs_fallback && local_file_id.is_none();

        Self {
            is_dir: entry.is_dir,
            is_symlink: entry.is_symlink,
            // Selection follows the filesystem object through edits in place.
            #[cfg(target_os = "macos")]
            local_file_id,
            created: entry.metadata.created,
            fallback: needs_fallback.then_some((entry.modified, entry.size)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_inputs_are_validated_without_truncation() {
        assert!(RuleKind::Mask.compile(&"*".repeat(1025)).is_none());
        assert!(RuleKind::Mask.compile("").is_none());
        for invalid in [".", " ", "tar.gz", "*.gz", "dir/ext", "dir\\ext"] {
            assert!(RuleKind::Extension.compile(invalid).is_none());
        }
        assert!(matches!(
            RuleKind::Extension.compile(" .TXT "),
            Some(Rule::Extension(extension)) if extension == "txt"
        ));
    }
}
