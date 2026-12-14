use super::*;
use crate::{
    operations::Progress,
    result_history::Outcome,
    vfs::{
        protection::{Gate, Root as Protected},
        Endpoint,
    },
};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::symlink, thread, time::Duration};

struct Fixture {
    _temp: tempfile::TempDir,
    left: PathBuf,
    right: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let left = base.join("Input");
        let right = base.join("Output");
        fs::create_dir(&left).unwrap();
        fs::create_dir(&right).unwrap();
        Self {
            _temp: temp,
            left,
            right,
        }
    }
    fn put(&self, name: &str) {
        fs::write(self.left.join(name), name).unwrap()
    }
    fn input(&self, name: &str) -> Location {
        Location::Local(self.left.join(name))
    }
    fn pair(&self) -> [Option<Location>; 2] {
        [
            Some(Location::Local(self.left.clone())),
            Some(Location::Local(self.right.clone())),
        ]
    }
    fn plan(&self, names: &[&str], steps: &[Step]) -> Result<Plan, TransferError> {
        Plan::build(
            names.iter().map(|name| self.input(name)).collect(),
            self.pair(),
            steps,
            &Cancellation::default(),
        )
    }
    fn sources(&self, names: &[&str]) -> Vec<Location> {
        names.iter().map(|name| self.input(name)).collect()
    }
    fn assert_empty(&self) {
        assert_eq!(fs::read_dir(&self.right).unwrap().count(), 0)
    }
}

#[test]
fn recorded_recipe_contains_only_a_title_and_allowlisted_step_ids() {
    let recipe = Recipe {
        title: "Invoices".into(),
        steps: vec![Step::Copy, Step::Number, Step::Digest],
    };
    assert_eq!(
        serde_json::to_string(&recipe).unwrap(),
        r#"{"title":"Invoices","steps":["Copy","Number","Digest"]}"#
    );
    assert_eq!(
        serde_json::from_slice::<Recipe>(&serde_json::to_vec(&recipe).unwrap()).unwrap(),
        recipe
    );
    for title in ["", "ssh://user:pass@server", "/private/key", "a\ncommand"] {
        assert!(!Recipe {
            title: title.into(),
            ..recipe.clone()
        }
        .valid());
    }
    assert!(serde_json::from_str::<Recipe>(r#"{"title":"X","steps":["Shell"]}"#).is_err());
    assert!(serde_json::from_str::<Recipe>(
        r#"{"title":"X","steps":["Copy"],"password":"secret"}"#
    )
    .is_err());
}

#[test]
fn substitution_rebuilds_every_path_and_leaves_originals_untouched() {
    let first = Fixture::new();
    first.put("sample.txt");
    let recipe = Recipe {
        title: "Review".into(),
        steps: vec![Step::Copy, Step::Underscores, Step::Number, Step::Digest],
    };
    let sample = first.plan(&["sample.txt"], &recipe.steps).unwrap();
    assert_eq!(sample.actions.len(), 4);
    first.assert_empty();
    let next = Fixture::new();
    next.put("z item.txt");
    next.put("a item.txt");
    let plan = next
        .plan(&["z item.txt", "a item.txt"], &recipe.steps)
        .unwrap();
    let names = ["001-a_item.txt", "002-z_item.txt"];
    assert_eq!(plan.input_count(), 2);
    assert_eq!(plan.actions.len(), 8);
    assert_eq!(plan.paths(&plan.actions[4]).1, next.right.join(names[0]));
    let mut digest = Vec::new();
    let mut moved = Vec::new();
    let mut p = Progress::default();
    plan.execute(&mut p, |_, hash, path| {
        digest.extend(hash);
        moved.extend(path);
    })
    .unwrap();
    assert_eq!(moved.len(), 4);
    assert_eq!(digest.len(), 2);
    for (i, original) in ["a item.txt", "z item.txt"].iter().enumerate() {
        assert_eq!(
            digest[i],
            Sha256::digest(original.as_bytes())
                .iter()
                .fold(String::new(), |mut s, byte| {
                    use std::fmt::Write;
                    write!(&mut s, "{byte:02x}").unwrap();
                    s
                })
        );
        assert_eq!(
            fs::read_to_string(next.right.join(names[i])).unwrap(),
            *original
        );
        assert_eq!(
            fs::read_to_string(next.left.join(original)).unwrap(),
            *original
        );
        assert_eq!(
            p.results.root_outcome(&next.input(original)),
            Some(Outcome::Completed)
        );
    }
    assert_eq!(fs::read_dir(&next.right).unwrap().count(), 2);
    first.assert_empty();
}

#[test]
fn no_network_archives_symlinks_hardlinks_or_unknown_inputs() {
    let f = Fixture::new();
    f.put("a");
    fs::create_dir(f.left.join("folder")).unwrap();
    symlink(f.left.join("a"), f.left.join("link")).unwrap();
    assert!(f.plan(&["link"], &[Step::Move]).is_err());
    assert!(f.plan(&["folder"], &[Step::Digest]).is_err());
    let remote = Location::Sftp {
        endpoint: Endpoint {
            user: "test".into(),
            host: "unused.invalid".into(),
            port: 22,
            key: None,
            jump: None,
        },
        path: "/remote".into(),
    };
    assert!(Plan::build(
        f.sources(&["a"]),
        [f.pair()[0].clone(), Some(remote.clone())],
        &[Step::Copy],
        &Cancellation::default()
    )
    .is_err());
    assert!(Plan::build(
        vec![remote],
        f.pair(),
        &[Step::Digest],
        &Cancellation::default()
    )
    .is_err());
    assert!(Plan::build(
        vec![Location::Local(f.right.join("other"))],
        f.pair(),
        &[Step::Digest],
        &Cancellation::default()
    )
    .is_err());
    fs::hard_link(f.left.join("a"), f.left.join("hard")).unwrap();
    assert!(f.plan(&["a"], &[Step::Number]).is_err());
    f.assert_empty();
}

#[test]
fn neither_cycles_nor_future_conflicts_make_partial_plans() {
    let f = Fixture::new();
    f.put("a b");
    f.put("a_b");
    assert!(f
        .plan(&["a b", "a_b"], &[Step::Copy, Step::Underscores])
        .is_err());
    assert!(f.plan(&["a b"], &[Step::Copy, Step::Move]).is_err());
    assert!(f.plan(&["a b"], &[Step::Underscores]).is_err());
    assert!(f.plan(&["a_b", "a_b"], &[Step::Digest]).is_err());
    assert!(f.plan(&[], &[Step::Move]).is_err());
    assert!(f.plan(&["a_b"], &[Step::Number; MAX_STEPS + 1]).is_err());
    f.assert_empty();
}

#[test]
fn stale_or_substituted_inputs_and_late_destinations_stop_before_first_step() {
    for mode in 0..3 {
        let f = Fixture::new();
        f.put("a");
        f.put("b");
        let plan = f.plan(&["a", "b"], &[Step::Copy, Step::Number]).unwrap();
        match mode {
            0 => fs::write(f.left.join("b"), "changed").unwrap(),
            1 => fs::write(f.right.join("002-b"), "conflict").unwrap(),
            _ => {
                fs::rename(&f.right, f.left.join("old")).unwrap();
                fs::create_dir(&f.right).unwrap();
            }
        }
        assert!(plan
            .execute(&mut Progress::default(), |_, _, _| panic!())
            .is_err());
        assert!(!f.right.join("a").exists());
        if mode == 1 {
            assert_eq!(
                fs::read_to_string(f.right.join("002-b")).unwrap(),
                "conflict"
            )
        }
    }
}

#[test]
fn cancellation_after_first_output_reports_partial_step_without_cleanup_of_user_files() {
    let f = Fixture::new();
    f.put("a");
    f.put("b");
    let plan = f.plan(&["a", "b"], &[Step::Copy, Step::Number]).unwrap();
    let mut p = Progress::default();
    let cancel = p.cancellation();
    let result = plan.execute(&mut p, |idx, _, _| {
        assert_eq!(idx, 0);
        cancel.request();
    });
    assert!(matches!(result, Err(TransferError::Cancelled)));
    assert_eq!(
        p.results.root_outcome(&f.input("a")),
        Some(Outcome::CompletedWithWarning)
    );
    assert_eq!(
        p.results.root_outcome(&f.input("b")),
        Some(Outcome::NotStarted)
    );
    assert_eq!(fs::read_to_string(f.right.join("a")).unwrap(), "a");
    assert_eq!(fs::read_dir(&f.right).unwrap().count(), 1);
    assert!(f.left.join("a").is_file() && f.left.join("b").is_file());
}

#[test]
fn protected_future_move_authorizes_before_first_copy_and_rechecks_after_answer() {
    for approve in [false, true] {
        let f = Fixture::new();
        f.put("a");
        let plan = f.plan(&["a"], &[Step::Copy, Step::Number]).unwrap();
        let mut p = Progress::default();
        let root = Protected::capture(Location::Local(f.right.clone()), &mut p).unwrap();
        let events = Gate::attach(&mut p, &[root], false, || {});
        let target = f.right.clone();
        let responder = thread::spawn(move || {
            let request = events.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(request.hits.len(), 1);
            assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
            if approve {
                fs::write(target.join("001-a"), "late").unwrap()
            }
            request.reply.send(approve).unwrap();
        });
        let result = plan.execute(&mut p, |_, _, _| panic!());
        responder.join().unwrap();
        assert!(result.is_err());
        assert_eq!(matches!(result, Err(TransferError::Cancelled)), !approve);
        assert!(!f.right.join("a").exists() && f.left.join("a").exists());
        if approve {
            assert_eq!(fs::read_to_string(f.right.join("001-a")).unwrap(), "late")
        }
    }
}

#[test]
fn a_new_name_between_steps_is_never_replaced() {
    let f = Fixture::new();
    f.put("a");
    let plan = f.plan(&["a"], &[Step::Move, Step::Number]).unwrap();
    let mut p = Progress::default();
    let result = plan.execute(&mut p, |step, _, _| {
        assert_eq!(step, 0);
        fs::write(f.right.join("001-a"), "competing").unwrap()
    });
    assert!(result.is_err());
    assert_eq!(p.results.root_outcome(&f.input("a")), Some(Outcome::Failed));
    assert_eq!(
        fs::read_to_string(f.right.join("001-a")).unwrap(),
        "competing"
    );
    assert_eq!(fs::read_to_string(f.right.join("a")).unwrap(), "a");
}

#[test]
fn substitute_after_copy_stops_rename_of_replacement() {
    let f = Fixture::new();
    f.put("a");
    let plan = f.plan(&["a"], &[Step::Copy, Step::Number]).unwrap();
    let mut p = Progress::default();
    let result = plan.execute(&mut p, |_, _, _| {
        fs::write(f.right.join("a"), "unrelated").unwrap();
    });
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(f.right.join("a")).unwrap(), "unrelated");
    assert!(!f.right.join("001-a").exists() && f.left.join("a").exists());
}

#[test]
fn cancellation_before_preview_or_queue_never_touches_destinations() {
    let f = Fixture::new();
    f.put("a");
    let mut p = Progress::default();
    let cancel = p.cancellation();
    cancel.request();
    assert!(Plan::build(f.sources(&["a"]), f.pair(), &[Step::Move], &cancel).is_err());
    let plan = f.plan(&["a"], &[Step::Digest, Step::Move]).unwrap();
    assert!(matches!(
        plan.execute(&mut p, |_, _, _| panic!()),
        Err(TransferError::Cancelled)
    ));
    f.assert_empty();
}

#[test]
fn copy_preserves_extended_attributes_before_publication() {
    use std::{fs::File, os::fd::AsRawFd};
    let f = Fixture::new();
    f.put("input.txt");
    let source = File::open(f.left.join("input.txt")).unwrap();
    let attr = c"dev.pawcommander.test-macro";
    let value = b"fixture";
    // SAFETY: the name is terminated and value spans the supplied length.
    let set = unsafe {
        libc::fsetxattr(
            source.as_raw_fd(),
            attr.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    assert_eq!(set, 0);
    f.plan(&["input.txt"], &[Step::Copy])
        .unwrap()
        .execute(&mut Progress::default(), |_, _, _| {})
        .unwrap();
    let target = File::open(f.right.join("input.txt")).unwrap();
    let mut buffer = [0; 7];
    // SAFETY: buffer is writable for exactly the requested byte count.
    let read = unsafe {
        libc::fgetxattr(
            target.as_raw_fd(),
            attr.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            0,
            0,
        )
    };
    assert_eq!(read, value.len() as isize);
    assert_eq!(&buffer, value);
}

#[test]
fn cancellation_during_copy_cleans_only_the_private_payload() {
    let f = Fixture::new();
    fs::write(f.left.join("in.bin"), vec![42u8; 192 * 1024]).unwrap();
    fs::write(f.right.join("keep.txt"), b"keep").unwrap();
    let plan = f.plan(&["in.bin"], &[Step::Copy]).unwrap();
    let mut p = Progress::default();
    let right = f.right.clone();
    p.cancellation().set_checkpoint(move || {
        fs::read_dir(&right)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry.file_type().unwrap().is_dir() && entry.path().join("payload").is_file()
            })
    });
    let outcome = plan.execute(&mut p, |_, _, _| panic!());
    assert!(matches!(outcome, Err(TransferError::Cancelled)));
    assert_eq!(fs::read_dir(&f.right).unwrap().count(), 1);
    assert_eq!(fs::read(f.right.join("keep.txt")).unwrap(), b"keep");
    assert_eq!(
        fs::read(f.left.join("in.bin")).unwrap(),
        vec![42u8; 192 * 1024]
    );
}
