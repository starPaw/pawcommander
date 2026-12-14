use super::*;
use crate::{
    conflict::{Answer, Decision},
    fs_ops::TransferKind,
    vfs::{
        self,
        protection::{Gate, Root},
    },
};
use std::os::unix::{
    ffi::OsStringExt,
    fs::{symlink, FileExt},
};

const OLD: &[u8] = b"first revision\x00\xff";
const NEW: &[u8] = b"second revision\x01";

struct Fixture {
    _temp: tempfile::TempDir,
    folder: Location,
    target: Location,
    input: Location,
    versions: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let folder = Location::Local(base.join("destination"));
        fs::create_dir(folder.path()).unwrap();
        let target = folder.join("item.bin");
        let input = Location::Local(base.join("item.bin"));
        fs::write(target.path(), OLD).unwrap();
        fs::write(input.path(), NEW).unwrap();
        Self {
            _temp: temp,
            folder,
            target,
            input,
            versions: base.join("versions-v1"),
        }
    }

    fn perform(
        &self,
        kind: TransferKind,
        resume: bool,
    ) -> Result<vfs::TransferSummary, vfs::TransferFailure> {
        let mut progress = Progress::default();
        if resume {
            progress.resume_directory = Some(self.versions.with_file_name("recovery"));
        }
        run(
            true,
            Some(self.versions.clone()),
            progress.cancellation(),
            || {
                vfs::transfer_with_conflicts(
                    std::slice::from_ref(&self.input),
                    &self.folder,
                    kind,
                    &mut progress,
                    |_| {
                        Ok(Answer {
                            decision: Decision::Replace,
                            apply_to_group: false,
                        })
                    },
                    |_, _| {},
                )
            },
        )
    }

    fn history(&self) -> Vec<Row> {
        scan(
            &self.versions,
            30,
            crate::result_history::now(),
            Some(&[]),
            &mut Progress::default(),
        )
        .unwrap()
        .rows
    }

    fn snapshot(&self) -> Row {
        run(
            true,
            Some(self.versions.clone()),
            Cancellation::default(),
            || drop(before_replace(&self.target).unwrap().unwrap()),
        );
        self.history().pop().unwrap()
    }
}

#[test]
fn versions_cover_copy_move_and_resumable_publication_without_recursion() {
    for (kind, resume) in [
        (TransferKind::Copy, false),
        (TransferKind::Copy, true),
        (TransferKind::Move, false),
    ] {
        let f = Fixture::new();
        assert_eq!(f.perform(kind, resume).unwrap().completed, 1);
        assert_eq!(fs::read(f.target.path()).unwrap(), NEW);
        assert_eq!(f.input.path().exists(), kind == TransferKind::Copy);
        let rows = f.history();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].digest, <[u8; 32]>::from(Sha256::digest(OLD)));
        restore(&f.versions, &rows[0], &f.target, &mut Progress::default()).unwrap();
        assert_eq!(fs::read(f.target.path()).unwrap(), OLD);
        let current = f.history();
        assert_eq!(current.len(), 2);
        assert!(current
            .iter()
            .any(|entry| entry.digest == <[u8; 32]>::from(Sha256::digest(NEW))));
        assert_eq!(fs::read_dir(f.folder.path()).unwrap().count(), 1);
    }
}

#[test]
fn versioning_disabled_skips_storage_and_unavailable_storage_prevents_a_move() {
    let f = Fixture::new();
    assert!(before_replace(&f.target).unwrap().is_none());
    assert!(!f.versions.exists());
    fs::write(&f.versions, b"unrelated private file").unwrap();
    assert!(f.perform(TransferKind::Move, false).is_err());
    assert_eq!(fs::read(&f.versions).unwrap(), b"unrelated private file");
    assert_eq!(fs::read(f.target.path()).unwrap(), OLD);
    assert_eq!(fs::read(f.input.path()).unwrap(), NEW);
    assert!(run(true, None, Cancellation::default(), || before_replace(
        &f.target
    ))
    .is_err());
}

#[test]
fn version_capture_cancellation_cleans_only_its_draft() {
    let f = Fixture::new();
    let data = vec![42; 384 * 1024];
    fs::write(f.target.path(), &data).unwrap();
    let folder = f.versions.clone();
    let cancel = Cancellation::at_checkpoint(move || {
        fs::read_dir(&folder).is_ok_and(|mut entries| {
            entries.any(|entry| {
                entry.is_ok_and(|file| {
                    file.file_name().to_string_lossy().starts_with(".pending-")
                        && file.metadata().is_ok_and(|m| m.len() > 0)
                })
            })
        })
    });
    let result = run(true, Some(f.versions.clone()), cancel, || {
        before_replace(&f.target)
    });
    assert!(matches!(result, Err(TransferError::Cancelled)));
    assert_eq!(fs::read(f.target.path()).unwrap(), data);
    assert_eq!(fs::read_dir(&f.versions).unwrap().count(), 0);
}

#[test]
fn version_payload_corruption_blocks_restore_and_expiry() {
    let f = Fixture::new();
    let row = f.snapshot();
    let path = f.versions.join(format!("v1-{}.pawversion", row.id));
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .write_at(b"X", 0)
        .unwrap();
    fs::write(f.target.path(), NEW).unwrap();
    assert!(restore(&f.versions, &row, &f.target, &mut Progress::default()).is_err());
    assert_eq!(fs::read(f.target.path()).unwrap(), NEW);
    let expired = scan(
        &f.versions,
        7,
        row.created + 86_400 * 8,
        Some(&[]),
        &mut Progress::default(),
    )
    .unwrap();
    assert_eq!((expired.expired, expired.skipped), (0, 1));
    assert!(path.exists());
}

#[test]
fn version_expiry_checks_age_ownership_integrity_links_and_protected_storage() {
    let f = Fixture::new();
    let row = f.snapshot();
    let file = f.versions.join(format!("v1-{}.pawversion", row.id));
    let foreign = f.versions.join("v1-1-2-3.pawversion");
    fs::write(&foreign, b"foreign").unwrap();
    let link = f.versions.join("v1-2-3-4.pawversion");
    symlink(f.input.path(), &link).unwrap();
    fs::hard_link(f.target.path(), f.versions.join("v1-3-4-5.pawversion")).unwrap();
    let end = row.created + 7 * 86_400;
    let check = |at, rules: Option<&[Root]>| {
        scan(&f.versions, 7, at, rules, &mut Progress::default()).unwrap()
    };
    assert_eq!(check(end - 1, Some(&[])).rows.len(), 1);
    let root = Location::Local(f.versions.clone());
    let protection = [Root::from_saved(root.clone(), root).unwrap()];
    assert!(check(end, Some(&protection)).pruning_paused);
    assert!(check(end, None).pruning_paused);
    assert!(file.exists());
    let expired = check(end, Some(&[]));
    assert_eq!((expired.expired, expired.skipped), (1, 3));
    assert!(!file.exists());
    assert!(link.is_symlink());
    assert_eq!(fs::read(f.target.path()).unwrap(), OLD);
    assert_eq!(fs::read(&foreign).unwrap(), b"foreign");
    assert_eq!(fs::read(f.input.path()).unwrap(), NEW);
}

#[test]
fn versions_do_not_follow_substituted_store_or_restore_over_a_link() {
    let f = Fixture::new();
    symlink(f.folder.path(), &f.versions).unwrap();
    assert!(f.perform(TransferKind::Copy, false).is_err());
    assert_eq!(fs::read(f.target.path()).unwrap(), OLD);
    assert_eq!(fs::read_dir(f.folder.path()).unwrap().count(), 1);
    fs::remove_file(&f.versions).unwrap();
    let row = f.snapshot();
    fs::remove_file(f.target.path()).unwrap();
    symlink(f.input.path(), f.target.path()).unwrap();
    assert!(restore(&f.versions, &row, &f.target, &mut Progress::default()).is_err());
    assert!(f.target.path().is_symlink());
    assert_eq!(fs::read(f.input.path()).unwrap(), NEW);
}

#[test]
fn version_restore_requires_fresh_approval_and_never_uses_an_alternate_target() {
    let f = Fixture::new();
    let row = f.snapshot();
    fs::write(f.target.path(), NEW).unwrap();
    let mut progress = Progress::default();
    let root = Root::from_saved(f.folder.clone(), f.folder.clone()).unwrap();
    let requests = Gate::attach(&mut progress, &[root], false, || {});
    let response = std::thread::spawn(move || {
        let request = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(request.hits.len(), 1);
        request.reply.send(false).unwrap();
    });
    let result = restore(&f.versions, &row, &f.target, &mut progress);
    response.join().unwrap();
    assert!(matches!(result, Err(TransferError::Cancelled)));
    assert!(restore(&f.versions, &row, &f.input, &mut Progress::default()).is_err());
    assert_eq!(fs::read(f.target.path()).unwrap(), NEW);
    assert_eq!(f.history(), vec![row]);
}

#[test]
fn version_manifest_preserves_non_utf8_names_without_creating_them_on_apfs() {
    let f = Fixture::new();
    let original = f
        .folder
        .join(std::ffi::OsString::from_vec(b"binary-\xff".to_vec()));
    let store = Store::open(&f.versions, true).unwrap().unwrap();
    let (row, file) = store
        .capture(
            &original,
            Correspondence::parent(&f.folder).unwrap(),
            OLD.len() as u64,
            &mut &OLD[..],
            &Cancellation::default(),
        )
        .unwrap();
    drop(file);
    assert_eq!(row.target, original);
    assert_eq!(f.history(), vec![row]);
}

#[test]
fn versions_preserve_native_names_and_recreate_an_absent_file_without_a_snapshot_loop() {
    let mut f = Fixture::new();
    let original = f.folder.join("Žluťoučký — файл\n2026.bin");
    fs::rename(f.target.path(), original.path()).unwrap();
    f.target = original;
    let row = f.snapshot();
    assert_eq!(row.target, f.target);
    fs::remove_file(f.target.path()).unwrap();
    restore(&f.versions, &row, &f.target, &mut Progress::default()).unwrap();
    assert_eq!(fs::read(f.target.path()).unwrap(), OLD);
    assert_eq!(f.history().len(), 1);
}

#[test]
fn versions_cover_sync_replacement_and_reject_non_regular_destinations() {
    let f = Fixture::new();
    let source = Location::Local(f.versions.with_file_name("sync-source"));
    fs::create_dir(source.path()).unwrap();
    fs::write(source.join("item.bin").path(), b"a different file for sync").unwrap();
    let mut progress = Progress::default();
    let plan = vfs::SyncPlan::build(
        [source, f.folder.clone()],
        false,
        vfs::Exclusions::default(),
        &mut progress,
    )
    .unwrap();
    assert_eq!(plan.replacements, 1);
    let report = run(
        true,
        Some(f.versions.clone()),
        progress.cancellation(),
        || plan.apply(&mut progress),
    );
    report.result.unwrap();
    assert_eq!(f.history().len(), 1);
    assert_eq!(f.history()[0].digest, <[u8; 32]>::from(Sha256::digest(OLD)));
    assert!(run(
        true,
        Some(f.versions.clone()),
        Cancellation::default(),
        || before_replace(&f.folder)
    )
    .is_err());
}

#[test]
fn versioning_rejects_recursive_capture_of_its_own_container() {
    let fixture = Fixture::new();
    let row = fixture.snapshot();
    let file = Location::Local(fixture.versions.join(format!("v1-{}.pawversion", row.id)));
    assert!(run(
        true,
        Some(fixture.versions.clone()),
        Cancellation::default(),
        || before_replace(&file)
    )
    .is_err());
    assert_eq!(fixture.history(), vec![row]);
}

#[test]
fn versioning_checks_held_bytes_before_publishing_and_restores_a_concurrently_changed_destination()
{
    use crate::vfs::transfer::publish_checked_replacement;
    let f = Fixture::new();
    let stage = f.folder.join("private-stage");
    fs::create_dir(stage.path()).unwrap();
    // Simulate an external writer immediately before the backup rename. The
    // callback intentionally ignores metadata so only the saved digest can help.
    let mut preserve = false;
    let result = run(
        true,
        Some(f.versions.clone()),
        Cancellation::default(),
        || {
            publish_checked_replacement(
                &f.input,
                &f.target,
                &stage,
                &mut preserve,
                |source, backup| {
                    fs::write(source.path(), vec![1; OLD.len()]).unwrap();
                    rename_for_publication(source, backup)
                },
                |_| Ok(()),
            )
        },
    );
    assert!(result.is_err());
    assert!(!preserve);
    assert_eq!(fs::read(f.target.path()).unwrap(), vec![1; OLD.len()]);
    assert_eq!(fs::read(f.input.path()).unwrap(), NEW);
    assert!(!stage.join("previous").path().exists());
}
