use super::{FolderView, Tab};
use crate::name_match::normalize;
use std::time::{Duration, Instant};

const PREFIX_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) struct TypedPrefix {
    text: String,
    when: Instant,
    matched: bool,
}

impl Tab {
    pub(in crate::app) fn reset_type_select(&mut self) {
        self.typed_prefix = None;
    }

    pub(in crate::app) fn type_select(
        &mut self,
        text: &str,
        view: FolderView,
        now: Instant,
    ) -> bool {
        if text.is_empty() || text.chars().any(char::is_control) {
            return false;
        }
        let visible = self.visible(view);
        let find = |prefix: &str, start: usize| {
            let (before, after) = visible.split_at(start);
            after
                .iter()
                .chain(before)
                .copied()
                .find(|&index| normalize(&self.entries[index].name).starts_with(prefix))
        };

        let input = normalize(text);
        let previous = self
            .typed_prefix
            .as_ref()
            .filter(|typed| now.saturating_duration_since(typed.when) < PREFIX_TIMEOUT);
        let (prefix, found) = if let Some(previous) = previous {
            let cursor = self.cursor.as_ref().and_then(|path| {
                visible
                    .iter()
                    .position(|&index| self.entries[index].path == *path)
            });
            // Normalize after joining, since a combining mark may arrive in its own event.
            let joined = normalize(&format!("{}{text}", previous.text)).into_owned();
            let refined = find(&joined, cursor.unwrap_or(0));
            let repeated = input.chars().count() == 1
                && previous.text.trim_start_matches(input.as_ref()).is_empty();
            if refined.is_none() && (repeated || !previous.matched) {
                let start = if repeated {
                    cursor.map_or(0, |pos| pos + 1)
                } else {
                    0
                };
                let found = find(&input, start);
                (input.into_owned(), found)
            } else {
                (joined, refined)
            }
        } else {
            let found = find(&input, 0);
            (input.into_owned(), found)
        };
        self.typed_prefix = Some(TypedPrefix {
            text: prefix,
            when: now,
            matched: found.is_some(),
        });
        if let Some(index) = found {
            self.choose(index, &visible, eframe::egui::Modifiers::NONE);
            self.scroll_to = self.cursor.clone();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::wait_for_directory;
    use eframe::egui;
    use std::fs;

    #[test]
    fn type_select_refines_in_visible_order_and_preserves_selection_on_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Book", "Bon", "Café", ".Bonus"] {
            fs::write(dir.path().join(name), []).unwrap();
        }
        fs::create_dir(dir.path().join("Box")).unwrap();
        let mut tab = Tab::new(dir.path().to_path_buf().into(), &egui::Context::default());
        wait_for_directory(&mut tab);
        let view = FolderView::default();
        let now = Instant::now();
        assert!(tab.type_select("b", view, now));
        assert_eq!(tab.cursor.as_ref(), Some(&tab.path.join("Box")));
        assert!(tab.type_select("ON", view, now));
        let bon = tab.path.join("Bon");
        assert_eq!(tab.scroll_to.as_ref(), Some(&bon));
        assert_eq!(tab.anchor.as_ref(), Some(&bon));
        assert_eq!(tab.selected.len(), 1);
        assert!(tab.selected.contains(&bon));
        assert!(!tab.type_select("x", view, now));
        assert_eq!(tab.selected_visible(view), [bon]);
        assert!(tab.type_select("caf", view, now));
        assert!(!tab.type_select("E", view, now));
        assert!(tab.type_select("\u{301}", view, now));
        assert_eq!(
            normalize(&tab.cursor.as_ref().unwrap().display())
                .rsplit('/')
                .next(),
            Some("café")
        );
        tab.reset_type_select();
        assert!(!tab.type_select(".", view, now));
        tab.filter = "book".to_owned();
        assert!(tab.type_select("b", view, now + PREFIX_TIMEOUT));
        assert_eq!(tab.selected_visible(view), [tab.path.join("Book")]);
    }

    #[test]
    fn repeated_letter_prefers_a_literal_prefix_then_cycles_when_no_doubled_prefix_exists() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Andre", "Anna", "Vera", "Viktor", "Vva"] {
            fs::write(dir.path().join(name), []).unwrap();
        }
        let mut tab = Tab::new(dir.path().to_path_buf().into(), &egui::Context::default());
        wait_for_directory(&mut tab);
        let view = FolderView::default();
        let now = Instant::now();
        for (typed, expected) in [("a", "Andre"), ("A", "Anna"), ("a", "Andre")] {
            assert!(tab.type_select(typed, view, now));
            assert_eq!(tab.selected_visible(view), [tab.path.join(expected)]);
        }
        let later = now + PREFIX_TIMEOUT;
        for (typed, expected) in [("v", "Vera"), ("v", "Vva"), ("a", "Vva")] {
            assert!(tab.type_select(typed, view, later));
            assert_eq!(tab.selected_visible(view), [tab.path.join(expected)]);
        }
        let later = later + PREFIX_TIMEOUT;
        for (typed, expected) in [("v", "Vera"), ("v", "Vva"), ("v", "Vera")] {
            assert!(tab.type_select(typed, view, later));
            assert_eq!(tab.selected_visible(view), [tab.path.join(expected)]);
        }
    }
}
