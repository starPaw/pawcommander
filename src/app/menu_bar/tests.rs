use super::*;
use eframe::Storage as _;

#[derive(Default)]
struct Store(std::collections::BTreeMap<String, String>);
impl eframe::Storage for Store {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

#[test]
fn menu_bar_remembers_both_opt_in_switches() {
    let mut store = Store::default();
    let mut bar = MenuBar::load(Some(&store));
    assert!(!bar.enabled);
    assert!(!bar.keep_running);
    bar.enabled = true;
    bar.save(&mut store);
    assert_eq!(store.0.len(), 1);
    assert!(MenuBar::load(Some(&store)).enabled);
    bar.keep_running = true;
    bar.save(&mut store);
    assert!(MenuBar::load(Some(&store)).keep_running);
    assert!(!bar.keeps_window_alive());
    bar.keep_running = false;
    bar.enabled = false;
    bar.save(&mut store);
    assert!(store.0.is_empty());
    store.set_string(KEY, "yes".into());
    assert!(!MenuBar::load(Some(&store)).enabled);
}

#[test]
fn menu_bar_projects_only_safe_single_line_captions_and_bounded_progress() {
    assert_eq!(short("abc\nxyz\u{202e}!"), "abc xyz !");
    assert_eq!(short(&"長".repeat(90)).chars().count(), 53);
    let path = Location::Local("/tmp/private/example.txt".into());
    assert_eq!(
        favorite("sftp://user@host:2222/private", &path),
        "example.txt"
    );
    let row = queue_row(0, "Running", "/Users/private-person/test", Some(50));
    assert!(!row.title.contains("private-person"));
    assert_eq!(percent(12, 0), None);
    assert_eq!(percent(12, 16), Some(75));
    assert_eq!(percent(u64::MAX, u64::MAX), Some(100));
    assert_eq!(percent(u64::MAX, 1), Some(100));
}

#[test]
fn menu_bar_does_not_replace_a_removed_bookmark_or_interrupt_an_address_edit() {
    use crate::app::bookmarks::Bookmark;
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(base.clone()));
    let folder = Location::Local(base.join("favorite"));
    std::fs::create_dir(folder.path()).unwrap();
    let original = app.tab().path.clone();
    app.bookmarks = vec![Bookmark::new(folder.clone())];
    assert!(app.menu_model(true).is_none());
    let model = app.menu_model(false).unwrap();
    let request = model.groups[0].rows[0].intent.clone().unwrap();
    app.bookmarks[0].location = original.clone();
    app.handle_menu_intent(request.clone(), &ctx);
    assert_eq!(app.tab().path, original);
    app.bookmarks[0].location = folder.clone();
    app.tab_mut().begin_address();
    app.handle_menu_intent(request.clone(), &ctx);
    assert_eq!(app.tab().path, original);
    assert!(app.tab().edit_address);
    app.tab_mut().edit_address = false;
    app.handle_menu_intent(request, &ctx);
    assert_eq!(app.tab().path, folder);
}

#[test]
fn menu_bar_counts_the_whole_queue_and_only_builds_visible_transfer_rows() {
    let mut rows = TransferRows::default();
    let mut built = 0;
    for _ in 0..10_000 {
        rows.push(|index| {
            built += 1;
            queue_row(index, "Waiting", "copy", None)
        });
    }
    assert_eq!(rows.total, 10_000);
    assert_eq!(built, LIMIT);
    assert_eq!(rows.visible.len(), LIMIT);
    for (index, row) in rows.visible.iter().enumerate() {
        assert_eq!(row.title, format!("{}. Waiting · copy", index + 1));
        assert!(matches!(row.intent, Some(Intent::Transfers)));
    }
}
