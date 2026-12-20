//! Quick Look keeps the zoom relative to source pixels, including on Retina displays.
use crate::{i18n::text, theme::Palette};
use eframe::egui::{self, emath::GuiRounding, Color32, CursorIcon, Key, Modifiers, Rect, Vec2};

const MAX_SCALE: f32 = 16.0;
const STEP: f32 = 1.25;

#[derive(Default)]
pub(super) struct ImageView {
    // None follows the viewport on resize.
    scale: Option<f32>,
    offset: Vec2,
}

impl ImageView {
    fn zoom_at(&mut self, scale: f32, anchor: Vec2, fit: f32) {
        let scale = scale.clamp(fit.min(0.05), MAX_SCALE);
        let ratio = scale / self.scale.unwrap_or(fit);
        self.offset = anchor + (self.offset - anchor) * ratio;
        self.scale = Some(scale);
    }

    fn bounds(&mut self, canvas: Rect, size: Vec2) -> Rect {
        // Keep small axes centered and never drag a large axis past either edge.
        let limit = (size - canvas.size()).max(Vec2::ZERO) * 0.5;
        self.offset = self.offset.clamp(-limit, limit);
        Rect::from_center_size(canvas.center() + self.offset, size)
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        texture: &egui::TextureHandle,
        original: [u32; 2],
        shortcuts: bool,
    ) {
        let bar = ui.spacing().interact_size.y.max(30.0) + ui.spacing().item_spacing.y;
        let size = egui::vec2(ui.available_width(), (ui.available_height() - bar).max(1.0));
        let (canvas, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let points =
            egui::vec2(original[0] as f32, original[1] as f32) / ui.ctx().pixels_per_point();
        let fit = (canvas.width() / points.x)
            .min(canvas.height() / points.y)
            .clamp(0.0001, MAX_SCALE);
        if shortcuts {
            self.keyboard(ui, fit);
        }
        if let Some(pointer) = response.hover_pos() {
            let anchor = pointer - canvas.center();
            if response.double_clicked() {
                if self.scale.is_some() {
                    *self = Self::default();
                } else {
                    self.zoom_at(1.0, anchor, fit);
                }
            } else {
                let factor = ui.input(|input| {
                    input.zoom_delta() * (input.smooth_scroll_delta().y * 0.005).exp()
                });
                if factor != 1.0 {
                    self.zoom_at(self.scale.unwrap_or(fit) * factor, anchor, fit);
                }
            }
        }
        self.offset += response.drag_delta();
        let extent = points * self.scale.unwrap_or(fit);
        let mut image = self.bounds(canvas, extent);
        if self.scale.unwrap_or(fit) == 1.0 {
            // Align texels with physical pixels even on an odd-sized canvas.
            image = Rect::from_min_size(
                image.min.round_to_pixels(ui.ctx().pixels_per_point()),
                extent,
            );
        }
        let p = Palette::from_ctx(ui.ctx());
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 6, p.bg.lerp_to_gamma(Color32::BLACK, 0.09));
        painter.image(
            texture.id(),
            image,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        let cursor = if response.dragged() {
            CursorIcon::Grabbing
        } else if extent.x > canvas.width() || extent.y > canvas.height() {
            CursorIcon::Grab
        } else if self.scale.is_some() || fit > 1.0 {
            CursorIcon::ZoomOut
        } else {
            CursorIcon::ZoomIn
        };
        response.on_hover_cursor(cursor);
        self.controls(ui, fit, texture.size(), original);
    }

    fn keyboard(&mut self, ui: &egui::Ui, fit: f32) {
        ui.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::Num0) {
                *self = Self::default();
            } else if input.consume_key(Modifiers::NONE, Key::Num1) {
                self.zoom_at(1.0, Vec2::ZERO, fit);
            } else if input.consume_key(Modifiers::NONE, Key::Plus)
                || input.consume_key(Modifiers::NONE, Key::Equals)
            {
                self.zoom_at(self.scale.unwrap_or(fit) * STEP, Vec2::ZERO, fit);
            } else if input.consume_key(Modifiers::NONE, Key::Minus) {
                self.zoom_at(self.scale.unwrap_or(fit) / STEP, Vec2::ZERO, fit);
            }
        });
    }

    fn controls(&mut self, ui: &mut egui::Ui, fit: f32, pixels: [usize; 2], source: [u32; 2]) {
        let scale = self.scale.unwrap_or(fit);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
            let minus = ui.add_enabled(scale > fit.min(0.05), egui::Button::new("−"));
            let zoom = format!("{:.0}%", scale * 100.0);
            ui.add_sized([56.0, 26.0], egui::Label::new(egui::RichText::new(zoom).monospace()))
                .on_hover_text(text!("Прокрутите для изменения масштаба. Перетащите для перемещения. Двойной щелчок переключает между 100% и вписыванием в окно."));
            let plus = ui.add_enabled(scale < MAX_SCALE, egui::Button::new("+"));
            ui.separator();
            let reset = ui.selectable_label(self.scale.is_none(), text!("Вписать"));
            let actual = ui.selectable_label(self.scale == Some(1.0), "1:1");
            if super::tool_clicked(minus, text!("Уменьшить изображение"), "−") {
                self.zoom_at(scale / STEP, Vec2::ZERO, fit);
            } else if super::tool_clicked(plus, text!("Увеличить изображение"), "+") {
                self.zoom_at(scale * STEP, Vec2::ZERO, fit);
            } else if super::tool_clicked(reset, text!("Вписать в окно"), "0") {
                *self = Self::default();
            } else if super::tool_clicked(actual, text!("Фактический размер"), "1") {
                self.zoom_at(1.0, Vec2::ZERO, fit);
            }
            if ui.available_width() > 125.0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("{} × {}", source[0], source[1]));
                    if pixels != source.map(|v| v as usize) {
                        ui.add(egui::Label::new(egui::RichText::new(format!(
                            "{} {} × {}  ·", text!("Для просмотра уменьшено до"), pixels[0], pixels[1]
                        )).small().weak()).truncate());
                    }
                });
            }
        });
        if self.scale.unwrap_or(fit) != scale {
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt as _;

    #[test]
    fn quick_look_zoom_uses_pointer_and_respects_text_focus() {
        use egui::{Event, Key, Pos2};
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "fixture",
            egui::ColorImage::filled([8, 8], Color32::BLUE),
            Default::default(),
        );
        let mut view = ImageView::default();
        let draw = |view: &mut ImageView, shortcuts, events| {
            let _ = ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0))),
                    events,
                    ..Default::default()
                },
                |ui| view.show(ui, &texture, [800, 400], shortcuts),
            );
        };
        let key = |key| {
            [true, false]
                .map(|pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .to_vec()
        };
        draw(&mut view, true, vec![]);
        draw(&mut view, false, key(Key::Plus));
        assert_eq!(view.scale, None);
        draw(
            &mut view,
            false,
            vec![
                Event::PointerMoved(egui::pos2(250.0, 100.0)),
                Event::Zoom(2.0),
            ],
        );
        assert_eq!(view.scale, Some(1.0));
        assert_eq!(view.offset.x, -50.0);
        let button = |pressed| Event::PointerButton {
            pos: egui::pos2(250.0, 100.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(&mut view, true, vec![button(true)]);
        draw(
            &mut view,
            false,
            vec![Event::PointerMoved(egui::pos2(280.0, 100.0))],
        );
        assert_eq!(view.offset.x, -20.0);
        draw(&mut view, true, vec![button(false)]);
        draw(&mut view, true, key(Key::Minus));
        assert_eq!(view.scale, Some(0.8));
        draw(&mut view, true, key(Key::Num1));
        assert_eq!(view.scale, Some(1.0));
        draw(&mut view, true, key(Key::Num0));
        assert!(view.scale.is_none());
        assert_eq!(view.offset, Vec2::ZERO);
        draw(
            &mut view,
            false,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 40.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(view.scale.is_some_and(|zoom| zoom > 0.5));
    }

    #[test]
    fn zoom_preserves_pointer_target_and_clamps_the_pan_after_resize() {
        let mut view = ImageView::default();
        let anchor = egui::vec2(80.0, -30.0);
        view.zoom_at(1.0, anchor, 0.5);
        assert_eq!(view.offset, -anchor);
        view.zoom_at(2.0, anchor, 0.5);
        assert_eq!(view.offset, -anchor * 3.0);
        let canvas = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let bounds = view.bounds(canvas, egui::vec2(600.0, 200.0));
        assert_eq!(bounds.right(), canvas.right());
        assert_eq!(bounds.center().y, canvas.center().y);
        view.zoom_at(f32::MAX, Vec2::ZERO, 0.5);
        assert_eq!(view.scale, Some(MAX_SCALE));
        view.zoom_at(0.0, Vec2::ZERO, 0.02);
        assert_eq!(view.scale, Some(0.02));
    }
}
