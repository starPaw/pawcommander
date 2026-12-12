use super::*;
use crate::{result_history::Outcome, vfs::compare::MAX_ENTRIES};
use std::{fs, os::unix::fs::symlink};

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("projects");
    fs::create_dir(&root).unwrap();
    (temp, root)
}

fn cargo(project: &Path) {
    fs::create_dir_all(project.join("target/debug/deps")).unwrap();
    fs::write(project.join("Cargo.toml"), "[workspace]").unwrap();
    fs::write(project.join("target/.rustc_info.json"), "{}").unwrap();
    fs::write(project.join("target/debug/deps/build.bin"), vec![7; 16384]).unwrap();
}

fn inspect(root: &Path) -> Scan {
    scan(&Location::Local(root.into()), &mut Progress::default()).unwrap()
}

fn plan(root: &Path) -> Plan {
    let scan = inspect(root);
    scan.plan(&(0..scan.candidates.len()).collect()).unwrap()
}

#[test]
fn finds_project_outputs_and_separate_xcode_projects_with_no_nested_choices() {
    let (_temp, root) = fixture();
    cargo(&root.join("rust"));
    fs::create_dir_all(root.join("web/node_modules/example")).unwrap();
    fs::write(root.join("web/package.json"), "{}").unwrap();
    fs::write(root.join("web/node_modules/example/package.json"), "{}").unwrap();
    cargo(&root.join("web/node_modules/example"));
    fs::create_dir_all(root.join("python/.venv/bin")).unwrap();
    fs::create_dir_all(root.join("python/.venv/lib")).unwrap();
    fs::write(root.join("python/pyproject.toml"), "[project]").unwrap();
    fs::write(root.join("python/.venv/pyvenv.cfg"), "home = /usr/bin").unwrap();
    for child in ["A-xyz", "B-abc"] {
        let path = root.join("DerivedData").join(child);
        fs::create_dir_all(path.join("Build/Intermediates.noindex")).unwrap();
        fs::write(path.join("info.plist"), "<plist/>").unwrap();
    }
    fs::create_dir_all(root.join("DerivedData/Documents")).unwrap();
    // Even a nearby project and a Build folder must not sweep a shared cache.
    fs::create_dir_all(root.join("App.xcodeproj")).unwrap();
    fs::create_dir_all(root.join("DerivedData/Build/Products")).unwrap();
    fs::create_dir_all(root.join("xcode/App.xcodeproj")).unwrap();
    fs::create_dir_all(root.join("xcode/DerivedData/Build/Products")).unwrap();

    let found = inspect(&root);
    assert_eq!(found.skipped, 0);
    assert!(found
        .candidates
        .windows(2)
        .all(|pair| pair[0].allocated >= pair[1].allocated));
    let actual = found
        .candidates
        .iter()
        .map(|c| (c.path.clone(), c.kind))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        actual,
        BTreeMap::from([
            ("rust/target".into(), Kind::Cargo),
            ("web/node_modules".into(), Kind::Node),
            ("python/.venv".into(), Kind::Python),
            ("xcode/DerivedData".into(), Kind::Xcode),
            ("DerivedData/A-xyz".into(), Kind::Xcode),
            ("DerivedData/B-abc".into(), Kind::Xcode),
        ])
    );
    assert_eq!(inspect(&root.join("DerivedData")).candidates.len(), 2);
    assert!(found.plan(&BTreeSet::new()).is_none());
    assert!(found.plan(&BTreeSet::from([0, 100])).is_none());
    let selected = found.plan(&BTreeSet::from([0])).unwrap();
    assert_eq!(selected.count(), 1);
    assert_eq!(selected.root(), root);
}

#[test]
fn rejects_bare_names_missing_or_linked_markers_and_nested_repositories() {
    let (_temp, root) = fixture();
    for name in ["node_modules", ".venv", "target", "DerivedData"] {
        fs::create_dir_all(root.join(name)).unwrap();
        fs::write(root.join(name).join("important"), "keep").unwrap();
    }
    fs::write(root.join("package.json"), "{}").unwrap();
    fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
    fs::write(root.join("requirements.txt"), "").unwrap();
    cargo(&root.join("nested"));
    fs::create_dir_all(root.join("nested/target/debug/.git")).unwrap();
    cargo(&root.join("missing"));
    fs::rename(root.join("missing/Cargo.toml"), root.join("real-manifest")).unwrap();
    symlink("../real-manifest", root.join("missing/Cargo.toml")).unwrap();
    cargo(&root.join(".pawcommander-transfer-1-2-3"));
    symlink("nested/target", root.join("alias")).unwrap();
    let found = inspect(&root);
    assert!(found.candidates.is_empty());
    assert_eq!(found.skipped, 1);
    let alias = Location::Local(root.join("alias"));
    assert!(scan(&alias, &mut Progress::default()).is_err());
    assert_eq!(fs::read(root.join("target/important")).unwrap(), b"keep");
}

#[test]
fn skips_symlink_targets_and_excludes_shared_blocks_from_estimate() {
    let (temp, root) = fixture();
    cargo(&root);
    let outside = temp.path().join("other");
    cargo(&outside);
    symlink(&outside, root.join("link")).unwrap();
    symlink(&outside, root.join("target/debug/link")).unwrap();
    let before = inspect(&root);
    assert_eq!(before.candidates.len(), 1);
    fs::write(outside.join("big-data"), vec![0x4f; 256 * 1024]).unwrap();
    assert_eq!(inspect(&root).candidates[0].tree, before.candidates[0].tree);
    let regular = root.join("target/debug/deps/build.bin");
    fs::hard_link(&regular, outside.join("shared")).unwrap();
    let after = inspect(&root);
    assert_eq!(after.candidates.len(), 1);
    use std::os::unix::fs::MetadataExt;
    assert_eq!(
        before.candidates[0].allocated - after.candidates[0].allocated,
        fs::metadata(regular).unwrap().blocks() * 512
    );
}

#[test]
fn scan_cancellation_and_budget_never_yield_a_partial_cleanup_plan() {
    let (_temp, root) = fixture();
    cargo(&root);
    let folder = Location::Local(root);
    let mut progress = Progress::default();
    progress.cancellation().request();
    assert!(matches!(
        scan(&folder, &mut progress),
        Err(TransferError::Cancelled)
    ));
    let cancel = Cancellation::default();
    let scope = root_scope(&folder, &cancel).unwrap();
    let mut limit = Budget {
        entries: MAX_ENTRIES,
        path_bytes: 0,
    };
    assert!(matches!(
        limit.entries(&scope, Path::new(""), descriptor(&scope).unwrap(), &cancel),
        Err(TransferError::Failed(Failure::Scan(error))) if matches!(error.as_ref(), ScanError::DiskUsageLimit(_))
    ));
}

#[test]
fn refuses_all_planned_work_after_a_deep_change_marker_change_or_symlink_swap() {
    for case in 0..3 {
        let (temp, root) = fixture();
        cargo(&root.join("A"));
        cargo(&root.join("B"));
        let selected = plan(&root);
        let path = root.join(&selected.items[1].path);
        let first = root.join(&selected.items[0].path);
        match case {
            0 => {
                let tmp = temp.path().join("replacement");
                fs::write(&tmp, vec![8; 16384]).unwrap();
                fs::rename(tmp, path.join("debug/deps/build.bin")).unwrap();
            }
            1 => fs::write(path.parent().unwrap().join("Cargo.toml"), "changed").unwrap(),
            _ => {
                let private = temp.path().join("saved");
                fs::rename(&path, &private).unwrap();
                symlink(&private, &path).unwrap();
            }
        }
        let mut progress = Progress::default();
        assert!(selected
            .apply_with(&mut progress, |_, _| panic!("stale plan invoked Trash"))
            .is_err());
        assert_eq!(progress.results.items[1].outcome, Outcome::Failed);
        assert!(first.join("debug/deps/build.bin").is_file());
        assert!(path.exists());
    }
}

#[test]
fn an_explicit_selection_moves_only_the_verified_folder_and_never_its_link_targets() {
    let (temp, root) = fixture();
    cargo(&root.join("A"));
    cargo(&root.join("B"));
    let outside = temp.path().join("safe");
    fs::write(&outside, "keep").unwrap();
    symlink(&outside, root.join("A/target/debug/link")).unwrap();
    let found = inspect(&root);
    let selected = found
        .candidates
        .iter()
        .position(|c| c.path == Path::new("A/target"))
        .unwrap();
    let job = found.plan(&BTreeSet::from([selected])).unwrap();
    let simulated = temp.path().join("simulated-trash");
    let mut progress = Progress::default();
    let report = job
        .apply_with(&mut progress, |original, held| {
            assert_eq!(original, root.join("A/target"));
            assert_ne!(original, held);
            assert_eq!(held.file_name(), original.file_name());
            fs::rename(held, &simulated)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(report.completed, 1);
    assert_eq!(report.warnings, 0);
    assert_eq!(progress.results.items[0].outcome, Outcome::Completed);
    assert!(!root.join("A/target").exists());
    assert_eq!(fs::read_dir(root.join("A")).unwrap().count(), 1);
    assert!(root.join("A/Cargo.toml").is_file());
    assert!(root.join("B/target").is_dir());
    assert!(simulated.join("debug/link").is_symlink());
    assert_eq!(fs::read(outside).unwrap(), b"keep");
}

#[test]
fn restores_held_tree_on_cancel_or_denial_and_preserves_a_reoccupied_name() {
    for case in 0..3 {
        let (_temp, root) = fixture();
        cargo(&root);
        let mut progress = Progress::default();
        let mut held = None;
        let result = plan(&root).apply_with(&mut progress, |original, staged| {
            held = Some(staged.to_owned());
            if case == 0 {
                return Err(TransferError::Cancelled);
            }
            if case == 2 {
                fs::write(original, "new occupant")?;
            }
            Err("simulated denial".into())
        });
        let staged = held.unwrap();
        if case == 2 {
            assert!(matches!(
                result,
                Err(TransferError::PublicationUnconfirmed(_))
            ));
            assert_eq!(fs::read(root.join("target")).unwrap(), b"new occupant");
            assert!(staged.join("debug/deps/build.bin").is_file());
            assert_eq!(
                progress.results.items[0].outcome,
                Outcome::PublicationUnconfirmed
            );
        } else {
            if case == 0 {
                assert!(result.unwrap().cancelled);
                assert!(progress.results.cancelled);
            } else {
                assert!(result.is_err());
            }
            assert!(!staged.exists());
            assert!(root.join("target/debug/deps/build.bin").is_file());
            assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        }
    }
}

#[test]
fn failure_after_a_completed_item_preserves_the_rest_and_reports_both_outcomes() {
    let (temp, root) = fixture();
    for project in ["one", "two", "three"] {
        cargo(&root.join(project));
    }
    let job = plan(&root);
    let paths = job
        .items
        .iter()
        .map(|item| root.join(&item.path))
        .collect::<Vec<_>>();
    let simulated = temp.path().join("simulated-trash");
    let mut progress = Progress::default();
    let mut calls = 0;
    let result = job.apply_with(&mut progress, |_, held| {
        calls += 1;
        if calls > 1 {
            return Err("denied".into());
        }
        fs::rename(held, &simulated)?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(calls, 2);
    assert!(!paths[0].exists());
    assert!(paths[1].is_dir() && paths[2].is_dir());
    assert!(simulated.join("debug/deps/build.bin").is_file());
    assert_eq!(progress.results.items[0].outcome, Outcome::Completed);
    assert_eq!(progress.results.items[1].outcome, Outcome::Failed);
}
