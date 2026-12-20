//! Placement is decided once per opening. The desktop uses a native window's
//! outer position and inner size; an embedded egui window uses its outer rect.

use crate::app::Settings;
use eframe::egui::{self, vec2, Pos2, Rect, Vec2};

pub(super) const MIN_SIZE: Vec2 = vec2(360.0, 240.0);
const DEFAULT_SIZE: Vec2 = vec2(900.0, 640.0);

fn usable(rect: &Rect) -> bool {
    rect.is_positive() && rect.is_finite()
}

pub(super) fn native_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.input(|input| {
        let viewport = input.viewport();
        if viewport.fullscreen == Some(true) || viewport.minimized == Some(true) {
            return None;
        }
        Some(Rect::from_min_size(
            viewport.outer_rect?.min,
            viewport.inner_rect?.size(),
        ))
    })
    .filter(usable)
}

pub(super) fn remember(settings: &mut Settings, inline: bool, rect: Rect) {
    // Keep the same position on the desktop even if UI scaling changes.
    let rect = rect * (f32::from(settings.ui_scale) / 100.0);
    if usable(&rect) {
        if inline {
            settings.inline_quick_look_rect = Some(rect);
        } else {
            settings.quick_look_rect = Some(rect);
        }
    }
}

pub(super) fn initial(
    ctx: &egui::Context,
    settings: &Settings,
    active: usize,
    inline: bool,
    list_id: egui::Id,
) -> Rect {
    let content = ctx.content_rect();
    let zoom = ctx.zoom_factor();
    let (main, screens, saved) = if inline {
        (content, vec![content], settings.inline_quick_look_rect)
    } else {
        let main = ctx
            .input(|i| i.viewport().outer_rect)
            .filter(usable)
            .unwrap_or(content);
        let mut screens = work_areas(zoom);
        if screens.is_empty() {
            let size = ctx
                .input(|i| i.viewport().monitor_size)
                .unwrap_or(main.size());
            screens.push(Rect::from_min_size(Pos2::ZERO, size));
        }
        (main, screens, settings.quick_look_rect)
    };
    let area = screen_for(&screens, main).unwrap_or(screens[0]);
    if let Some(saved) = saved.map(|rect| rect / zoom).filter(usable) {
        // Prefer a previous second display while it is still attached.
        return fit(saved, screen_for(&screens, saved).unwrap_or(area));
    }

    let axis = if settings.split {
        settings.pane_layout.orientation.axis()
    } else {
        0
    };
    let after = !settings.split || active == 0;
    let mut list = ctx
        .read_response(list_id)
        .map(|r| r.rect.intersect(content))
        .filter(usable)
        .map(|rect| rect.translate(main.min - content.min))
        .unwrap_or_else(|| Rect::from_center_size(main.center(), Vec2::ZERO));
    if !settings.split
        && let Some((_, name)) = settings
            .list_columns
            .layout(list.width())
            .cells(list)
            .next()
    {
        list.max.x = name.right();
    }
    place(area, main, list, axis, after)
}

fn screen_for(screens: &[Rect], window: Rect) -> Option<Rect> {
    let overlap = |area: &Rect| area.intersect(window).area();
    screens
        .iter()
        .copied()
        .filter(|area| overlap(area) > 0.0)
        .max_by(|a, b| overlap(a).total_cmp(&overlap(b)))
}

fn fit(rect: Rect, area: Rect) -> Rect {
    let size = rect.size().max(MIN_SIZE).min(area.size());
    let min = rect.min.min(area.max - size).max(area.min);
    Rect::from_min_size(min, size)
}

fn place(area: Rect, main: Rect, list: Rect, axis: usize, after: bool) -> Rect {
    const GAP: f32 = 8.0;
    let space = |anchor: Rect, axis: usize, after: bool| {
        if after {
            area.max[axis] - anchor.max[axis] - GAP
        } else {
            anchor.min[axis] - area.min[axis] - GAP
        }
    };
    // Try the space outside the entire main window first. Otherwise, keep the
    // active file list exposed, including when panes are stacked or unequal.
    let (axis, after, room) = [
        (axis, after),
        (axis, !after),
        (1 - axis, true),
        (1 - axis, false),
    ]
    .into_iter()
    .find_map(|(axis, after)| {
        let room = space(main, axis, after);
        (room >= MIN_SIZE[axis]).then_some((axis, after, room))
    })
    .unwrap_or((axis, after, space(list, axis, after)));
    let mut size = DEFAULT_SIZE;
    size[axis] = size[axis].min(room.max(MIN_SIZE[axis]));
    let mut pos = main.center() - size * 0.5;
    pos[axis] = if after {
        area.max[axis] - room
    } else {
        area.min[axis] + room - size[axis]
    };
    fit(Rect::from_min_size(pos, size), area)
}

#[cfg(target_os = "macos")]
fn work_areas(zoom: f32) -> Vec<Rect> {
    use objc2_app_kit::{NSScreen, NSWindow, NSWindowStyleMask as Style};
    use objc2_foundation::MainThreadMarker;

    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    let Some(primary) = screens.firstObject() else {
        return Vec::new();
    };
    // AppKit measures upwards from the primary display's bottom-left. Winit
    // uses its top-left, including for displays placed above or to the left.
    let top = primary.frame().size.height;
    let style = Style::Titled | Style::Closable | Style::Miniaturizable | Style::Resizable;
    screens
        .iter()
        .map(|screen| {
            let frame = screen.visibleFrame();
            let content = NSWindow::contentRectForFrameRect_styleMask(frame, style, mtm);
            let pos = egui::pos2(
                frame.origin.x as f32,
                (top - frame.origin.y - frame.size.height) as f32,
            );
            Rect::from_min_size(
                pos,
                vec2(content.size.width as f32, content.size.height as f32),
            ) / zoom
        })
        .filter(usable)
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn work_areas(_zoom: f32) -> Vec<Rect> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt as _;
    use egui::pos2;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    }

    #[test]
    fn prefer_free_desktop_space_then_the_opposite_pane() {
        let main = rect(480.0, 40.0, 1100.0, 760.0);
        let screen = rect(0.0, 24.0, 1660.0, 800.0);
        let left = rect(650.0, 180.0, 520.0, 570.0);
        let right = rect(1200.0, 180.0, 320.0, 570.0);
        let free = place(screen, main, left, 0, true);
        assert!(screen.contains_rect(free) && free.right() < main.left());
        assert!(place(main, main, left, 0, true).left() > left.right());
        assert!(place(main, main, right, 0, false).right() < right.left());
        let bottom = rect(650.0, 400.0, 800.0, 340.0);
        assert!(place(main, main, bottom, 1, false).bottom() < bottom.top());
    }

    #[test]
    fn single_pane_keeps_names_visible_when_space_allows() {
        let ctx = egui::Context::default();
        let settings = Settings {
            split: false,
            ..Default::default()
        };
        let content = rect(0.0, 0.0, 1460.0, 860.0);
        let list = rect(210.0, 180.0, 900.0, 600.0);
        let id = egui::Id::unique("file-list");
        let input = egui::RawInput {
            screen_rect: Some(content),
            ..Default::default()
        };
        let _ = ctx.run_test_ui(input, |ui| {
            ui.interact(list, id, egui::Sense::hover());
            let window = initial(&ctx, &settings, 0, true, id);
            let (_, name) = settings
                .list_columns
                .layout(list.width())
                .cells(list)
                .next()
                .unwrap();
            assert!(content.contains_rect(window) && window.left() > name.right());
        });
    }

    #[test]
    fn restored_frame_uses_second_display_or_fits_the_remaining_screen() {
        let primary = rect(0.0, 30.0, 830.0, 520.0);
        let other = rect(-1600.0, -180.0, 1600.0, 900.0);
        let saved = rect(-1200.0, -140.0, 960.0, 700.0);
        let screens = [primary, other];
        assert_eq!(screen_for(&screens, saved), Some(other));
        assert_eq!(fit(saved, other), saved);
        assert_eq!(screen_for(&[primary], saved), None);
        assert_eq!(fit(saved, primary), primary);
        let tiny = rect(10.0, 20.0, 330.0, 220.0);
        assert_eq!(place(tiny, tiny, tiny, 0, true), tiny);
    }

    #[test]
    fn independent_frames_survive_settings_reload_and_zoom_change() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.quick_look_rect, None);
        assert_eq!(settings.inline_quick_look_rect, None);
        settings.ui_scale = 125;
        let native = rect(320.0, 80.0, 640.0, 400.0);
        let inline = rect(100.0, 100.0, 380.0, 260.0);
        remember(&mut settings, false, native);
        remember(&mut settings, true, inline);
        remember(&mut settings, false, Rect::NAN);
        remember(&mut settings, true, Rect::ZERO);
        settings.ui_scale = 100;
        let saved: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        let ctx = egui::Context::default();
        let mut input = egui::RawInput {
            screen_rect: Some(rect(0.0, 0.0, 1280.0, 800.0)),
            ..Default::default()
        };
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.monitor_size = Some(vec2(1440.0, 900.0));
        viewport.outer_rect = Some(rect(20.0, 30.0, 1280.0, 830.0));
        viewport.inner_rect = Some(rect(20.0, 60.0, 1280.0, 800.0));
        let _ = ctx.run_test_ui(input, |_| {
            assert_eq!(native_rect(&ctx), Some(rect(20.0, 30.0, 1280.0, 800.0)));
            let id = egui::Id::unique("file-list");
            assert_eq!(initial(&ctx, &saved, 0, false, id), native * 1.25);
            assert_eq!(initial(&ctx, &saved, 1, true, id), inline * 1.25);
        });
    }
}
