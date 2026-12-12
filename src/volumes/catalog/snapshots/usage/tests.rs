use super::super::{run_in, scan, Folder, Item, Request, Summary};
use super::*;
use chrono::TimeZone;
use std::fs;

fn date(y: i32, m: u32, d: u32, h: u32) -> i64 {
    Local
        .with_ymd_and_hms(y, m, d, h, 0, 0)
        .single()
        .unwrap()
        .timestamp_millis()
}

fn fixture() -> (tempfile::TempDir, Store, Folder) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("tree");
    fs::create_dir(&path).unwrap();
    let store = Store::open(temp.path().join("storage")).unwrap();
    let folder = scan::identify(&path, &store).unwrap();
    (temp, store, folder)
}

fn save(store: &Store, folder: &Folder, millis: i64) -> Row {
    let mut m = scan::read(folder, store, &Progress::default()).unwrap();
    m.summary.millis = millis;
    storage::publish(store, m, &Progress::default()).unwrap()
}

fn trend(store: &Store, end: &Row, period: Period) -> Result<Trend> {
    run_in(
        store,
        Request::Usage(Box::new(end.clone()), period),
        &Progress::default(),
    )?
    .trend
    .ok_or(Error::Invalid)
}

fn file(inode: u64, size: u64, allocated: u64) -> Item {
    Item {
        kind: Kind::File,
        mode: 0o644,
        inode,
        size,
        allocated,
        changed: (0, 0),
        modified: (0, 0),
    }
}
fn dir() -> Item {
    Item {
        kind: Kind::Folder,
        ..file(99, 0, 0)
    }
}

fn sample(folder: &Folder, millis: i64, entries: &[(&str, Option<Item>)]) -> Measurement {
    Measurement {
        summary: Summary {
            version: 1,
            folder: folder.clone(),
            millis,
            entries: entries.len(),
            unreadable: entries.iter().filter(|(_, item)| item.is_none()).count(),
        },
        tree: entries
            .iter()
            .map(|(path, item)| (PathBuf::from(path), *item))
            .collect(),
    }
}

fn value(data: &Data, path: &str) -> Pair {
    data.folders
        .iter()
        .find(|(p, _)| p == Path::new(path))
        .unwrap()
        .1
}

#[test]
fn previous_dates_follow_the_calendar_across_leap_days_and_year_boundaries() {
    let last = NaiveDate::from_ymd_opt(2024, 3, 31).unwrap();
    assert_eq!(
        Period::Month.prior(last),
        NaiveDate::from_ymd_opt(2024, 2, 29)
    );
    let spring = NaiveDate::from_ymd_opt(2025, 3, 31).unwrap();
    assert_eq!(
        Period::Month.prior(spring),
        NaiveDate::from_ymd_opt(2025, 2, 28)
    );
    assert_eq!(
        Period::Day.prior(spring),
        NaiveDate::from_ymd_opt(2025, 3, 30)
    );
    let january = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
    assert_eq!(
        Period::Week.prior(january),
        NaiveDate::from_ymd_opt(2024, 12, 25)
    );
    assert_eq!(
        Period::Month.prior(january),
        NaiveDate::from_ymd_opt(2024, 12, 1)
    );
}

#[test]
fn selects_latest_compatible_day_week_and_month_without_opening_the_source_again() {
    let (_temp, store, folder) = fixture();
    fs::create_dir(folder.path.join("child")).unwrap();
    let add = |size, millis| {
        fs::write(folder.path.join("child/file"), vec![1; size]).unwrap();
        save(&store, &folder, millis)
    };
    add(2, date(2024, 2, 29, 16));
    add(3, date(2024, 3, 24, 12));
    add(4, date(2024, 3, 30, 9));
    add(8, date(2024, 3, 30, 21));
    let end = add(7, date(2024, 3, 31, 12));
    add(32, date(2024, 4, 1, 12));
    fs::rename(&folder.path, folder.path.with_file_name("offline")).unwrap();
    for (period, start, change) in [
        (Period::Day, date(2024, 3, 30, 21), -1),
        (Period::Week, date(2024, 3, 24, 12), 4),
        (Period::Month, date(2024, 2, 29, 16), 5),
    ] {
        let result = trend(&store, &end, period).unwrap();
        let data = result.data.unwrap();
        assert_eq!(data.start, start);
        assert_eq!(result.end.id, end.id);
        assert_eq!(data.total.delta(true), Some(change));
        assert_eq!(value(&data, "child").delta(true), Some(change));
    }
}

#[test]
fn no_substitution_for_another_date_replaced_folder_or_different_volume() {
    let (_temp, store, original) = fixture();
    save(&store, &original, date(2025, 2, 27, 15));
    let other = save(&store, &original, date(2025, 2, 28, 12));
    fs::rename(&original.path, original.path.with_file_name("old")).unwrap();
    fs::create_dir(&original.path).unwrap();
    let replacement = scan::identify(&original.path, &store).unwrap();
    let end = save(&store, &replacement, date(2025, 3, 1, 12));
    let result = trend(&store, &end, Period::Day).unwrap();
    assert!(matches!(result.data, Err(Gap::OtherFolder)));
    let result = trend(&store, &end, Period::Week).unwrap();
    assert!(matches!(result.data, Err(Gap::Missing)));
    let gap = trend(&store, &other, Period::Month).unwrap();
    assert!(matches!(gap.data, Err(Gap::Missing)));
    let mut foreign = replacement.clone();
    foreign.volume = if replacement.volume == Some([5; 16]) {
        Some([4; 16])
    } else {
        Some([5; 16])
    };
    assert!(matches!(
        compare(
            sample(&foreign, 1, &[]),
            sample(&replacement, 2, &[]),
            &Progress::default()
        ),
        Err(Error::Changed)
    ));
}

#[test]
fn hard_links_count_once_in_each_subtree_and_sparse_bytes_stay_separate() {
    let (_temp, _store, folder) = fixture();
    let link = Item {
        kind: Kind::Link,
        ..file(12, 99, 4096)
    };
    let same = Some(file(1, 1 << 30, 4096));
    let tree = sample(
        &folder,
        10,
        &[
            ("a", Some(dir())),
            ("a/first", same),
            ("a/second", same),
            ("a/sub", Some(dir())),
            ("a/sub/other", same),
            ("b", Some(dir())),
            ("b/copy", same),
            ("b/link", Some(link)),
            ("root-alias", same),
            ("root-only", Some(file(2, 7, 512))),
        ],
    );
    let result = compare(sample(&folder, 1, &[]), tree, &Progress::default()).unwrap();
    assert!(result.shared_links);
    assert_eq!(result.folders.len(), 3);
    assert_eq!(result.first_level, vec![0, 2]);
    for name in ["a", "a/sub", "b"] {
        let pair = value(&result, name);
        assert_eq!(pair.before, Value::Missing);
        assert_eq!(pair.delta(true), Some(1 << 30));
        assert_eq!(pair.delta(false), Some(4096));
    }
    assert_eq!(result.total.delta(true), Some((1 << 30) + 7));
    assert_eq!(result.direct.delta(true), Some((1 << 30) + 7));
    assert_eq!(result.total.delta(false), Some(4608));
}

#[test]
fn partial_measurement_marks_every_affected_ancestor_but_not_siblings() {
    let (_temp, _store, folder) = fixture();
    let old = sample(
        &folder,
        10,
        &[
            ("old", Some(dir())),
            ("old/item", Some(file(4, 22, 512))),
            ("private", Some(dir())),
            ("private/nested", Some(dir())),
            ("private/nested/file", Some(file(1, 5, 512))),
            ("private/known", Some(file(2, 2, 512))),
            ("visible", Some(dir())),
            ("visible/file", Some(file(3, 8, 512))),
        ],
    );
    let new = sample(
        &folder,
        11,
        &[
            ("private", Some(dir())),
            ("private/nested", None),
            ("private/known", Some(file(2, 10, 512))),
            ("visible", Some(dir())),
            ("visible/file", Some(file(3, 11, 512))),
        ],
    );
    let data = compare(old, new, &Progress::default()).unwrap();
    assert_eq!(data.total.delta(false), None);
    assert_eq!(value(&data, "private/nested").after, Value::Unknown);
    assert_eq!(value(&data, "private").delta(true), None);
    assert_eq!(
        value(&data, "private").after,
        Value::Present(Totals {
            logical: 10,
            allocated: 512,
            unreadable: 1
        })
    );
    assert_eq!(value(&data, "old").delta(true), Some(-22));
    assert_eq!(value(&data, "visible").delta(true), Some(3));
}

#[test]
fn inconsistent_inode_observations_and_unreadable_roots_never_produce_a_delta() {
    let (_temp, _store, folder) = fixture();
    let old = sample(
        &folder,
        10,
        &[
            ("a", Some(dir())),
            ("a/alias", Some(file(1, 8, 512))),
            ("b", Some(dir())),
            ("b/alias", Some(file(1, 24, 512))),
            ("missing", None),
        ],
    );
    let data = compare(old, sample(&folder, 11, &[]), &Progress::default()).unwrap();
    assert_eq!(data.total.delta(true), None);
    assert_eq!(data.direct.delta(false), None);
    assert_eq!(value(&data, "a").delta(false), None);
    assert_eq!(value(&data, "b").delta(false), None);
}

#[test]
fn stale_or_corrupt_measurements_and_cancellation_leave_storage_untouched() {
    let (_temp, store, folder) = fixture();
    let start = save(&store, &folder, date(2025, 1, 1, 12));
    let end = save(&store, &folder, date(2025, 1, 2, 12));
    let stopped = Progress::default();
    stopped.cancel();
    assert!(matches!(trend(&store,&end,Period::Day),Ok(result) if result.data.is_ok()));
    assert!(matches!(
        run_in(
            &store,
            Request::Usage(Box::new(end.clone()), Period::Day),
            &stopped
        ),
        Err(Error::Stopped)
    ));
    let src = store.directory.join(format!("{}.pcsnap", start.id));
    let mut bytes = fs::read(&src).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&src, &bytes).unwrap();
    assert!(matches!(
        trend(&store, &end, Period::Day),
        Err(Error::Invalid)
    ));
    assert_eq!(fs::read(&src).unwrap(), bytes);
    storage::remove(&store, &end, &Progress::default()).unwrap();
    assert!(matches!(
        trend(&store, &end, Period::Day),
        Err(Error::Changed)
    ));
}

#[test]
fn totals_above_u64_and_negative_changes_keep_exact_bytes() {
    let (_temp, _store, folder) = fixture();
    let old = sample(
        &folder,
        1,
        &[
            ("a", Some(file(1, u64::MAX, u64::MAX))),
            ("b", Some(file(2, u64::MAX, u64::MAX))),
        ],
    );
    let data = compare(old, sample(&folder, 2, &[]), &Progress::default()).unwrap();
    assert_eq!(data.total.delta(false), Some(-2 * i128::from(u64::MAX)));
    assert_eq!(data.total.delta(true), Some(-2 * i128::from(u64::MAX)));
}

#[test]
fn recycled_device_number_or_missing_stable_identifier_cannot_join_measurements() {
    let (_temp, _store, mut identity) = fixture();
    identity.volume = Some([1; 16]);
    identity.inode = 2;
    identity.birth = (123, 456);
    assert!(identifiable(&identity));
    identity.volume = None;
    identity.fallback_device = Some(1);
    assert!(!identifiable(&identity));
    identity.volume = Some([0; 16]);
    assert!(!identifiable(&identity));
    identity.volume = Some([1; 16]);
    identity.birth = (0, 0);
    assert!(!identifiable(&identity));
    identity.birth = (123, 456);
    identity.inode = 0;
    assert!(!identifiable(&identity));
}
