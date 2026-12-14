use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Problem {
    Offline,
    Denied,
    Missing,
    Unreadable,
    Changed,
    UnsafeParent,
    Unsupported,
    Limit,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Ready(usize),
    Failed(Problem),
}

impl Status {
    pub(crate) fn comparable(self) -> bool {
        matches!(self, Self::Ready(_) | Self::Failed(Problem::Missing))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Value {
    Folder,
    File { bytes: u64, digest: [u8; 32] },
    Link(std::ffi::OsString),
}

pub(super) type Snapshot = BTreeMap<PathBuf, Value>;
pub(super) type Observation = Result<Snapshot, Problem>;

pub(super) fn status(observation: &Observation) -> Status {
    match observation {
        Ok(tree) => Status::Ready(tree.len()),
        Err(error) => Status::Failed(*error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Difference {
    Same,
    Changed,
    Types,
    Partial,
    AllMissing,
    Unverified,
}

pub(crate) struct Row {
    pub(crate) path: PathBuf,
    pub(crate) cells: Vec<Option<Value>>,
    pub(crate) difference: Difference,
}

pub(crate) struct Report {
    pub(crate) states: Vec<Status>,
    pub(crate) rows: Vec<Row>,
    pub(crate) differences: Vec<usize>,
}

fn compare(cells: &[Option<Value>], states: &[Status]) -> Difference {
    let count = states.iter().filter(|s| s.comparable()).count();
    if count < 2 {
        return Difference::Unverified;
    }
    let mut present = cells.iter().flatten();
    let Some(first) = present.next() else {
        return Difference::AllMissing;
    };
    if cells.iter().flatten().count() < count {
        return Difference::Partial;
    }
    let mut changed = false;
    for other in present {
        if std::mem::discriminant(first) != std::mem::discriminant(other) {
            return Difference::Types;
        }
        changed |= other != first;
    }
    if changed {
        Difference::Changed
    } else {
        Difference::Same
    }
}

impl Report {
    pub(super) fn build(
        observations: Vec<Observation>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, Problem> {
        let states: Vec<_> = observations.iter().map(status).collect();
        let empty = || {
            std::iter::repeat_with(|| None)
                .take(states.len())
                .collect::<Vec<_>>()
        };
        let mut matrix = BTreeMap::new();
        matrix.insert(PathBuf::new(), empty());
        for (index, tree) in observations.into_iter().enumerate() {
            if let Ok(tree) = tree {
                for (path, value) in tree {
                    if cancelled() {
                        return Err(Problem::Stopped);
                    }
                    matrix.entry(path).or_insert_with(empty)[index] = Some(value);
                }
            }
        }
        let mut rows = Vec::with_capacity(matrix.len());
        let mut differences = Vec::new();
        for (path, cells) in matrix {
            if cancelled() {
                return Err(Problem::Stopped);
            }
            let difference = compare(&cells, &states);
            if matches!(
                difference,
                Difference::Changed | Difference::Types | Difference::Partial
            ) {
                differences.push(rows.len());
            }
            rows.push(Row {
                path,
                cells,
                difference,
            });
        }
        Ok(Self {
            states,
            rows,
            differences,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(byte: u8) -> Value {
        Value::File {
            bytes: 7,
            digest: [byte; 32],
        }
    }
    fn tree(child: Value) -> Snapshot {
        BTreeMap::from([(PathBuf::new(), Value::Folder), ("a".into(), child)])
    }

    #[test]
    fn failing_node_never_counts_as_an_absence_or_a_match() {
        let report = Report::build(
            vec![
                Ok(tree(file(1))),
                Err(Problem::Denied),
                Err(Problem::Offline),
            ],
            || false,
        )
        .unwrap();
        assert_eq!(
            report.states,
            [
                Status::Ready(2),
                Status::Failed(Problem::Denied),
                Status::Failed(Problem::Offline)
            ]
        );
        assert!(report
            .rows
            .iter()
            .all(|row| row.difference == Difference::Unverified));
        assert!(report.differences.is_empty());
    }

    #[test]
    fn equal_sizes_can_differ_and_links_compare_by_target() {
        let mut first = tree(file(1));
        first.insert("b".into(), Value::Link("one".into()));
        first.insert("c".into(), Value::Folder);
        first.insert("d".into(), file(1));
        let mut second = tree(file(2));
        second.insert("b".into(), Value::Link("two".into()));
        second.insert("c".into(), file(2));
        let report =
            Report::build(vec![Ok(first), Ok(second), Err(Problem::Offline)], || false).unwrap();
        assert_eq!(
            report
                .rows
                .iter()
                .map(|row| row.difference)
                .collect::<Vec<_>>(),
            [
                Difference::Same,
                Difference::Changed,
                Difference::Changed,
                Difference::Types,
                Difference::Partial
            ]
        );
        assert_eq!(report.differences, [1, 2, 3, 4]);
        assert_eq!(report.rows[1].path, PathBuf::from("a"));
        assert!(report.rows[4].cells[1].is_none());
    }

    #[test]
    fn missing_path_is_a_checked_negative_but_all_missing_is_not_success() {
        let both =
            Report::build(vec![Err(Problem::Missing), Err(Problem::Missing)], || false).unwrap();
        assert_eq!(both.rows[0].difference, Difference::AllMissing);
        let one = Report::build(vec![Err(Problem::Missing), Ok(tree(file(3)))], || false).unwrap();
        assert_eq!(one.differences, [0, 1]);
        assert!(matches!(
            Report::build(vec![Ok(tree(file(3)))], || true),
            Err(Problem::Stopped)
        ));
    }

    #[test]
    fn stored_link_text_is_compared_without_normalizing_dot_components() {
        let a = tree(Value::Link("folder/./item".into()));
        let b = tree(Value::Link("folder/item".into()));
        let report = Report::build(vec![Ok(a), Ok(b)], || false).unwrap();
        assert_eq!(report.rows[1].difference, Difference::Changed);
    }

    #[test]
    fn third_host_participates_even_if_the_first_pair_matches() {
        let group = Report::build(
            vec![Ok(tree(file(2))), Ok(tree(file(2))), Ok(tree(file(3)))],
            || false,
        )
        .unwrap();
        assert_eq!(group.rows[1].difference, Difference::Changed);
        assert_eq!(group.rows[1].cells.len(), 3);
    }
}
