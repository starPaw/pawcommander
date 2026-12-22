use super::{
    browser::{Entry, Group},
    *,
};
use crate::{operations::Progress, test_ui::ContextExt as _};
use egui::{Event, Pos2};
use std::fs;

fn sample() -> Analysis {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["Projects/Build", "Projects-archive", ".cache"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    fs::write(
        root.join("Projects/Build/output.bin"),
        vec![5; 2 * 1024 * 1024],
    )
    .unwrap();
    fs::write(root.join("Projects/notes.txt"), vec![8; 64 * 1024]).unwrap();
    fs::write(root.join("Projects-archive/old.bin"), vec![9; 256 * 1024]).unwrap();
    fs::write(root.join(".cache/a"), [1]).unwrap();
    for name in ["tiny1", "tiny2"] {
        fs::write(root.join(name), [8]).unwrap();
    }
    usage::analyze(&Location::Local(root.to_owned()), &mut Progress::default()).unwrap()
}

fn find(a: &Analysis, name: &str) -> NodeId {
    (0..a.nodes.len())
        .find(|&id| a.path(id) == std::path::Path::new(name))
        .unwrap()
}

fn entries(a: &Analysis, b: &Browser, tree: bool) -> Vec<Entry> {
    let rows = b.rows(a, b.columns.last().unwrap(), tree);
    (0..rows.len()).map(|i| rows.get(a, i).entry).collect()
}

#[test]
fn groups_are_disjoint_expandable_and_follow_an_opened_branch() {
    let a = sample();
    let mut b = Browser::new(&a);
    for (kind, items) in [
        (Group::Small, vec!["tiny1", "tiny2"]),
        (Group::Hidden, vec![".cache"]),
    ] {
        let entry = entries(&a, &b, true)
            .into_iter()
            .find(|entry| matches!(entry,Entry::Group{kind:k,..} if *k==kind))
            .unwrap();
        let Entry::Group { bytes, count, .. } = entry else {
            unreachable!()
        };
        assert_eq!(count, items.len());
        let ids = items.iter().map(|name| find(&a, name)).collect::<Vec<_>>();
        assert_eq!(
            bytes,
            ids.iter().map(|&id| a.nodes[id].allocated).sum::<u64>()
        );
        for open in [true, false] {
            b.toggle(entry);
            for &id in &ids {
                for tree in [true, false] {
                    let rows = entries(&a, &b, tree);
                    assert_eq!(
                        rows.iter().filter(|&&r| r == Entry::Node(id)).count(),
                        usize::from(open)
                    );
                }
            }
        }
    }
    b.open(&a, find(&a, ".cache"));
    assert!(b.groups.contains(&(0, Group::Hidden)));
    assert_eq!(b.files(&a), [find(&a, ".cache/a")]);
}

#[test]
fn largest_files_and_colors_belong_to_current_branch_and_expansion_survives_navigation() {
    let a = sample();
    let mut b = Browser::new(&a);
    let projects = find(&a, "Projects");
    let build = find(&a, "Projects/Build");
    let output = find(&a, "Projects/Build/output.bin");
    let notes = find(&a, "Projects/notes.txt");
    b.toggle(Entry::Node(projects));
    b.toggle(Entry::Node(build));
    let initial = entries(&a, &b, true);
    assert!(initial.contains(&Entry::Node(output)));
    b.open(&a, projects);
    assert_eq!(b.files(&a), [output, notes]);
    assert_eq!(b.color_index(&a, output), b.color_index(&a, build));
    b.open(&a, build);
    assert_eq!(
        b.columns.iter().map(|c| c.folder).collect::<Vec<_>>(),
        [0, projects, build]
    );
    assert_eq!(b.files(&a), [output]);
    b.open(&a, notes);
    assert_eq!((b.folder, b.selected), (projects, Some(notes)));
    b.open(&a, 0);
    assert_eq!(entries(&a, &b, true), initial);
    assert!(std::ptr::eq(b.files(&a), a.files.as_slice()));
}

#[test]
fn distant_path_stays_visible_when_columns_open_from_the_map() {
    let root = tempfile::tempdir().unwrap();
    for suffix in 0..50 {
        fs::create_dir(root.path().join(format!("branch-{suffix:02}"))).unwrap();
    }
    let analysis = usage::analyze(
        &Location::Local(root.path().to_owned()),
        &mut Progress::default(),
    )
    .unwrap();
    let mut display = Display {
        view: View::Columns,
        browser: Browser::new(&analysis),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    for name in ["branch-46", "branch-01"] {
        display.browser.open(&analysis, find(&analysis, name));
        for _ in 0..2 {
            let output = ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(1024.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    display.show(ui, &analysis, 1, 300.0);
                },
            );
            // Only the parent column counts. The same name also appears in the
            // current column heading and the center of the chart.
            let visible = output.shapes.iter().any(|clip| {
                let egui::Shape::Text(label) = &clip.shape else {
                    return false;
                };
                let center = label.pos + label.galley.size() * 0.5;
                label.galley.job.text == name && center.x < 300.0 && clip.clip_rect.contains(center)
            });
            assert!(visible, "missing parent row {name}");
        }
    }
}

#[test]
fn switching_views_and_file_ranking_keeps_the_same_scan_and_folder() {
    let a = sample();
    let projects = find(&a, "Projects");
    let ctx = egui::Context::default();
    let mut dialog = DiskUsage {
        folder: a.folder.clone(),
        scan_root: a.folder.clone(),
        volume: Phase::Finished(None),
        display: Display {
            browser: Browser::new(&a),
            ..Default::default()
        },
        phase: Phase::Finished(a),
        run: 7,
        focus_start: false,
    };
    let draw = |dialog: &mut DiskUsage, events| {
        ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1024.0, 720.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                assert!(dialog.show(ui.ctx()));
            },
        )
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            egui::Shape::Text(t) => {
                Some((t.galley.job.text.clone(), t.pos + t.galley.size() * 0.5))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let click = |dialog: &mut DiskUsage, caption: &str| {
        draw(dialog, vec![]);
        let pos = draw(dialog, vec![])
            .into_iter()
            .find(|(t, _)| t == caption)
            .unwrap_or_else(|| panic!("missing {caption}"))
            .1;
        draw(dialog, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                dialog,
                vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    };
    click(&mut dialog, "Projects");
    for (caption, view) in [
        (text!("Колонки"), View::Columns),
        (text!("Карта"), View::Map),
        (text!("Дерево"), View::Tree),
    ] {
        click(&mut dialog, caption);
        assert_eq!(dialog.display.view, view);
        click(&mut dialog, text!("Крупнейшие файлы"));
        assert!(dialog.display.files);
        let rows = draw(&mut dialog, vec![]);
        assert!(rows.iter().any(|(t, _)| t == "output.bin"));
        assert!(!rows.iter().any(|(t, _)| t == "old.bin"));
        click(&mut dialog, text!("Папки"));
        assert!(!dialog.display.files);
        assert_eq!(dialog.display.browser.folder, projects);
        assert!(matches!(dialog.phase, Phase::Finished(_)));
        assert_eq!(dialog.run, 7);
    }

    click(&mut dialog, "Build");
    assert_eq!(dialog.display.browser.trail.len(), 3);
    click(&mut dialog, text!("Крупнейшие файлы"));
    click(&mut dialog, "Projects");
    assert_eq!(dialog.display.browser.trail, [0, projects]);
    assert!(dialog.display.files);
    assert_eq!(dialog.run, 7);
}

#[test]
fn reveal_expands_a_group_and_invalidates_cached_rows() {
    let a = sample();
    let mut b = Browser::new(&a);
    b.toggle(Entry::Node(find(&a, "Projects")));
    let tiny = find(&a, "tiny2");
    for tree in [false, true] {
        assert!(!entries(&a, &b, tree).contains(&Entry::Node(tiny)));
    }
    b.reveal(&a, tiny);
    assert_eq!(b.selected, Some(tiny));
    for tree in [false, true] {
        assert!(entries(&a, &b, tree).contains(&Entry::Node(tiny)));
    }
    let hidden = find(&a, ".cache/a");
    b.reveal(&a, hidden);
    assert_eq!(b.trail, [0, find(&a, ".cache")]);
    assert_eq!(b.selected, Some(hidden));
    assert!(b.groups.contains(&(0, Group::Hidden)));
}

#[test]
fn revealed_file_scrolls_into_view_even_in_a_collapsed_group() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..70 {
        fs::write(root.path().join(format!(".item-{i:02}")), []).unwrap();
    }
    let a = usage::analyze(
        &Location::Local(root.path().to_owned()),
        &mut Progress::default(),
    )
    .unwrap();
    let target = find(&a, ".item-62");
    for view in [View::Columns, View::Tree, View::Map] {
        let mut d = Display {
            view,
            browser: Browser::new(&a),
            scroll_to: Some(target),
            ..Default::default()
        };
        d.browser.reveal(&a, target);
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let frame = ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(1024.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| d.show(ui, &a, 1, 300.0),
            );
            assert!(
                frame.shapes.iter().any(|clip| {
                    let egui::Shape::Text(label) = &clip.shape else {
                        return false;
                    };
                    let center = label.pos + label.galley.size() * 0.5;
                    let list = if view == View::Map {
                        center.x > 550.0
                    } else {
                        center.x < 500.0
                    };
                    list && label.galley.job.text == ".item-62" && clip.clip_rect.contains(center)
                }),
                "file missing in {view:?}"
            );
        }
    }
}
