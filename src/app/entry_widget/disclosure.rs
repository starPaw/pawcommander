use super::super::inline_folders::Status;
use crate::i18n::text;
use crate::icons;
use crate::theme::{paint_focus, Palette};
use eframe::egui::{self, accesskit::Action, Color32, Rect, Sense, Vec2};

const WIDTH: f32 = 20.0;

/// Reserve the same disclosure slot for files and folders at each level.
/// Compress the first three levels together in a narrow Name column and
/// never let a deeply nested icon spill over into the metadata columns.
pub(super) fn spacing(name_width: f32, checkbox: f32, depth: usize) -> (f32, f32) {
    let available = name_width - checkbox - WIDTH;
    let icon = if available < 104.0 {
        26.0
    } else {
        super::ICON_SLOT
    };
    let limit = (available - icon - 18.0).max(0.0);
    let step = (limit / 3.0).min(16.0);
    (checkbox + WIDTH + (step * depth as f32).min(limit), icon)
}

pub(super) fn note(status: &Status<'_>, colors: Palette) -> Option<(&'static str, Color32)> {
    match status {
        Status::Closed | Status::Open => None,
        Status::Loading => Some((text!("Чтение папки…"), colors.muted)),
        Status::Empty => Some((text!("Папка пуста"), colors.muted)),
        Status::Error(_) => Some((text!("Ошибка чтения"), colors.error)),
    }
}

pub(super) fn show(
    ui: &egui::Ui,
    row: &egui::Response,
    gutter: f32,
    name: &str,
    status: Status<'_>,
    colors: Palette,
    enabled: bool,
) -> bool {
    let center = row.rect.left_center() + Vec2::new(gutter + 4.0 - WIDTH / 2.0, 0.0);
    let rect = Rect::from_center_size(center, Vec2::splat(WIDTH));
    // Own the press, including a drag that starts on the triangle. Neither
    // selecting the row nor opening the folder is part of disclosure.
    let button = ui.interact(rect, row.id.with("disclosure"), Sense::click_and_drag());
    let expanded = matches!(status, Status::Open | Status::Loading | Status::Empty);
    let action = if expanded {
        Action::Collapse
    } else {
        Action::Expand
    };
    let title = match status {
        Status::Closed => text!("Раскрыть папку"),
        Status::Error(_) => text!("Повторить чтение папки"),
        _ => text!("Свернуть папку"),
    };
    let detail = match status {
        Status::Error(error) => Some(error),
        _ => note(&status, colors).map(|(text, _)| text),
    };
    button.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::DisclosureTriangle,
            enabled && ui.is_enabled(),
            format!("{title}: {name}"),
        )
    });
    ui.ctx()
        .accesskit_node_builder(row.id, |node| node.set_expanded(expanded));
    ui.ctx().accesskit_node_builder(button.id, |node| {
        node.set_expanded(expanded);
        if enabled {
            node.add_action(action);
        }
        if let Some(detail) = detail {
            node.set_description(detail);
        }
    });
    let tint = if !enabled {
        colors.muted.gamma_multiply(0.5)
    } else if button.hovered() {
        ui.painter()
            .rect_filled(rect, 4, colors.mauve.gamma_multiply(0.18));
        colors.ink
    } else {
        colors.muted
    };
    match status {
        Status::Loading => egui::Spinner::new()
            .color(tint)
            .paint_at(ui, rect.shrink(2.0)),
        Status::Error(_) => icons::paint(ui, rect.shrink(2.0), icons::Icon::Refresh, colors.error),
        _ => {
            let rotation = if expanded {
                0.0
            } else {
                -std::f32::consts::FRAC_PI_2
            };
            ui.painter().add(egui::Shape::rotated_triangle(
                Rect::from_center_size(center, Vec2::new(10.0, 8.0)),
                rotation,
                tint,
            ));
        }
    }
    paint_focus(ui, &button, 4);
    if !enabled {
        button.on_hover_text(text!("Дождитесь окончания чтения папки"));
        return false;
    }
    let button = button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.label(title);
            if let Some(detail) = detail {
                ui.label(detail);
            }
        });
    button.enabled()
        && ui.memory(|memory| memory.allows_interaction(ui.layer_id()))
        && (button.clicked()
            || ui.input(|input| input.has_accesskit_action_request(button.id, action)))
}
