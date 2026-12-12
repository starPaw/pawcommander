//! A link belongs to two visible tabs. Only the relative path crosses backends.
use super::{PawCommander, Tab};
use crate::i18n::text;
use crate::vfs::Location;
use eframe::egui;
use std::path::{Component, Path, PathBuf};

pub(super) struct LinkedNavigation {
    tabs: [u64; 2],
    roots: [Location; 2],
    relative: PathBuf,
}

impl LinkedNavigation {
    fn relative_path<'a>(&self, pane: usize, tab: &'a Tab) -> Option<&'a Path> {
        let root = &self.roots[pane];
        if tab.id != self.tabs[pane] || !tab.path.same_backend(root) {
            return None;
        }
        let path = tab.path.path().strip_prefix(root.path()).ok()?;
        path.components()
            .all(|component| matches!(component, Component::Normal(_)))
            .then_some(path)
    }
}

impl PawCommander {
    pub(super) fn can_link_navigation(&self) -> bool {
        !self.flat_files.is_open()
            && self.settings.split
            && self.panes.iter().all(|pane| !pane.tab().path.is_archive())
    }

    pub(super) fn toggle_link_navigation(&mut self) {
        if self.linked_navigation.take().is_some() {
            self.notice = Some((text!("Связанная навигация отключена").into(), false));
        } else if self.can_link_navigation() {
            self.linked_navigation = Some(LinkedNavigation {
                tabs: [0, 1].map(|i| self.panes[i].tab().id),
                roots: [0, 1].map(|i| self.panes[i].tab().path.clone()),
                relative: PathBuf::new(),
            });
            self.notice = Some((text!("Связанная навигация включена").into(), false));
        }
    }

    pub(super) fn follow_navigation(&mut self, ctx: &egui::Context, history: Option<isize>) {
        let Some(link) = &mut self.linked_navigation else {
            return;
        };
        let [Some(left), Some(right)] = [0, 1].map(|i| link.relative_path(i, self.panes[i].tab()))
        else {
            self.linked_navigation = None;
            return;
        };
        let (other, relative) = match (left != link.relative, right != link.relative) {
            (false, false) => return,
            (true, false) => (1, left),
            (false, true) => (0, right),
            // Two independent redirects must never overwrite one another.
            (true, true) => {
                self.linked_navigation = None;
                return;
            }
        };
        let target = if relative.as_os_str().is_empty() {
            link.roots[other].clone()
        } else {
            link.roots[other].join(relative)
        };
        link.relative = relative.to_owned();
        let tab = self.panes[other].tab_mut();
        // Keep Forward available on both sides when navigating paired history.
        if let Some(delta) = history
            && let Some(index) = tab.history_index.checked_add_signed(delta)
            && tab.history.get(index) == Some(&target)
        {
            tab.history_go(delta, ctx);
        } else {
            // Use the ordinary cancellable loader, including its unavailable-folder
            // state. Never create a missing peer or reuse its previous listing.
            tab.navigate(target, ctx);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::app::tests::wait_for_directory;
    use crate::app::{Action, Command, Startup};

    fn pair(roots: [Location; 2]) -> (PawCommander, egui::Context) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::start(&cc, Startup::Workspace(roots));
        for pane in &mut app.panes {
            wait_for_directory(pane.tab_mut());
            assert!(pane.tab().has_complete_listing, "{:?}", pane.tab().error);
        }
        app.run_shortcut(Command::LinkNavigation, &ctx);
        assert!(app.linked_navigation.is_some());
        (app, ctx)
    }

    fn assert_pair(app: &mut PawCommander, expected: &[Location; 2]) {
        for (pane, path) in app.panes.iter_mut().zip(expected) {
            wait_for_directory(pane.tab_mut());
            assert_eq!(pane.tab().path, *path);
            assert!(pane.tab().has_complete_listing, "{:?}", pane.tab().error);
        }
    }

    pub(crate) fn exercise_navigation(roots: [Location; 2]) {
        let children = roots.each_ref().map(|root| root.join("Project 你好"));
        for child in &children {
            std::fs::create_dir(child.path()).unwrap();
        }
        let (mut app, ctx) = pair(roots.clone());
        app.action(Action::Open(0, children[0].clone()), &ctx);
        assert_pair(&mut app, &children);
        assert_eq!(app.active, 0);
        app.action(Action::History(1, -1), &ctx);
        assert_pair(&mut app, &roots);
        assert_eq!(app.active, 1);
        app.action(Action::History(0, 1), &ctx);
        assert_pair(&mut app, &children);
        app.action(Action::Focus(1), &ctx);
        app.action(Action::Up, &ctx);
        assert_pair(&mut app, &roots);
        app.run_shortcut(Command::LinkNavigation, &ctx);
        app.action(Action::Navigate(0, children[0].clone()), &ctx);
        assert_pair(&mut app, &[children[0].clone(), roots[1].clone()]);
    }

    fn local_roots(dir: &Path) -> [Location; 2] {
        ["left", "right"].map(|name| {
            let path = dir.join(name);
            std::fs::create_dir(&path).unwrap();
            Location::Local(path)
        })
    }

    #[test]
    fn both_directions_history_and_explicit_unlink() {
        let dir = tempfile::tempdir().unwrap();
        exercise_navigation(local_roots(dir.path()));
    }

    #[test]
    fn missing_peer_is_visible_and_can_return_without_creating_anything() {
        let dir = tempfile::tempdir().unwrap();
        let roots = local_roots(dir.path());
        let local = roots[0].join("only here");
        std::fs::create_dir(local.path()).unwrap();
        let missing = roots[1].join("only here");
        let (mut app, ctx) = pair(roots.clone());
        app.action(Action::Navigate(0, local.clone()), &ctx);
        wait_for_directory(app.panes[1].tab_mut());
        let peer = app.panes[1].tab();
        assert_eq!(peer.path, missing);
        assert!(peer.error.is_some() && peer.entries.is_empty());
        assert!(!missing.path().exists());
        assert_eq!(app.tab().path, local);
        app.action(Action::Back, &ctx);
        assert_pair(&mut app, &roots);
        assert!(app.linked_navigation.is_some());
    }

    #[test]
    fn root_exit_tab_change_and_single_pane_release_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let roots = local_roots(dir.path());
        let (mut app, ctx) = pair(roots.clone());
        app.action(Action::Up, &ctx);
        assert!(app.linked_navigation.is_none());
        assert_eq!(app.panes[1].tab().path, roots[1]);
        app.toggle_link_navigation();
        app.action(Action::NewTab(1), &ctx);
        assert!(app.linked_navigation.is_none());
        app.toggle_link_navigation();
        app.toggle_split();
        assert!(app.linked_navigation.is_none());
        app.run_shortcut(Command::LinkNavigation, &ctx);
        assert!(app.linked_navigation.is_none());
    }

    #[test]
    fn rapid_redirects_follow_latest_path_and_do_not_escape_via_parent_components() {
        let dir = tempfile::tempdir().unwrap();
        let roots = local_roots(dir.path());
        for root in &roots {
            std::fs::create_dir_all(root.join("a/b").path()).unwrap();
        }
        let (mut app, ctx) = pair(roots.clone());
        app.action(Action::Navigate(0, roots[0].join("a")), &ctx);
        app.action(Action::Navigate(1, roots[1].join("a/b")), &ctx);
        let nested = roots.each_ref().map(|root| root.join("a/b"));
        assert_pair(&mut app, &nested);
        app.action(Action::Navigate(0, roots[0].join("../right")), &ctx);
        assert!(app.linked_navigation.is_none());
        assert_eq!(app.panes[1].tab().path, nested[1]);
    }
}
