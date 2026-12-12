use super::*;

fn template() -> Template {
    let mut template = Template::starter();
    template.title = "Starter".into();
    template
}

#[test]
fn name_and_date_apply_once_in_nested_names_and_contents() {
    let mut draft = template();
    let child = draft.append(1, true).unwrap();
    draft.nodes[child].name = "{name}-{date}.txt".into();
    draft.nodes[child].body = Some("{name}\n{date}\n{{name}} {other}".into());
    let rendered = draft.render("A{date}", "2026-12-12").unwrap();
    assert_eq!(rendered.nodes[0].name, "A{date}");
    assert_eq!(rendered.nodes[child].name, "A{date}-2026-12-12.txt");
    assert_eq!(
        rendered.nodes[child].body.as_deref(),
        Some("A{date}\n2026-12-12\n{name} {other}")
    );
    assert_eq!(draft.nodes[0].name, "{name}");
    assert_eq!(draft.order(), [(0, 0), (1, 1), (4, 2), (2, 1), (3, 1)]);
}

#[test]
fn invalid_components_and_structures_are_refused_before_any_io() {
    let mut draft = template();
    for invalid in [
        "",
        "..",
        ".",
        "a/b",
        "a\\b",
        "/tmp",
        "a:b",
        "a\0b",
        "a\nb",
        "\u{202e}txt",
    ] {
        assert!(matches!(draft.render(invalid, "date"), Err(Issue::Name(_))));
    }
    draft.nodes[1].parent = 2;
    assert_eq!(draft.render("test", "date"), Err(Issue::Structure));
    draft.nodes[1].parent = 1;
    assert_eq!(draft.render("test", "date"), Err(Issue::Structure));
    let mut draft = template();
    draft.nodes[3].parent = 2;
    assert_eq!(draft.render("test", "date"), Err(Issue::Structure));
    draft.nodes.clear();
    assert_eq!(draft.render("test", "date"), Err(Issue::Structure));
}

#[test]
fn substitutions_cannot_hide_name_collisions_or_expand_beyond_limits() {
    let mut draft = template();
    draft.nodes[2].name = "{name}".into();
    assert!(matches!(
        draft.render("SRC", "date"),
        Err(Issue::Duplicate(_))
    ));
    draft.nodes[1].name = "e\u{301}".into();
    assert!(matches!(
        draft.render("é", "date"),
        Err(Issue::Duplicate(_))
    ));
    draft.nodes[2].body = Some("{name}".repeat(8192));
    assert_eq!(draft.render("abcdefghij", "date"), Err(Issue::Text));
    draft.nodes[2].name = "{name}{name}".into();
    assert!(matches!(
        draft.render(&"x".repeat(150), "date"),
        Err(Issue::Name(_))
    ));
}

#[test]
fn deleting_a_subtree_preserves_reindexed_siblings_and_their_children() {
    let mut draft = template();
    let child = draft.append(1, false).unwrap();
    draft.nodes[child].name = "nested".into();
    let peer = draft.append(0, false).unwrap();
    draft.nodes[peer].name = "peer".into();
    let file = draft.append(peer, true).unwrap();
    draft.nodes[file].name = "survives".into();
    assert_eq!(draft.remove(1), 0);
    assert_eq!(draft.nodes.len(), 5);
    assert_eq!(draft.nodes[4].parent, 3);
    assert_eq!(draft.nodes[3].name, "peer");
    assert!(draft.check().is_ok());
}

#[test]
fn persistence_is_explicit_bounded_and_never_resolves_project_names() {
    let mut library = Library::default();
    let draft = template();
    assert_eq!(library.save(&draft, false), Ok(0));
    assert_eq!(library.save(&draft, false), Err(Issue::Library));
    let mut changed = draft.clone();
    changed.title = "starter".into();
    changed.nodes[2].body = Some("{name} {date}".into());
    assert_eq!(library.save(&changed, true), Ok(0));
    let instance = changed.render("UNSAVED_INSTANCE", "date").unwrap();
    assert_eq!(instance.nodes[0].name, "UNSAVED_INSTANCE");
    let stored = library.saved().unwrap();
    assert!(!stored.contains("UNSAVED_INSTANCE"));
    let mut restored = Library::load(Some(&stored));
    assert_eq!(restored.entries(), [changed]);
    restored.remove(0);
    assert!(restored.entries().is_empty());
    let broken = Library::load(Some("bad data"));
    assert!(broken.damaged());
    assert!(broken.saved().is_none());
    for i in 0..MAX_SAVED {
        let mut next = draft.clone();
        next.title = i.to_string();
        restored.save(&next, false).unwrap();
    }
    assert!(restored.save(&draft, false).is_err());
}
