use super::*;
use std::{fs, os::unix::fs::symlink};

fn fixture() -> (tempfile::TempDir, Location, Location) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let card = Location::Local(dir.join("card"));
    let library = Location::Local(dir.join("library"));
    fs::create_dir_all(card.join("DCIM/100").path()).unwrap();
    fs::create_dir_all(library.path()).unwrap();
    for suffix in ["NEF", "jpg", "NEF.xmp"] {
        let name = format!("One.{suffix}");
        fs::write(card.join("DCIM/100").join(&name).path(), name).unwrap();
    }
    (temp, card, library)
}
fn plan(card: &Location, library: &Location, event: &str) -> Plan {
    prepare(
        card.clone(),
        library.clone(),
        event.into(),
        &mut Progress::default(),
    )
    .unwrap()
}

#[test]
fn card_import_verifies_a_complete_set_and_finds_it_after_renaming_source_and_library() {
    let (_temp, card, library) = fixture();
    let preview = plan(&card, &library, "Field day");
    assert_eq!(preview.new, 1);
    assert_eq!(preview.rows.len(), 1);
    let row = &preview.rows[0];
    assert!(row.file_date && row.unknown_camera);
    assert!(
        row.destination.starts_with("Field day") && row.destination.ends_with("Unknown camera")
    );
    let output = library.join(&row.destination);
    assert!(!output.path().exists());
    let mut progress = Progress::default();
    preview.apply(&mut progress).unwrap();
    assert!(progress.copy_verification());
    let rerun = plan(&card, &library, "Field day");
    assert_eq!((rerun.new, rerun.duplicates), (0, 1));
    for suffix in ["NEF", "jpg", "NEF.xmp"] {
        let name = format!("One.{suffix}");
        let source = card.join("DCIM/100").join(&name);
        assert_eq!(fs::read(source.path()).unwrap(), name.as_bytes());
        assert_eq!(
            fs::read(output.join(&name).path()).unwrap(),
            name.as_bytes()
        );
        fs::rename(source.path(), card.join(format!("Renamed.{suffix}")).path()).unwrap();
        fs::rename(
            output.join(&name).path(),
            library.join(format!("archive-{suffix}.data")).path(),
        )
        .unwrap();
    }
    let fresh = plan(&card, &library, "Other");
    assert_eq!((fresh.new, fresh.duplicates), (0, 1));
    assert!(!fresh.ready());
    assert!(fresh.apply(&mut Progress::default()).is_err());
    assert!(!library.join("Other").path().exists());
}

#[test]
fn card_import_skips_partial_matches_and_never_uses_an_xmp_as_an_image_id() {
    let (_temp, card, library) = fixture();
    fs::write(library.join("prior").path(), b"One.NEF").unwrap();
    fs::write(card.join("Two.jpg").path(), b"Two.jpg").unwrap();
    fs::write(card.join("Two.XMP").path(), b"One.NEF.xmp").unwrap();
    let view = plan(&card, &library, "Day");
    assert_eq!(view.new, 1);
    assert_eq!(view.rows[1].status, Status::Partial);
    let output = library.join(&view.rows[0].destination);
    view.apply(&mut Progress::default()).unwrap();
    assert!(output.join("Two.jpg").path().is_file());
    assert!(!output.join("One.jpg").path().exists());
    assert_eq!(fs::read(library.join("prior").path()).unwrap(), b"One.NEF");
}

#[test]
fn card_import_prefers_two_images_to_one_with_more_sidecars() {
    let (_temp, card, library) = fixture();
    for (name, data) in [
        ("A.JPG", "shared jpeg"),
        ("A.XMP", "a"),
        ("A.JPG.XMP", "b"),
        ("B.JPG", "shared jpeg"),
        ("B.NEF", "unique raw"),
    ] {
        fs::write(card.join(name).path(), data).unwrap();
    }
    let view = plan(&card, &library, "Day");
    let pair = view.rows.iter().find(|row| row.choice.stem == "B").unwrap();
    assert_eq!(pair.status, Status::New);
    assert_eq!(
        view.rows
            .iter()
            .find(|row| row.choice.stem == "A")
            .unwrap()
            .status,
        Status::Duplicate
    );
    let dir = library.join(&pair.destination);
    view.apply(&mut Progress::default()).unwrap();
    assert_eq!(fs::read(dir.join("B.NEF").path()).unwrap(), b"unique raw");
    assert_eq!(fs::read(dir.join("B.JPG").path()).unwrap(), b"shared jpeg");
    assert!(!dir.join("A.JPG").path().exists());
    assert_eq!(fs::read(card.join("A.JPG.XMP").path()).unwrap(), b"b");
    assert_eq!(plan(&card, &library, "Day").new, 0);
}

#[test]
fn card_import_distinguishes_same_size_images_and_deduplicates_before_copy() {
    let (_temp, card, library) = fixture();
    fs::write(card.join("Renamed.jpg").path(), b"One.jpg").unwrap();
    fs::write(card.join("Other.jpg").path(), b"Two.jpg").unwrap();
    fs::write(card.join("orphan.xmp").path(), b"unpaired").unwrap();
    let view = plan(&card, &library, "Day");
    assert_eq!((view.new, view.duplicates), (2, 1));
    assert!(view.rows.iter().any(|row| row.status == Status::Ambiguous));
    view.apply(&mut Progress::default()).unwrap();
    let again = plan(&card, &library, "Day");
    assert_eq!((again.new, again.duplicates), (0, 3));
}

#[test]
fn card_import_never_merges_with_another_set_or_uses_a_link() {
    let (temp, card, library) = fixture();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("foreign.NEF"), b"outside").unwrap();
    symlink(&outside, card.join("other").path()).unwrap();
    symlink(&outside, library.join("Alias").path()).unwrap();
    let view = plan(&card, &library, "Alias");
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].status, Status::Conflict);
    assert!(view.apply(&mut Progress::default()).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    let output = library.join(&plan(&card, &library, "New").rows[0].destination);
    fs::create_dir_all(output.path()).unwrap();
    fs::write(output.join("One.dng").path(), b"prior").unwrap();
    let view = plan(&card, &library, "New");
    assert_eq!(view.rows[0].status, Status::Conflict);
    assert!(!view.ready());
    assert_eq!(fs::read(output.join("One.dng").path()).unwrap(), b"prior");
}

#[test]
fn card_import_rejects_stale_reviews_before_any_file_or_directory_is_created() {
    for change in 0..5 {
        let (_temp, card, library) = fixture();
        let view = plan(&card, &library, "Trip");
        let mut progress = Progress::default();
        match change {
            0 => fs::write(card.join("DCIM/100/One.jpg").path(), b"changed original").unwrap(),
            1 => fs::write(library.join("previous.raw").path(), b"One.NEF").unwrap(),
            2 => fs::write(card.join("DCIM/100/One.XMP").path(), b"late companion").unwrap(),
            3 => {
                fs::rename(library.path(), library.path().with_file_name("previous")).unwrap();
                fs::create_dir(library.path()).unwrap();
            }
            _ => progress.cancellation().request(),
        }
        assert!(view.apply(&mut progress).is_err());
        assert!(!library.join("Trip").path().exists());
    }
}

#[test]
fn card_import_rejects_nested_folders_and_unsafe_event_names() {
    let (_temp, card, library) = fixture();
    for name in [
        "",
        "..",
        ".Hidden",
        "../out",
        "a/b",
        "a:b",
        " a",
        "a\n",
        "a\u{202e}jpg",
    ] {
        assert!(!valid_event(name));
        assert!(prepare(
            card.clone(),
            library.clone(),
            name.into(),
            &mut Progress::default()
        )
        .is_err());
    }
    for (from, to) in [
        (card.clone(), card.clone()),
        (card.clone(), card.join("DCIM")),
        (card.join("DCIM"), card.clone()),
    ] {
        assert!(prepare(from, to, "Day".into(), &mut Progress::default()).is_err());
    }
}

#[test]
fn card_import_honors_protected_destination_before_creating_the_event() {
    use crate::vfs::protection::{Change, Gate, Root};
    let (_temp, card, library) = fixture();
    let mut progress = Progress::default();
    let root = Root::from_saved(library.clone(), library.clone()).unwrap();
    let view = plan(&card, &library, "Day");
    let rx = Gate::attach(&mut progress, &[root], false, || {});
    let worker = std::thread::spawn(move || view.apply(&mut progress));
    let request = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(request.hits.len(), 1);
    assert!(matches!(&request.hits[0].change,Change::Create(path) if path==&library.join("Day")));
    request.reply.send(false).unwrap();
    assert!(matches!(
        worker.join().unwrap(),
        Err(TransferError::Cancelled)
    ));
    assert_eq!(fs::read_dir(library.path()).unwrap().count(), 0);
    assert_eq!(
        fs::read_dir(card.join("DCIM/100").path()).unwrap().count(),
        3
    );
}

#[test]
fn card_import_uses_real_exif_and_preserves_every_original_byte() {
    let (_temp, card, library) = fixture();
    let jpeg = crate::preview::photo_fixture();
    let input = card.join("DCIM/100/One.jpg");
    fs::write(input.path(), &jpeg).unwrap();
    let preview = plan(&card, &library, "Camp");
    let row = &preview.rows[0];
    assert!(!row.file_date && !row.unknown_camera);
    assert_eq!(row.destination, Path::new("Camp/2026-01-02/Paw Labs PC-70"));
    let target = library.join(&row.destination).join("One.jpg");
    preview.apply(&mut Progress::default()).unwrap();
    assert_eq!(fs::read(input.path()).unwrap(), jpeg);
    assert_eq!(fs::read(target.path()).unwrap(), jpeg);
}

#[test]
fn card_import_two_distinct_images_with_the_same_name_never_overwrite_each_other() {
    let (_temp, card, library) = fixture();
    let first = crate::preview::photo_fixture();
    fs::write(card.join("DCIM/100/One.jpg").path(), &first).unwrap();
    let mut second = first.clone();
    second.extend_from_slice(b"another exposure");
    fs::write(card.join("One.jpg").path(), second).unwrap();
    let view = plan(&card, &library, "Trip");
    assert_eq!((view.new, view.duplicates), (1, 0));
    assert_eq!(view.rows[1].status, Status::Conflict);
    let output = library.join(&view.rows[0].destination).join("One.jpg");
    view.apply(&mut Progress::default()).unwrap();
    assert_eq!(fs::read(output.path()).unwrap(), first);
}

#[test]
fn card_import_verifies_companions_after_staging() {
    for on_card in [false, true] {
        let (_temp, card, library) = fixture();
        let review = plan(&card, &library, "Trip");
        let target = library.join(&review.rows[0].destination);
        let source = card.join("DCIM/100");
        let extra = if on_card {
            source.join("One.XMP")
        } else {
            target.join("One.jpg.xmp")
        };
        let check = target.clone();
        let late = extra.clone();
        let mut progress = Progress::default();
        progress.cancellation().set_checkpoint(move || {
            if check.path().is_dir()
                && !late.path().exists()
                && fs::read_dir(check.path())
                    .unwrap()
                    .any(|entry| entry.unwrap().path().is_dir())
            {
                fs::write(late.path(), b"keep this").unwrap();
            }
            false
        });
        assert!(review.apply(&mut progress).is_err());
        assert_eq!(fs::read(extra.path()).unwrap(), b"keep this");
        assert_eq!(fs::read(source.join("One.NEF").path()).unwrap(), b"One.NEF");
        assert_eq!(
            fs::read_dir(target.path()).unwrap().count(),
            usize::from(!on_card)
        );
    }
}

#[test]
fn card_import_ignores_transfer_remnants_but_detects_renamed_library_files() {
    let (_temp, card, library) = fixture();
    let remnants = library.join("Prior/.pawcommander-transfer-3-7-0");
    fs::create_dir_all(remnants.path()).unwrap();
    fs::write(remnants.join("member-0").path(), b"One.jpg").unwrap();
    fs::write(remnants.join("member-1").path(), b"One.NEF").unwrap();
    let preview = plan(&card, &library, "Trip");
    assert_eq!((preview.new, preview.duplicates), (1, 0));
    assert_eq!(preview.rows[0].status, Status::New);
    fs::rename(
        remnants.path(),
        library.join("Prior/.pawcommander-transfer-backup").path(),
    )
    .unwrap();
    let after = plan(&card, &library, "Trip");
    assert_eq!((after.new, after.duplicates), (0, 1));
}
