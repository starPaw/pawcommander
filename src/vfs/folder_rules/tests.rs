use super::*;
use crate::{
    operations::{Cancellation, Progress},
    result_history::Outcome,
    vfs::{
        protection::{Gate, Root as Protected},
        Location,
    },
};
use std::{collections::BTreeSet, fs, os::unix::fs::symlink, thread, time::Duration};

struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    profile: Profile,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("Inbox");
        fs::create_dir(&root).unwrap();
        let rule = Rule {
            folder: "Sorted".into(),
            ..Rule::default()
        };
        Self {
            _temp: temp,
            base,
            profile: Profile {
                path: root,
                rules: vec![rule],
            },
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.profile.path.join(name)
    }
    fn write(&self, name: &str) {
        fs::write(self.path(name), name).unwrap()
    }
    fn preview(&self) -> Preview {
        preview(self.profile.clone(), None, &Cancellation::default()).unwrap()
    }
    fn plan(&self) -> Plan {
        let p = self.preview();
        p.select(&(0..p.rows.len()).collect()).unwrap()
    }
    fn protected(&self) -> Protected {
        Protected::capture(
            Location::Local(self.profile.path.clone()),
            &mut Progress::default(),
        )
        .unwrap()
    }
}

#[test]
fn matching_intersects_all_filters_and_uses_first_enabled_rule() {
    let mut f = Fixture::new();
    let top = Rule {
        mask: "FICHÉ-?.*".into(),
        kind: Kind::Document,
        folder: "Reports".into(),
        min_bytes: "1024".into(),
        max_bytes: "1024".into(),
        min_hours: "12".into(),
        max_hours: "24".into(),
        ..Rule::default()
    };
    f.profile.rules.insert(0, top);
    let stamp = Stamp {
        id: Identity {
            dev: 1,
            inode: 3,
            birth: (20, 0),
        },
        bytes: 1024,
        modified: (20, 0),
        changed: (20, 0),
    };
    let filters = f.profile.compile().unwrap();
    let name = "fiche\u{301}-1.PDF";
    for (n, b, h, expected) in [
        (name, 1024, 12, 0),
        (name, 1024, 24, 0),
        (name, 1023, 18, 1),
        (name, 1025, 18, 1),
        (name, 1024, 11, 1),
        (name, 1024, 25, 1),
        ("fiché-12.pdf", 1024, 12, 1),
        ("fiché-1.jpg", 1024, 12, 1),
    ] {
        assert_eq!(
            first_match(&filters, n, &Stamp { bytes: b, ..stamp }, 20 + h * 3600),
            Some(expected)
        );
    }
    assert_eq!(first_match(&filters, name, &stamp, 19), None);
    f.profile.rules[0].enabled = false;
    assert_eq!(
        first_match(&f.profile.compile().unwrap(), name, &stamp, 20 + 3600 * 12),
        Some(1)
    );
}

#[test]
fn malformed_paths_cycles_and_bad_bounds_never_form_a_plan() {
    let mut f = Fixture::new();
    for invalid in [
        ".",
        "..",
        "../escape",
        "some/nested",
        "/Users",
        ".hidden",
        "bad:name",
        "bad\nname",
        " app ",
        "a\u{202e}txt",
        "",
    ] {
        f.profile.rules[0].folder = invalid.into();
        assert!(f.profile.validate().is_err(), "{invalid}");
    }
    f.profile.rules[0].folder = "OK".into();
    f.profile.rules[0].min_bytes = "4".into();
    for invalid in ["3", "-1", "18446744073709551616", "1kb"] {
        f.profile.rules[0].max_bytes = invalid.into();
        assert!(f.profile.validate().is_err());
    }
    f.profile.rules = vec![
        Rule {
            folder: "OK".into(),
            ..Rule::default()
        };
        MAX_RULES + 1
    ];
    assert!(f.profile.validate().is_err());
}

#[test]
fn downloads_moves_only_known_direct_files_once_and_keeps_all_content() {
    let mut f = Fixture::new();
    f.profile.rules = downloads();
    let names = [
        "photo.HEIC",
        "notes.pdf",
        "pack.tar.gz",
        "song.ogg",
        "clip.MOV",
        "setup.pkg",
    ];
    for name in names.into_iter().chain([
        "unknown.zzz",
        "busy.zip.crdownload",
        ".photo.jpg",
        "file.part",
        "~$draft.doc",
    ]) {
        f.write(name)
    }
    fs::create_dir(f.path("Other")).unwrap();
    f.write("Other/nested.txt");
    symlink(f.path("Other/nested.txt"), f.path("link.txt")).unwrap();
    fs::hard_link(f.path("Other/nested.txt"), f.path("alias.txt")).unwrap();
    let plan = f.plan();
    assert_eq!(plan.len(), names.len());
    let mut p = Progress::default();
    let mut moved = Vec::new();
    plan.execute(&mut p, |path| moved.push(path)).unwrap();
    assert_eq!(moved.len(), names.len());
    for (idx, name) in names.into_iter().enumerate() {
        let target = f.path(&f.profile.rules[idx].folder).join(name);
        assert_eq!(fs::read_to_string(target).unwrap(), name);
        assert_eq!(
            p.results.root_outcome(&Location::Local(f.path(name))),
            Some(Outcome::Completed)
        );
    }
    assert!(f.preview().rows.is_empty());
    assert_eq!(
        fs::read_to_string(f.path("link.txt")).unwrap(),
        "Other/nested.txt"
    );
    assert!(f.path("alias.txt").is_file());
}

#[test]
fn blocked_and_existing_targets_cannot_be_submitted_even_by_index() {
    let f = Fixture::new();
    f.write("example");
    symlink(&f.base, f.path("Sorted")).unwrap();
    let p = f.preview();
    assert_eq!(p.rows[0].destination, Destination::Blocked);
    assert!(p.select(&BTreeSet::from([0])).is_none());
    fs::remove_file(f.path("Sorted")).unwrap();
    fs::create_dir(f.path("Sorted")).unwrap();
    symlink("missing", f.path("Sorted/example")).unwrap();
    let p = f.preview();
    assert_eq!(p.rows[0].destination, Destination::Conflict);
    assert!(p.select(&BTreeSet::from([0])).is_none());
    assert!(p.select(&BTreeSet::from([1])).is_none());
    assert!(p.select(&BTreeSet::new()).is_none());
    assert!(f.path("Sorted/example").is_symlink());
}

#[test]
fn selection_cannot_expand_to_files_arriving_after_review() {
    let f = Fixture::new();
    f.write("a");
    f.write("b");
    let plan = f.preview().select(&BTreeSet::from([1])).unwrap();
    f.write("c");
    plan.execute(&mut Progress::default(), |_| {}).unwrap();
    assert!(f.path("Sorted/b").is_file() && f.path("a").is_file() && f.path("c").is_file());
}

#[test]
fn queue_rechecks_every_row_before_first_publication() {
    for mode in 0..4 {
        let f = Fixture::new();
        fs::create_dir(f.path("Sorted")).unwrap();
        f.write("a");
        f.write("b");
        let p = f.plan();
        match mode {
            0 => fs::write(f.path("b"), "new version").unwrap(),
            1 => f.write("Sorted/b"),
            2 => {
                fs::rename(f.path("Sorted"), f.path("Old")).unwrap();
                fs::create_dir(f.path("Sorted")).unwrap();
            }
            _ => {
                fs::rename(f.path("b"), f.path("Old")).unwrap();
                symlink(f.path("Old"), f.path("b")).unwrap();
            }
        }
        assert!(p.execute(&mut Progress::default(), |_| panic!()).is_err());
        assert!(f.path("a").is_file() && f.path("b").is_file() && !f.path("Sorted/a").exists());
    }
}

#[test]
fn watch_identity_rejects_replaced_root_and_symlinked_parents() {
    let f = Fixture::new();
    let before = f.preview();
    fs::rename(&f.profile.path, f.base.join("old")).unwrap();
    fs::create_dir(&f.profile.path).unwrap();
    assert!(preview(
        f.profile.clone(),
        Some(before.root),
        &Cancellation::default()
    )
    .is_err());
    let mut other = f.profile.clone();
    symlink(&f.base, f.base.join("symlink")).unwrap();
    other.path = f.base.join("symlink/Inbox");
    assert!(preview(other, None, &Cancellation::default()).is_err());
}

#[test]
fn protection_covers_creation_and_existing_category_before_any_mutation() {
    for existing in [false, true] {
        let f = Fixture::new();
        f.write("a");
        f.write("b");
        if existing {
            fs::create_dir(f.path("Sorted")).unwrap();
        }
        let plan = f.plan();
        let mut p = Progress::default();
        let events = Gate::attach(&mut p, &[f.protected()], false, || {});
        let path = f.path("Sorted");
        let responder = thread::spawn(move || {
            let request = events.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(request.hits.len(), 2);
            assert_eq!(path.exists(), existing);
            request.reply.send(false).unwrap();
        });
        assert!(matches!(
            plan.execute(&mut p, |_| panic!()),
            Err(TransferError::Cancelled)
        ));
        responder.join().unwrap();
        assert!(f.path("a").is_file() && f.path("b").is_file());
        assert_eq!(f.path("Sorted").exists(), existing);
    }
}

#[test]
fn approval_cannot_be_reused_after_substitution() {
    let f = Fixture::new();
    f.write("a");
    let plan = f.plan();
    let mut p = Progress::default();
    let events = Gate::attach(&mut p, &[f.protected()], false, || {});
    let path = f.path("a");
    let responder = thread::spawn(move || {
        let request = events.recv_timeout(Duration::from_secs(5)).unwrap();
        fs::write(path, "replacement").unwrap();
        request.reply.send(true).unwrap();
    });
    assert!(plan.execute(&mut p, |_| panic!()).is_err());
    responder.join().unwrap();
    assert_eq!(fs::read_to_string(f.path("a")).unwrap(), "replacement");
    assert!(!f.path("Sorted").exists());
}

#[test]
fn cancellation_and_races_between_rows_leave_partial_result_intact() {
    for cancel in [true, false] {
        let f = Fixture::new();
        f.write("a");
        f.write("b");
        let plan = f.plan();
        let mut p = Progress::default();
        let stop = p.cancellation();
        let result = plan.execute(&mut p, |_| {
            if cancel {
                stop.request()
            } else {
                f.write("Sorted/b")
            }
        });
        assert!(result.is_err());
        assert_eq!(matches!(result, Err(TransferError::Cancelled)), cancel);
        assert_eq!(
            p.results.root_outcome(&Location::Local(f.path("a"))),
            Some(Outcome::Completed)
        );
        assert_eq!(fs::read_to_string(f.path("Sorted/a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(f.path("b")).unwrap(), "b");
        if !cancel {
            assert_eq!(fs::read_to_string(f.path("Sorted/b")).unwrap(), "Sorted/b");
        }
    }
}

#[test]
fn cancelled_scan_and_pre_cancelled_job_do_not_create_output() {
    let f = Fixture::new();
    f.write("a");
    let mut p = Progress::default();
    let cancel = p.cancellation();
    cancel.request();
    assert!(preview(f.profile.clone(), None, &cancel).is_err());
    assert!(matches!(
        f.plan().execute(&mut p, |_| panic!()),
        Err(TransferError::Cancelled)
    ));
    assert!(!f.path("Sorted").exists() && f.path("a").exists());
}
