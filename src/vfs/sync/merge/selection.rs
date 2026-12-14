use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Add,
    Replace,
    SharedFolder,
    Parent,
    Same,
    DestinationOnly,
    Link,
    Mismatch,
    Blocked,
}

impl Decision {
    pub(crate) fn selectable(self) -> bool {
        matches!(self, Self::Add | Self::Replace)
    }

    pub(crate) fn conflict(self) -> bool {
        matches!(
            self,
            Self::Replace | Self::Link | Self::Mismatch | Self::Blocked
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Item {
    Missing,
    Folder,
    File([u8; 32]),
    Link,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) path: PathBuf,
    pub(crate) decision: Decision,
    pub(crate) branch: bool,
    pub(crate) selected: bool,
}

impl Entry {
    pub(super) fn new(path: PathBuf, sides: [Item; 2], branch: bool, blocked: bool) -> Self {
        use Item::*;
        let decision = match sides {
            _ if blocked => Decision::Blocked,
            [Link, _] | [_, Link] => Decision::Link,
            [Missing, _] => Decision::DestinationOnly,
            [Folder, Missing] if branch => Decision::Parent,
            [_, Missing] => Decision::Add,
            [Folder, Folder] => Decision::SharedFolder,
            [File(a), File(b)] if a == b => Decision::Same,
            [File(_), File(_)] => Decision::Replace,
            _ => Decision::Mismatch,
        };
        Self {
            path,
            decision,
            branch,
            selected: false,
        }
    }
}

/// A parent is a dependency, never a request to recursively copy its other children.
pub(super) fn included(entries: &[Entry]) -> BTreeSet<&Path> {
    let mut paths = BTreeSet::new();
    for row in entries
        .iter()
        .filter(|row| row.selected && row.decision.selectable())
    {
        for path in row.path.ancestors() {
            if path.as_os_str().is_empty() || !paths.insert(path) {
                break;
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use Item::*;

    #[test]
    fn only_different_plain_files_can_be_replaced() {
        let cases = [
            ([File([0; 32]), File([0; 32])], Decision::Same),
            ([File([1; 32]), File([0; 32])], Decision::Replace),
            ([File([1; 32]), Folder], Decision::Mismatch),
            ([Folder, File([0; 32])], Decision::Mismatch),
            ([File([1; 32]), Link], Decision::Link),
            ([Link, Missing], Decision::Link),
            ([Missing, Folder], Decision::DestinationOnly),
            ([Folder, Folder], Decision::SharedFolder),
            ([Folder, Missing], Decision::Add),
        ];
        for (pair, expected) in cases {
            let item = Entry::new("x".into(), pair, false, false);
            assert_eq!(item.decision, expected);
            assert!(!item.selected);
            assert_eq!(
                item.decision.selectable(),
                matches!(expected, Decision::Add | Decision::Replace)
            );
        }
    }

    #[test]
    fn parents_never_imply_siblings_or_blocked_nodes() {
        let mut entries = vec![
            Entry::new("p".into(), [Folder, Missing], true, false),
            Entry::new("p/a".into(), [File([3; 32]), Missing], false, false),
            Entry::new("p/b".into(), [File([3; 32]), Missing], false, false),
            Entry::new("p/q/c".into(), [File([3; 32]), Missing], false, false),
            Entry::new("stop/z".into(), [File([3; 32]), Missing], false, true),
        ];
        assert!(entries[0].branch);
        assert_eq!(entries[0].decision, Decision::Parent);
        for i in [1, 3, 4] {
            entries[i].selected = true;
        }
        assert_eq!(
            included(&entries),
            ["p", "p/a", "p/q", "p/q/c"]
                .into_iter()
                .map(Path::new)
                .collect()
        );
        assert!(entries[4].decision.conflict());
        assert!(!entries[4].decision.selectable());
    }
}
