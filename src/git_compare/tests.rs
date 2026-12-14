use super::*;
use crate::git_history::Body;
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
    fn bytes(&self, text: &[u8]) -> Oid {
        self.repo.blob(text).unwrap()
    }
    fn tree(&self, items: &[(&str, Oid, i32)]) -> Oid {
        let mut tree = self.repo.treebuilder(None).unwrap();
        for (name, oid, mode) in items {
            tree.insert(*name, *oid, *mode).unwrap();
        }
        tree.write().unwrap()
    }
    fn commit(&self, branch: &str, tree: Oid) -> Oid {
        let signature = Signature::new(
            "Test",
            "example@example.invalid",
            &Time::new(1_750_000_000, 0),
        )
        .unwrap();
        self.repo
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                branch,
                &self.repo.find_tree(tree).unwrap(),
                &[],
            )
            .unwrap()
    }
    fn start(&self) -> Session {
        Session::start(self.temp.path(), None, &|| false).unwrap()
    }
}
fn row<'a>(page: &'a Page, name: &str) -> &'a Row {
    page.rows.iter().find(|row| row.name == name).unwrap()
}
fn lines(view: &Preview) -> &[String] {
    match &view.body {
        Body::Text { lines, .. } => lines,
        _ => panic!("expected a text patch"),
    }
}

#[test]
fn compares_nested_trees_and_absent_entries_and_keeps_original_commit_ids() {
    let f = Fixture::new();
    let before = f.bytes(b"old\n");
    let after = f.bytes(b"new\n");
    let nested = f.tree(&[("readme", before, 0o100644)]);
    let updated = f.tree(&[("readme", after, 0o100644)]);
    let left = f.commit(
        "main",
        f.tree(&[
            ("shared", nested, 0o040000),
            ("removed", before, 0o100644),
            ("equal", before, 0o100644),
        ]),
    );
    let right = f.commit(
        "topic",
        f.tree(&[
            ("shared", updated, 0o040000),
            ("added", after, 0o100644),
            ("equal", before, 0o100644),
        ]),
    );
    let mut session = f.start();
    assert_eq!(session.commits, [left, right]);
    let page = session.read(&|| false).unwrap();
    assert_eq!(row(&page, "shared").status(), Status::Changed);
    assert_eq!(row(&page, "removed").status(), Status::Removed);
    assert_eq!(row(&page, "added").status(), Status::Added);
    let addition = session
        .compare(row(&page, "added"), &|| false)
        .unwrap()
        .unwrap();
    assert!(lines(&addition).iter().any(|line| line == "+new"));
    let removal = session
        .compare(row(&page, "removed"), &|| false)
        .unwrap()
        .unwrap();
    assert!(lines(&removal).iter().any(|line| line == "-old"));
    session.filter();
    assert_eq!(session.read(&|| false).unwrap().rows.len(), 3);
    f.repo
        .reference("refs/heads/topic", left, true, "fixture moves ref")
        .unwrap();
    session
        .enter(row(&page, "shared").folder(0).unwrap())
        .unwrap();
    let child = session.read(&|| false).unwrap();
    let view = session.compare(&child.rows[0], &|| false).unwrap().unwrap();
    assert_eq!(session.commits, [left, right]);
    assert!(lines(&view).iter().any(|line| line == "-old"));
    session.swap();
    assert_eq!(session.commits, [right, left]);
    let child = session.read(&|| false).unwrap();
    let view = session.compare(&child.rows[0], &|| false).unwrap().unwrap();
    assert!(lines(&view).iter().any(|line| line == "+old"));
    assert_eq!(f.repo.head().unwrap().target(), Some(left));
}

#[test]
fn type_conflicts_directory_absence_links_and_submodules_do_not_access_filesystem_targets() {
    let f = Fixture::new();
    let link = f.bytes(b"../../../outside.txt");
    let regular = f.bytes(b"plain\n");
    let nested = f.tree(&[("child", regular, 0o100644)]);
    let left = f.commit(
        "main",
        f.tree(&[
            ("entry", regular, 0o100644),
            ("mode", regular, 0o100644),
            ("only", nested, 0o040000),
        ]),
    );
    f.commit(
        "test",
        f.tree(&[
            ("entry", nested, 0o040000),
            ("mode", regular, 0o100755),
            ("pointer", link, 0o120000),
            ("module", left, 0o160000),
        ]),
    );
    let mut session = f.start();
    let list = session.read(&|| false).unwrap();
    let conflict = row(&list, "entry");
    assert_eq!(conflict.status(), Status::Type);
    assert_eq!(row(&list, "mode").status(), Status::Mode);
    assert!(conflict.folder(0).is_none());
    assert_eq!(
        session.compare(conflict, &|| false).unwrap().unwrap().size,
        0
    );
    let link = row(&list, "pointer");
    assert!(link.folder(1).is_none());
    assert!(lines(&session.compare(link, &|| false).unwrap().unwrap())
        .iter()
        .any(|line| line.contains("outside.txt")));
    assert!(session
        .compare(row(&list, "module"), &|| false)
        .unwrap()
        .is_none());
    session.enter(conflict.folder(1).unwrap()).unwrap();
    assert_eq!(
        session.read(&|| false).unwrap().rows[0].status(),
        Status::Added
    );
    session.levels.pop();
    session
        .enter(row(&list, "only").folder(0).unwrap())
        .unwrap();
    assert_eq!(
        session.read(&|| false).unwrap().rows[0].status(),
        Status::Removed
    );
}

#[test]
fn accepts_named_refs_and_unique_commits_but_not_revision_expressions_or_raw_tree_ids() {
    let f = Fixture::new();
    let tree = f.tree(&[]);
    let left = f.commit("main", tree);
    let right = f.commit("release/one", tree);
    let resolve =
        |a: &str, b: &str| Session::start(f.temp.path(), Some([a.into(), b.into()]), &|| false);
    assert_eq!(
        resolve("release/one", &left.to_string()[..10])
            .unwrap()
            .commits,
        [right, left]
    );
    assert_eq!(
        resolve(&right.to_string(), "refs/heads/main")
            .unwrap()
            .commits,
        [right, left]
    );
    for name in [
        "HEAD~1",
        "@{0}",
        "HEAD:file",
        "../.git/config",
        "topic\0ref",
        "abcdef",
        &tree.to_string(),
    ] {
        assert!(matches!(resolve("main", name), Err(Error::Revision(1))));
    }
    assert!(matches!(
        resolve("does not exist", "HEAD"),
        Err(Error::Revision(0))
    ));
}

#[test]
fn bounded_pages_keep_every_entry_once_and_a_cancelled_read_can_be_restarted() {
    let f = Fixture::new();
    let blob = f.bytes(b"data");
    let mut tree = f.repo.treebuilder(None).unwrap();
    for i in 0..(MAX_SCAN + PAGE + 13) {
        tree.insert(format!("file-{i:06}"), blob, 0o100644).unwrap();
    }
    let same = tree.write().unwrap();
    f.commit("main", same);
    tree.insert("zz-extra", blob, 0o100644).unwrap();
    f.commit("topic", tree.write().unwrap());
    let mut session = f.start();
    let counter = std::cell::Cell::new(0);
    assert!(matches!(
        session.read(&|| {
            counter.set(counter.get() + 1);
            counter.get() > 24
        }),
        Err(Error::Cancelled)
    ));
    let mut names = std::collections::BTreeSet::new();
    loop {
        let page = session.read(&|| false).unwrap();
        assert!(page.rows.len() <= PAGE);
        for row in page.rows {
            assert!(names.insert(row.name));
        }
        let Some(next) = page.next else {
            break;
        };
        session.levels.last_mut().unwrap().pages.push(next);
    }
    assert_eq!(names.len(), MAX_SCAN + PAGE + 14);
    session.filter();
    let mut changed = Vec::new();
    loop {
        let page = session.read(&|| false).unwrap();
        changed.extend(page.rows);
        let Some(next) = page.next else {
            break;
        };
        session.levels.last_mut().unwrap().pages.push(next);
    }
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].name, "zz-extra");
}

#[test]
fn locked_index_and_conflicted_merge_are_read_without_modifying_metadata_or_files() {
    let f = Fixture::new();
    let before = f.bytes(b"\0old");
    let after = f.bytes(b"\0new");
    let left = f.commit("main", f.tree(&[("picture", before, 0o100644)]));
    let right = f.commit("topic", f.tree(&[("picture", after, 0o100644)]));
    let root = f.temp.path();
    let markers = [
        (".git/index", "conflicted"),
        (".git/index.lock", "busy"),
        (".git/MERGE_HEAD", &right.to_string()),
        ("picture", "unstaged local edits"),
    ];
    for (name, contents) in markers {
        std::fs::write(root.join(name), contents).unwrap();
    }
    let session = f.start();
    assert!(session.busy);
    let page = session.read(&|| false).unwrap();
    let preview = session.compare(&page.rows[0], &|| false).unwrap().unwrap();
    assert!(matches!(preview.body, Body::Binary));
    assert!(preview.name.is_none());
    assert_eq!(f.repo.head().unwrap().target(), Some(left));
    for (name, contents) in markers {
        assert_eq!(std::fs::read_to_string(root.join(name)).unwrap(), contents);
    }
}
