use super::*;
use git2::{RepositoryInitOptions, Signature, Time};

struct Fixture {
    repo: Repository,
    temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut options = RepositoryInitOptions::new();
        options.external_template(false).initial_head("main");
        let repo = Repository::init_opts(temp.path(), &options).unwrap();
        Self { repo, temp }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }
    fn commit(&self, content: &[(&str, &[u8])], message: &str) -> Oid {
        let mut tree = self.repo.treebuilder(None).unwrap();
        for (name, bytes) in content {
            let id = self.repo.blob(bytes).unwrap();
            tree.insert(*name, id, 0o100644).unwrap();
        }
        let tree = self.repo.find_tree(tree.write().unwrap()).unwrap();
        let parent = self.repo.head().ok().and_then(|r| r.peel_to_commit().ok());
        let parents = parent.iter().collect::<Vec<_>>();
        let author = Signature::new(
            "History Test",
            "fixture@example.invalid",
            &Time::new(1_750_000_000, 0),
        )
        .unwrap();
        self.repo
            .commit(Some("HEAD"), &author, &author, message, &tree, &parents)
            .unwrap()
    }
}

#[test]
fn follows_a_rename_and_ignores_unrelated_commits_without_touching_head_or_index() {
    let f = Fixture::new();
    let first = f.commit(&[("before.txt", b"old\n")], "Initial text");
    f.commit(
        &[("before.txt", b"old\n"), ("other", b"unrelated")],
        "Unrelated",
    );
    f.commit(
        &[("story.txt", b"old\n"), ("other", b"unrelated")],
        "Renamed",
    );
    let last = f.commit(
        &[("story.txt", b"new\n"), ("other", b"unrelated")],
        "Updated",
    );
    let path = f.path("story.txt");
    fs::write(&path, "local unsaved changes").unwrap();
    let index = f.path(".git/index");
    let original = fs::read(&index).ok();
    let journal = history(&path, &|| false).unwrap();
    assert!(!journal.partial);
    assert_eq!(journal.rows.len(), 3);
    assert_eq!(journal.rows[0].id, last);
    assert_eq!(journal.rows[2].id, first);
    assert_eq!(journal.rows[0].author, "History Test");
    assert_eq!(
        journal.rows[1].previous.as_ref().unwrap().path,
        Path::new("before.txt")
    );
    let latest = preview(&journal.scope, &journal.rows[0], &|| false).unwrap();
    let Body::Text { lines, partial } = latest.body else {
        panic!()
    };
    assert!(
        !partial
            && lines.iter().any(|line| line == "-old")
            && lines.iter().any(|line| line == "+new")
    );
    let rename = preview(&journal.scope, &journal.rows[1], &|| false).unwrap();
    assert!(matches!(rename.body, Body::Same));
    let old = &journal.rows[2];
    let load = Extraction::new(&journal.scope, old);
    assert_eq!(load.read(&|| false).unwrap(), b"old\n");
    let taken = preview(&journal.scope, old, &|| false)
        .unwrap()
        .name
        .unwrap();
    fs::write(f.path(&taken), b"occupied").unwrap();
    let proposed = preview(&journal.scope, old, &|| false)
        .unwrap()
        .name
        .unwrap();
    assert_ne!(taken, proposed);
    assert!(proposed.ends_with("-2.txt"));
    assert_eq!(fs::read(f.path(&taken)).unwrap(), b"occupied");
    assert_eq!(fs::read(&path).unwrap(), b"local unsaved changes");
    assert_eq!(f.repo.head().unwrap().target(), Some(last));
    assert_eq!(fs::read(index).ok(), original);
}

#[test]
fn identical_additions_do_not_inherit_the_only_deleted_files_history() {
    let f = Fixture::new();
    f.commit(&[("old.txt", b"earlier revision\n")], "Original");
    f.commit(&[("old.txt", b"same\n")], "Before");
    let current = f.commit(&[("a.txt", b"same\n"), ("z.txt", b"same\n")], "Two copies");
    for name in ["a.txt", "z.txt"] {
        let path = f.path(name);
        fs::write(&path, b"same\n").unwrap();
        let journal = history(&path, &|| false).unwrap();
        assert!(journal.partial);
        assert_eq!(journal.rows.len(), 1);
        assert_eq!(journal.rows[0].id, current);
        assert!(journal.rows[0].previous.is_none());
    }
}

#[test]
fn duplicate_sources_are_ambiguous_even_for_an_edited_rename() {
    let original = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";
    let edited = original.replace("six", "changed");
    for content in [original, edited.as_str()] {
        let f = Fixture::new();
        f.commit(
            &[
                ("a.txt", original.as_bytes()),
                ("z.txt", original.as_bytes()),
            ],
            "Two originals",
        );
        let current = f.commit(&[("new.txt", content.as_bytes())], "Single replacement");
        let path = f.path("new.txt");
        fs::write(&path, content).unwrap();
        let journal = history(&path, &|| false).unwrap();
        assert_eq!(journal.rows.len(), 1);
        assert_eq!(journal.rows[0].id, current);
        assert!(journal.rows[0].previous.is_none());
    }
}

#[test]
fn similarity_tracks_edited_renames_and_does_not_follow_unrelated_reuse() {
    let f = Fixture::new();
    let original = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";
    let edited = original.replace("six", "changed");
    f.commit(&[("story.txt", b"ancient\n")], "Previous file at path");
    f.commit(&[], "Deleted");
    f.commit(&[("early.txt", original.as_bytes())], "Created");
    f.commit(&[("story.txt", edited.as_bytes())], "Renamed and edited");
    let path = f.path("story.txt");
    fs::write(&path, edited).unwrap();
    let journal = history(&path, &|| false).unwrap();
    assert_eq!(journal.rows.len(), 2);
    assert_eq!(journal.rows[1].subject, "Created");
    assert_eq!(journal.rows[1].current.path, Path::new("early.txt"));
}

#[test]
fn binary_and_large_objects_keep_metadata_without_text_diff() {
    let f = Fixture::new();
    let bytes = vec![42u8; MAX_DIFF + 1];
    let binary = b"\0\xff\x04";
    f.commit(&[("binary.dat", binary), ("large.txt", &bytes)], "Assets");
    for name in ["binary.dat", "large.txt"] {
        let path = f.path(name);
        fs::write(&path, "local").unwrap();
        let journal = history(&path, &|| false).unwrap();
        let row = &journal.rows[0];
        let details = preview(&journal.scope, row, &|| false).unwrap();
        let copy = Extraction::new(&journal.scope, row)
            .read(&|| false)
            .unwrap();
        assert_eq!(details.size, copy.len());
        assert_eq!(details.old_size, 0);
        if name == "binary.dat" {
            assert!(matches!(details.body, Body::Binary));
            assert_eq!(copy, binary);
        } else {
            assert!(matches!(details.body, Body::Large));
            assert_eq!(copy, bytes);
        }
    }
}

#[test]
fn no_untracked_or_linked_file_is_treated_as_committed_and_cancellation_stops_work() {
    let f = Fixture::new();
    f.commit(&[("file", b"committed")], "Commit");
    let untracked = f.path("untracked");
    fs::write(&untracked, b"local").unwrap();
    assert!(matches!(
        history(&untracked, &|| false),
        Err(Error::NotTracked)
    ));
    let linked = f.path("file");
    std::os::unix::fs::symlink(&untracked, &linked).unwrap();
    assert!(matches!(
        history(&linked, &|| false),
        Err(Error::NotTracked)
    ));
    assert!(matches!(history(&linked, &|| true), Err(Error::Cancelled)));
}

#[test]
fn diff_bounds_and_an_occupied_symlink_do_not_expose_unbounded_or_replaced_data() {
    let f = Fixture::new();
    let body = "text\n".repeat(4_000);
    f.commit(&[("readme.txt", body.as_bytes())], "Long diff");
    let path = f.path("readme.txt");
    fs::write(&path, "unchanged").unwrap();
    let journal = history(&path, &|| false).unwrap();
    let row = &journal.rows[0];
    let first = preview(&journal.scope, row, &|| false).unwrap();
    let Body::Text { lines, partial } = first.body else {
        panic!()
    };
    assert!(partial && lines.len() <= 1500);
    let name = first.name.unwrap();
    std::os::unix::fs::symlink("not-there", f.path(&name)).unwrap();
    assert_ne!(
        preview(&journal.scope, row, &|| false).unwrap().name,
        Some(name)
    );
    assert!(matches!(
        Extraction::new(&journal.scope, row).read(&|| true),
        Err(Error::Cancelled)
    ));
}

#[test]
fn replacing_a_parent_before_the_queued_read_does_not_redirect_extraction() {
    let f = Fixture::new();
    f.commit(&[("draft", b"old")], "Committed");
    let path = f.path("draft");
    fs::write(&path, b"live").unwrap();
    let journal = history(&path, &|| false).unwrap();
    let mut stale = Extraction::new(&journal.scope, &journal.rows[0]);
    let other = tempfile::tempdir().unwrap();
    stale.scope.folder = other.path().canonicalize().unwrap();
    assert!(matches!(stale.read(&|| false), Err(Error::StaleFolder)));
}

#[test]
fn a_merge_follows_the_parent_that_supplied_the_file() {
    let f = Fixture::new();
    let initial = f.commit(&[("story", b"base")], "Base");
    let main = f.commit(&[("story", b"base"), ("extra", b"main only")], "Main");
    let original = f.repo.find_commit(initial).unwrap();
    let first = f.repo.find_commit(main).unwrap();
    let mut builder = f.repo.treebuilder(None).unwrap();
    builder
        .insert("story", f.repo.blob(b"branch").unwrap(), 0o100644)
        .unwrap();
    let tree = f.repo.find_tree(builder.write().unwrap()).unwrap();
    let author = Signature::new(
        "Other Author",
        "author@example.invalid",
        &Time::new(1_750_000_123, 0),
    )
    .unwrap();
    let other = f
        .repo
        .commit(None, &author, &author, "Feature", &tree, &[&original])
        .unwrap();
    let second = f.repo.find_commit(other).unwrap();
    f.repo
        .commit(
            Some("HEAD"),
            &author,
            &author,
            "Merge",
            &tree,
            &[&first, &second],
        )
        .unwrap();
    fs::write(f.path("story"), b"branch").unwrap();
    let journal = history(&f.path("story"), &|| false).unwrap();
    assert_eq!(
        journal.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        [other, initial]
    );
    assert_eq!(journal.rows[0].author, "Other Author");
}

#[test]
fn queued_revision_publishes_only_a_new_file_and_preserves_a_racing_destination() {
    use crate::{
        operations::Progress,
        vfs::{
            file_templates::{NewFile, Source},
            Location,
        },
    };
    let f = Fixture::new();
    let id = f.commit(&[("draft.txt", b"stored bytes")], "Committed");
    let path = f.path("draft.txt");
    fs::write(&path, "unstaged draft").unwrap();
    let journal = history(&path, &|| false).unwrap();
    let row = &journal.rows[0];
    let request = || NewFile {
        directory: Location::Local(journal.scope.folder.clone()),
        name: preview(&journal.scope, row, &|| false)
            .unwrap()
            .name
            .unwrap(),
        source: Source::GitRevision(Extraction::new(&journal.scope, row)),
    };
    let first = request();
    let occupied = first.target();
    fs::write(occupied.path(), "other file").unwrap();
    assert!(first.create(&mut Progress::default()).is_err());
    let created = request().create(&mut Progress::default()).unwrap().target;
    assert_ne!(created, occupied);
    assert_eq!(fs::read(created.path()).unwrap(), b"stored bytes");
    assert_eq!(fs::read(occupied.path()).unwrap(), b"other file");
    assert_eq!(fs::read(path).unwrap(), b"unstaged draft");
    assert_eq!(f.repo.head().unwrap().target(), Some(id));
}
