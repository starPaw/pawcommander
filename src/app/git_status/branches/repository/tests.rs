use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("/usr/bin/git")
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap())
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    git(root, &["init", "--initial-branch=main"]);
    git(root, &["config", "user.name", "PawCommander QA"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    fs::write(root.join(".gitignore"), "*.ignored\n").unwrap();
    fs::write(root.join("tracked.txt"), b"main version").unwrap();
    git(root, &["add", "--all"]);
    git(root, &["commit", "-m", "seed"]);
    git(root, &["switch", "-c", "topic"]);
    fs::write(root.join("tracked.txt"), b"topic version").unwrap();
    fs::write(root.join("topic.ignored"), b"topic tracked content").unwrap();
    git(root, &["add", "-f", "tracked.txt", "topic.ignored"]);
    git(root, &["commit", "-m", "topic"]);
    git(root, &["switch", "main"]);
    tmp
}

fn switch(root: &Path, target: &str) -> Request {
    let view = inspect(root).unwrap();
    let branch = view.branches.iter().find(|row| row.name == target).unwrap();
    view.request(Change::Switch(branch.clone()))
}

#[test]
fn creates_and_switches_from_nested_folder_without_executing_hooks() {
    let fixture = fixture();
    let root = fixture.path();
    let nested = root.join("folder");
    fs::create_dir(&nested).unwrap();
    let marker = root.join("should-not-exist");
    let scripts = root.join(".git/hooks");
    fs::create_dir_all(&scripts).unwrap();
    for hook in ["post-checkout", "reference-transaction"] {
        let path = scripts.join(hook);
        fs::write(&path, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let view = inspect(&nested).unwrap();
    assert_eq!(view.blocked, None);
    apply(&view.request(Change::Create("feature/číslo".into()))).unwrap();
    let view = inspect(root).unwrap();
    assert_eq!(view.current(), Some("main"));
    assert!(view
        .branches
        .iter()
        .any(|b| b.name == "feature/číslo" && b.oid == view.oid()));
    apply(&switch(root, "feature/číslo")).unwrap();
    assert_eq!(inspect(root).unwrap().current(), Some("feature/číslo"));
    apply(&switch(&nested, "topic")).unwrap();
    let view = inspect(root).unwrap();
    assert_eq!(view.current(), Some("topic"));
    assert_eq!(view.blocked, None);
    assert_eq!(
        fs::read(root.join("tracked.txt")).unwrap(),
        b"topic version"
    );
    apply(&switch(root, "main")).unwrap();
    assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), b"main version");
    assert!(!root.join("topic.ignored").exists());
    assert!(!marker.exists());
    assert!(!root.join(".git/index.lock").exists());
    assert!(!root.join(".git/HEAD.lock").exists());
    git(root, &["diff", "--quiet", "HEAD"]);
}

#[test]
fn dirty_staged_untracked_and_ignored_collisions_keep_the_index_head_and_user_files() {
    let fixture = fixture();
    let root = fixture.path();
    let request = switch(root, "topic");
    let index = fs::read(root.join(".git/index")).unwrap();
    fs::write(root.join("other.txt"), b"mine").unwrap();
    assert_eq!(apply(&request), Err(Issue::Dirty));
    assert_eq!(fs::read(root.join("other.txt")).unwrap(), b"mine");
    fs::rename(root.join("other.txt"), root.join("topic.ignored")).unwrap();
    assert_eq!(apply(&request), Err(Issue::Collision));
    assert_eq!(fs::read(root.join("topic.ignored")).unwrap(), b"mine");
    assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), b"main version");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    fs::write(root.join("tracked.txt"), b"my changes").unwrap();
    assert_eq!(apply(&request), Err(Issue::Dirty));
    git(root, &["add", "tracked.txt"]);
    let staged = fs::read(root.join(".git/index")).unwrap();
    assert_eq!(apply(&request), Err(Issue::Dirty));
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), staged);
    assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), b"my changes");
    assert_eq!(inspect(root).unwrap().current(), Some("main"));
}

#[test]
fn stale_target_moved_head_bad_names_and_foreign_locks_do_not_change_branches() {
    let fixture = fixture();
    let root = fixture.path();
    let view = inspect(root).unwrap();
    for invalid in [
        "",
        "-x",
        "HEAD",
        "@",
        "../x",
        "a..b",
        "new\0branch",
        "refs/heads/x",
        "two words",
        "bad.lock",
    ] {
        assert_eq!(
            apply(&view.request(Change::Create(invalid.into()))),
            Err(Issue::InvalidName)
        );
    }
    assert_eq!(
        apply(&view.request(Change::Create("TOPIC".into()))),
        Err(Issue::Exists)
    );
    let pending = switch(root, "topic");
    for name in ["index.lock", "HEAD.lock", "refs/heads/topic.lock"] {
        let path = root.join(".git").join(name);
        fs::write(&path, b"foreign").unwrap();
        assert_eq!(apply(&pending), Err(Issue::Locked));
        assert_eq!(fs::read(&path).unwrap(), b"foreign");
        fs::remove_file(path).unwrap();
    }
    git(root, &["update-ref", "refs/heads/topic", "HEAD"]);
    assert_eq!(apply(&pending), Err(Issue::Changed));
    git(root, &["switch", "topic"]);
    assert_eq!(
        apply(&view.request(Change::Create("changed".into()))),
        Err(Issue::Changed)
    );
    assert_eq!(inspect(root).unwrap().current(), Some("topic"));
}

#[test]
fn linked_and_main_worktrees_are_reserved_even_after_the_confirmation_was_opened() {
    let fixture = fixture();
    let root = fixture.path();
    let checkout = tempfile::tempdir().unwrap();
    let other = checkout.path().join("other");
    let pending = switch(root, "topic");
    git(root, &["worktree", "add", other.to_str().unwrap(), "topic"]);
    assert_eq!(apply(&pending), Err(Issue::Occupied));
    assert_eq!(apply(&switch(&other, "main")), Err(Issue::Occupied));
    let view = inspect(&other).unwrap();
    apply(&view.request(Change::Create("from-linked".into()))).unwrap();
    apply(&switch(&other, "from-linked")).unwrap();
    assert_eq!(inspect(&other).unwrap().current(), Some("from-linked"));
    assert_eq!(inspect(root).unwrap().current(), Some("main"));
    apply(&pending).unwrap();
    assert_eq!(inspect(root).unwrap().current(), Some("topic"));
}

#[test]
fn conflicts_and_in_progress_operations_require_an_explicit_resolution() {
    let fixture = fixture();
    let root = fixture.path();
    let pending = switch(root, "topic");
    fs::write(root.join(".git/MERGE_HEAD"), b"unfinished").unwrap();
    assert_eq!(apply(&pending), Err(Issue::Operation));
    fs::remove_file(root.join(".git/MERGE_HEAD")).unwrap();
    fs::write(root.join("tracked.txt"), b"divergent").unwrap();
    git(root, &["commit", "-am", "diverge"]);
    let pending = switch(root, "topic");
    let repo = Repository::open(root).unwrap();
    let target = repo.find_branch("topic", git2::BranchType::Local).unwrap();
    let theirs = repo.reference_to_annotated_commit(target.get()).unwrap();
    repo.merge(&[&theirs], None, None).unwrap();
    let work = fs::read(root.join("tracked.txt")).unwrap();
    assert_eq!(inspect(root).unwrap().blocked, Some(Issue::Conflict));
    assert_eq!(apply(&pending), Err(Issue::Conflict));
    assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), work);
    assert!(repo.index().unwrap().has_conflicts());
}

#[test]
fn detached_head_is_supported_but_hidden_worktree_changes_block_switching() {
    let temp = fixture();
    let root = temp.path();
    git(root, &["switch", "--detach", "HEAD"]);
    let view = inspect(root).unwrap();
    assert_eq!(view.current(), None);
    apply(&view.request(Change::Create("rescue".to_owned()))).unwrap();
    apply(&switch(root, "rescue")).unwrap();
    assert_eq!(inspect(root).unwrap().current(), Some("rescue"));
    let pending = switch(root, "topic");
    git(root, &["update-index", "--skip-worktree", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), b"locally hidden").unwrap();
    assert_eq!(apply(&pending), Err(Issue::Unsupported));
    assert_eq!(
        fs::read(root.join("tracked.txt")).unwrap(),
        b"locally hidden"
    );
    assert_eq!(inspect(root).unwrap().current(), Some("rescue"));
}

#[test]
fn repository_replaced_at_same_path_and_rebase_reservations_fail_closed() {
    let temp = fixture();
    let root = temp.path();
    let pending = switch(root, "topic");
    let other = tempfile::tempdir().unwrap();
    let linked = other.path().join("linked");
    git(
        root,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );
    let repo = Repository::open(&linked).unwrap();
    let marker = repo.path().join("rebase-merge");
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("head-name"), b"refs/heads/topic\n").unwrap();
    assert_eq!(apply(&pending), Err(Issue::Occupied));
    drop(repo);
    fs::rename(root.join(".git"), root.join("saved-git")).unwrap();
    git(root, &["init", "--initial-branch=main"]);
    let original = fs::read(root.join("tracked.txt")).unwrap();
    assert!(matches!(
        apply(&pending),
        Err(Issue::Changed | Issue::FirstCommit)
    ));
    assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), original);
}

#[test]
fn clean_switch_keeps_irrelevant_ignored_files_and_refuses_ignored_parent_links() {
    let temp = fixture();
    let root = temp.path();
    fs::write(root.join("other.ignored"), b"locally cached").unwrap();
    apply(&switch(root, "topic")).unwrap();
    assert_eq!(
        fs::read(root.join("other.ignored")).unwrap(),
        b"locally cached"
    );
    fs::create_dir(root.join("data.ignored")).unwrap();
    fs::write(root.join("data.ignored/child"), b"branch file").unwrap();
    git(root, &["add", "-f", "data.ignored/child"]);
    git(root, &["commit", "-m", "nested"]);
    git(root, &["switch", "main"]);
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("data.ignored")).unwrap();
    assert_eq!(apply(&switch(root, "topic")), Err(Issue::Collision));
    assert!(!outside.path().join("child").exists());
    assert_eq!(inspect(root).unwrap().current(), Some("main"));
}

#[test]
fn protected_branch_changes_are_reviewed_before_locks_and_before_publication() {
    let tmp = fixture();
    let root = tmp.path().canonicalize().unwrap();
    let view = inspect(&root).unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    let head = fs::read(root.join(".git/HEAD")).unwrap();
    for request in [
        view.request(Change::Create("reviewed".into())),
        switch(&root, "topic"),
    ] {
        let result = apply_with_review(&request, |paths| {
            assert!(paths.contains(&root.join(".git")));
            assert_eq!(
                paths.contains(&root),
                matches!(&request.change, Change::Switch(_))
            );
            assert!(!root.join(".git/index.lock").exists());
            assert!(!root.join(".git/HEAD.lock").exists());
            Err(Issue::Protected)
        });
        assert_eq!(result, Err(Issue::Protected));
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
        assert_eq!(fs::read(root.join(".git/HEAD")).unwrap(), head);
        assert_eq!(fs::read(root.join("tracked.txt")).unwrap(), b"main version");
        assert!(!root.join(".git/refs/heads/reviewed").exists());
    }
}
