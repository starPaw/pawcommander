use super::*;
use crate::{
    operations::{Progress, TransferError},
    vfs::Location,
};
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
};

fn template(name: &str, body: &str) -> Template {
    Template {
        name: name.into(),
        rules: body.into(),
    }
}
fn fixture() -> (tempfile::TempDir, Location) {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().canonicalize().unwrap().join("docs");
    fs::create_dir(&folder).unwrap();
    (temp, Location::Local(folder))
}
fn run(folder: &Location, rules: &str) -> Report {
    check(
        folder.clone(),
        template("Demo", rules),
        &mut Progress::default(),
    )
    .unwrap()
}
fn statuses(report: &Report) -> Vec<Status> {
    report.rows.iter().map(|row| row.status).collect()
}

#[test]
fn document_check_template_round_trip_update_and_delete_are_independent() {
    let mut library = Library::default();
    let a = template("Léto", "Receipt | bills/receipt-?.pdf\ninvoice*.pdf");
    let b = template("Office", "*.odt");
    assert_eq!(library.save(None, a.clone()), Ok(0));
    assert_eq!(library.save(None, b.clone()), Ok(1));
    assert_eq!(
        library.save(None, template("LE\u{301}TO", "else")),
        Err(Problem::Duplicate)
    );
    let persisted = ron::to_string(&library).unwrap();
    let mut restored: Library = ron::from_str(&persisted).unwrap();
    restored = restored.validated();
    assert_eq!(restored, library);
    assert_eq!(restored.selected(), Some(1));
    assert_eq!(restored.save(Some(1), template("Work", "project/*")), Ok(1));
    assert_eq!(restored.items()[0], a);
    restored.remove(1);
    assert_eq!(restored.selected(), Some(0));
    restored.remove(0);
    assert!(restored.items().is_empty() && restored.selected().is_none());
    assert_eq!(library.items()[1], b);
    for id in library.items().len()..MAX_TEMPLATES {
        assert_eq!(
            library.save(None, template(&format!("Set {id}"), "file.txt")),
            Ok(id)
        );
    }
    assert_eq!(
        library.save(None, template("Too many", "file.txt")),
        Err(Problem::Full)
    );
    assert_eq!(library.save(Some(1), template("Updated", "new.txt")), Ok(1));
}

#[test]
fn document_check_invalid_saved_rows_and_templates_do_not_hide_valid_entries() {
    let good = template("Keep", "ID | copy/passport.pdf");
    let library = Library {
        templates: vec![template("Bad", "../outside"), good.clone(), good.clone()],
        selected: 1,
    }
    .validated();
    assert_eq!(library.items(), &[good]);
    assert_eq!(library.selected(), Some(0));
    for body in [
        "./a",
        "/file",
        "sub//file",
        "A | folder/",
        "A | b|c",
        "|a",
        "a/*/file",
        "a\\b",
        "a\0b",
        "../bad",
        "sub/../bad",
        "d?/name",
        "a:b",
        "a\u{202e}jpg",
    ] {
        assert_eq!(
            template("Name", &format!("ok.pdf\n\n{body}")).validate_rules(),
            Err(Problem::Invalid(3))
        );
    }
    assert_eq!(template("Any", " \n").validate_rules(), Err(Problem::Empty));
    assert_eq!(
        template("Any", &"a\n".repeat(MAX_RULES + 1)).validate_rules(),
        Err(Problem::Limit)
    );
    assert_eq!(
        template("Any", &"a".repeat(MAX_BYTES + 1)).validate_rules(),
        Err(Problem::Limit)
    );
    assert!(template("Any", "A | literal[0]?.pdf\r\n\nfolder/doc*.docx")
        .validate_rules()
        .is_ok());
}

#[test]
fn document_check_reports_every_requirement_and_preserves_input() {
    let (temp, folder) = fixture();
    fs::create_dir(folder.join("sub").path()).unwrap();
    let input = folder.join("sub/Průkaz.PDF");
    fs::write(input.path(), b"identity").unwrap();
    for file in ["receipt-1.pdf", "receipt-2.pdf"] {
        fs::write(folder.join(file).path(), file).unwrap();
    }
    let outside = temp.path().join("outside.pdf");
    fs::write(&outside, b"external").unwrap();
    symlink(&outside, folder.join("bank.pdf").path()).unwrap();
    let before = fs::metadata(input.path()).unwrap();
    let report=run(&folder,"Identity | sub/pru\u{30a}kaz.pdf\nLicense | absent.txt\nReceipt | receipt-?.pdf\n\nBank | bank.pdf");
    assert_eq!(
        statuses(&report),
        [
            Status::Present,
            Status::Missing,
            Status::Ambiguous,
            Status::Unavailable
        ]
    );
    assert_eq!(report.rows[0].title, "Identity");
    assert_eq!(report.rows[2].count, 2);
    assert_eq!(report.rows[2].names, ["receipt-1.pdf", "receipt-2.pdf"]);
    assert_eq!(report.rows[3].line, 5);
    assert!(report.rows[3].reason().is_some());
    for status in Status::ALL {
        assert_eq!(report.count(status), 1);
    }
    let after = fs::metadata(input.path()).unwrap();
    assert_eq!(
        (before.ino(), before.mtime(), before.mtime_nsec()),
        (after.ino(), after.mtime(), after.mtime_nsec())
    );
    assert_eq!(fs::read(input.path()).unwrap(), b"identity");
    assert_eq!(fs::read(&outside).unwrap(), b"external");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 4);
}

#[test]
fn document_check_distinguishes_unavailable_parent_missing_parent_and_folders() {
    let (temp, folder) = fixture();
    let other = temp.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("doc.pdf"), b"unrelated").unwrap();
    fs::create_dir(folder.join("folder.pdf").path()).unwrap();
    symlink(&other, folder.join("redirect").path()).unwrap();
    symlink(temp.path().join("gone"), folder.join("broken").path()).unwrap();
    fs::write(folder.join("ok").path(), b"ok").unwrap();
    let report = run(
        &folder,
        "redirect/doc.pdf\nmissing/doc.pdf\nfolder.pdf\nbroken\nok",
    );
    assert_eq!(
        statuses(&report),
        [
            Status::Unavailable,
            Status::Missing,
            Status::Unavailable,
            Status::Unavailable,
            Status::Present
        ]
    );
    for root in [
        folder.join("redirect"),
        folder.join("gone"),
        folder.join("ok"),
    ] {
        let report = run(&root, "one.pdf\ntwo.pdf");
        assert_eq!(report.count(Status::Unavailable), 2);
        assert_eq!(report.count(Status::Missing), 0);
    }
}

#[test]
fn document_check_unreadable_file_does_not_hide_another_readable_requirement() {
    let (_temp, folder) = fixture();
    let private = folder.join("closed.txt");
    fs::write(private.path(), b"private").unwrap();
    fs::write(folder.join("normal.txt").path(), b"normal").unwrap();
    fs::set_permissions(private.path(), fs::Permissions::from_mode(0o000)).unwrap();
    let access = fs::File::open(private.path()).is_ok();
    let report = run(&folder, "closed.txt\nnormal.txt");
    fs::set_permissions(private.path(), fs::Permissions::from_mode(0o600)).unwrap();
    let expected = if access {
        Status::Present
    } else {
        Status::Unavailable
    };
    assert_eq!(statuses(&report), [expected, Status::Present]);
}

#[test]
fn document_check_wildcards_are_scoped_and_overlapping_rules_are_independent() {
    let (_temp, folder) = fixture();
    fs::create_dir(folder.join("sub").path()).unwrap();
    fs::write(folder.join("sub/a.txt").path(), b"local").unwrap();
    for number in 0..10 {
        fs::write(folder.join(format!("Photo {number}.JPG")).path(), [number]).unwrap();
    }
    let report = run(&folder, "*.txt\nsub/?.txt\nsub/a.*\nsub/A.TXT\nPhoto *.jpg");
    assert_eq!(report.count(Status::Missing), 1);
    assert_eq!(report.count(Status::Present), 3);
    assert_eq!(report.rows[4].count, 10);
    assert_eq!(report.rows[4].names.len(), 5);
    fs::remove_file(folder.join("sub/a.txt").path()).unwrap();
    assert_eq!(run(&folder, "sub/?.txt").rows[0].status, Status::Missing);
}

#[test]
fn document_check_cancel_does_not_produce_a_partial_report() {
    let (_temp, folder) = fixture();
    let mut progress = Progress::default();
    progress.cancellation().request();
    assert!(matches!(
        check(folder, template("Trial", "*.txt"), &mut progress),
        Err(TransferError::Cancelled)
    ));
}

#[test]
fn document_check_rechecks_nested_folders_and_missing_paths_after_later_groups() {
    let (_temp, folder) = fixture();
    for dir in ["a", "b", "c", "z"] {
        fs::create_dir(folder.join(dir).path()).unwrap();
    }
    for file in ["a/report.pdf", "c/one.txt", "c/two.txt", "z/keep.pdf"] {
        fs::write(folder.join(file).path(), file).unwrap();
    }
    let rules = "a/report.pdf\nb/missing/file.pdf\nc/*.txt\nz/keep.pdf";
    let report = scan::check_groups(
        folder.clone(),
        template("Demo", rules),
        &mut Progress::default(),
        |path| {
            if path == std::path::Path::new("z") {
                fs::remove_file(folder.join("a/report.pdf").path()).unwrap();
                fs::create_dir(folder.join("b/missing").path()).unwrap();
                fs::write(folder.join("b/missing/file.pdf").path(), b"new").unwrap();
                fs::remove_file(folder.join("c/two.txt").path()).unwrap();
            }
        },
    )
    .unwrap();
    assert_eq!(
        statuses(&report),
        [
            Status::Unavailable,
            Status::Unavailable,
            Status::Unavailable,
            Status::Present
        ]
    );
    for row in &report.rows[..3] {
        assert!(row.reason().is_some() && row.count == 0 && row.names.is_empty());
    }
    assert_eq!(
        statuses(&run(&folder, rules)),
        [
            Status::Missing,
            Status::Present,
            Status::Present,
            Status::Present
        ]
    );
}

#[test]
fn document_check_rechecks_single_matches_even_if_the_parent_did_not_change() {
    let (_temp, folder) = fixture();
    for dir in ["a", "z"] {
        fs::create_dir(folder.join(dir).path()).unwrap();
    }
    for file in ["a/invoice.txt", "a/keep.txt"] {
        fs::write(folder.join(file).path(), b"first").unwrap();
    }
    let rules = "a/invoice.txt\na/keep.txt\nz/absent.txt";
    let report = scan::check_groups(
        folder.clone(),
        template("Demo", rules),
        &mut Progress::default(),
        |path| {
            if path == std::path::Path::new("z") {
                fs::write(folder.join("a/invoice.txt").path(), b"new contents").unwrap();
            }
        },
    )
    .unwrap();
    assert_eq!(
        statuses(&report),
        [Status::Unavailable, Status::Present, Status::Missing]
    );
    assert!(report.rows[0].reason().is_some());
}

#[test]
fn document_check_late_top_level_link_does_not_hide_unaffected_siblings() {
    let (temp, folder) = fixture();
    fs::create_dir(folder.join("z").path()).unwrap();
    fs::write(folder.join("z/keep.pdf").path(), b"keep").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file.pdf"), b"unrelated").unwrap();
    let report = scan::check_groups(
        folder.clone(),
        template("Demo", "a/file.pdf\nz/keep.pdf"),
        &mut Progress::default(),
        |path| {
            if path == std::path::Path::new("z") {
                symlink(&outside, folder.join("a").path()).unwrap();
            }
        },
    )
    .unwrap();
    assert_eq!(statuses(&report), [Status::Unavailable, Status::Present]);
    assert!(report.rows[0].reason().is_some() && report.rows[0].names.is_empty());
    assert_eq!(fs::read(outside.join("file.pdf")).unwrap(), b"unrelated");
}
