use super::{
    accent, human_size, node_detail, node_name, row_size, text, Analysis, Coverage, Kind, NodeId,
};
use crate::{icons, theme::Palette, vfs::usage::Node};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::ops::Range;

// The first ring should be easy to hit even in the compact tree inspector.
const WEIGHTS: [f32; 5] = [1.0, 0.77, 0.57, 0.45, 0.35];
const HALF_GAP: f32 = 0.8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Entry(NodeId),
    Smaller,
    OwnBlocks,
}

struct Sector {
    part: Part,
    bytes: u64,
    angle: Range<f32>, // clockwise from twelve o'clock
    depth: usize,
    branch: usize, // index in the current folder's sorted child list
    sibling: usize,
}

impl Sector {
    fn entry(&self) -> Option<NodeId> {
        match self.part {
            Part::Entry(id) => Some(id),
            _ => None,
        }
    }

    fn detail(&self, analysis: &Analysis, total: u64) -> String {
        let detail = match self.part {
            Part::Entry(id) => node_detail(analysis, id),
            Part::Smaller => text!("Остальные объекты").into(),
            Part::OwnBlocks => text!("Блоки самой папки").into(),
        };
        format!(
            "{detail}\n{} · {}",
            human_size(self.bytes),
            percent(self.bytes, total)
        )
    }
}

struct Chart {
    sectors: Vec<Sector>,
    radii: [f32; WEIGHTS.len() + 1],
}

impl Chart {
    fn new(nodes: &[Node], folder: NodeId, radius: f32) -> Self {
        let mut chart = Self {
            sectors: Vec::new(),
            radii: [0.0; WEIGHTS.len() + 1],
        };
        chart.radii[0] = radius * 0.4;
        // Use the narrowest possible radius of each ring to decide which
        // siblings fit. Outer rings can resolve more detail than the first.
        chart.set_radii(radius, WEIGHTS.len());
        chart.split(nodes, folder, 0, 0, 0.0..TAU);
        let levels = chart.sectors.iter().map(|s| s.depth + 1).max().unwrap_or(1);
        chart.set_radii(radius, levels);
        chart
    }

    fn set_radii(&mut self, radius: f32, levels: usize) {
        let unit = (radius - self.radii[0]) / WEIGHTS[..levels].iter().sum::<f32>();
        for (i, weight) in WEIGHTS[..levels].iter().enumerate() {
            self.radii[i + 1] = self.radii[i] + weight * unit;
        }
    }

    fn split(
        &mut self,
        nodes: &[Node],
        folder: NodeId,
        depth: usize,
        branch: usize,
        span: Range<f32>,
    ) {
        let node = &nodes[folder];
        if depth == WEIGHTS.len() || node.allocated == 0 {
            return;
        }
        // Compute boundaries from cumulative bytes rather than adding rounded
        // angles. Even hundreds of siblings then end exactly at the parent edge.
        let boundary = |bytes: u64| {
            span.start + (span.end - span.start) * (bytes as f32 / node.allocated as f32)
        };
        let mut start = span.start;
        let children_size = node.allocated.saturating_sub(node.own_blocks);
        let mut remaining = children_size;
        for (index, &id) in node.children.iter().enumerate() {
            if remaining == 0 {
                break;
            }
            let child = &nodes[id];
            let bytes = child.allocated.min(remaining);
            let end = boundary(children_size - remaining + bytes);
            // Fold a sorted tail in O(1) once a child would have no solid interior.
            if (end - start) * self.radii[depth] < 2.0 * HALF_GAP + 1.1 {
                self.sectors.push(Sector {
                    part: Part::Smaller,
                    bytes: remaining,
                    angle: start..boundary(children_size),
                    depth,
                    branch,
                    sibling: index,
                });
                break;
            }
            let branch = if depth == 0 { index } else { branch };
            self.sectors.push(Sector {
                part: Part::Entry(id),
                bytes,
                angle: start..end,
                depth,
                branch,
                sibling: index,
            });
            if child.kind == Kind::Folder {
                self.split(nodes, id, depth + 1, branch, start..end);
            }
            start = end;
            remaining -= bytes;
        }
        if node.own_blocks != 0 {
            self.sectors.push(Sector {
                part: Part::OwnBlocks,
                bytes: node.own_blocks,
                angle: boundary(children_size)..span.end,
                depth,
                branch,
                sibling: node.children.len(),
            });
        }
    }

    fn hit(&self, offset: Vec2) -> Option<&Sector> {
        let radius = offset.length();
        let angle = (offset.angle() + FRAC_PI_2).rem_euclid(TAU);
        self.sectors.iter().find(|sector| {
            let inner = self.radii[sector.depth];
            let outer = self.radii[sector.depth + 1];
            let pad = radial_gap(inner, outer);
            if !(inner + pad..outer - pad).contains(&radius) || !sector.angle.contains(&angle) {
                return false;
            }
            let inset = (side_gap(inner, &sector.angle) / radius).asin();
            angle >= sector.angle.start + inset && angle < sector.angle.end - inset
        })
    }

    fn draw(
        &self,
        painter: &egui::Painter,
        center: Pos2,
        palette: &Palette,
        active: Option<&Sector>,
        total: u64,
        labels: bool,
    ) {
        let mut mesh = egui::Mesh::default();
        for sector in &self.sectors {
            add_sector(
                &mut mesh,
                center,
                self.radii[sector.depth],
                self.radii[sector.depth + 1],
                &sector.angle,
                sector.fill(palette, active),
                painter.pixels_per_point(),
            );
        }
        if !mesh.vertices.is_empty() {
            painter.add(egui::Shape::mesh(mesh));
        }
        if !labels || self.radii[0] < 60.0 {
            return;
        }
        let radius = (self.radii[0] + self.radii[1]) / 2.0;
        let font = FontId::proportional((radius * 0.12).clamp(12.0, 15.0));
        for sector in &self.sectors {
            if sector.depth != 0
                || sector.entry().is_none()
                || active.is_some_and(|s| s.branch != sector.branch)
                || (sector.angle.end - sector.angle.start) * radius < 40.0
            {
                continue;
            }
            let fill = sector.fill(palette, active);
            let ink = if egui::Rgba::from(fill).intensity() > 0.2 {
                Color32::from_rgb(22, 25, 42)
            } else {
                Color32::WHITE
            };
            let label = painter.layout_no_wrap(percent(sector.bytes, total), font.clone(), ink);
            // The label's two innermost corners must fit between the radial cuts.
            let width = (sector.angle.end - sector.angle.start) * (radius - label.size().y * 0.5);
            if label.size().x + 10.0 > width || label.size().y + 6.0 > self.radii[1] - self.radii[0]
            {
                continue;
            }
            let angle = (sector.angle.start + sector.angle.end) / 2.0;
            let pos = center + Vec2::angled(angle - FRAC_PI_2) * radius;
            let rotation = if (FRAC_PI_2..PI + FRAC_PI_2).contains(&angle) {
                angle - PI
            } else {
                angle
            };
            painter.add(
                egui::epaint::TextShape::new(pos - label.size() * 0.5, label, ink)
                    .with_angle_and_anchor(rotation, Align2::CENTER_CENTER),
            );
        }
    }
}

impl Sector {
    fn fill(&self, p: &Palette, active: Option<&Sector>) -> Color32 {
        let fill = if self.entry().is_some() {
            let tint = if self.depth == 0 {
                0.0
            } else {
                0.105 * self.depth as f32 + [0.07, 0.0, 0.12, 0.03, 0.16][self.sibling % 5]
            };
            accent(p, self.branch).lerp_to_gamma(p.bg, tint)
        } else {
            p.muted
        };
        let Some(focus) = active else {
            return fill;
        };
        if std::ptr::eq(focus, self) {
            fill.lerp_to_gamma(p.ink, 0.18)
        } else if self.angle.start < focus.angle.end && self.angle.end > focus.angle.start {
            // Keep the hovered sector's ancestors and descendants in context.
            fill
        } else {
            fill.lerp_to_gamma(
                p.bg,
                if focus.branch == self.branch {
                    0.37
                } else {
                    0.68
                },
            )
        }
    }
}

fn radial_gap(inner: f32, outer: f32) -> f32 {
    HALF_GAP.min((outer - inner) * 0.22)
}

fn side_gap(inner: f32, angle: &Range<f32>) -> f32 {
    if *angle == (0.0..TAU) {
        0.0
    } else {
        HALF_GAP.min((angle.end - angle.start) * inner * 0.22)
    }
}

// The sagitta of a chord of angle a is r*(1-cos(a/2)) <= r*a²/8.
// Target 0.12 physical pixels, leaving room for floating point rounding.
fn steps(span: f32, radius_px: f32) -> usize {
    (span * (radius_px / (8.0 * 0.12)).sqrt()).ceil().max(1.0) as usize
}

// Each spoke runs from transparent to solid to solid to transparent. Additional
// transparent spokes seal only the two radial cuts. A complete circle shares
// vertices across twelve o'clock instead of overlapping two antialiased edges.
fn add_sector(
    mesh: &mut egui::Mesh,
    center: Pos2,
    inner: f32,
    outer: f32,
    angle: &Range<f32>,
    fill: Color32,
    pixels_per_point: f32,
) {
    let span = angle.end - angle.start;
    if span * outer * pixels_per_point < 0.5 {
        return;
    }
    let half_pixel = 0.5 / pixels_per_point;
    let pad = radial_gap(inner, outer);
    let aa = half_pixel.min(pad);
    let radii = [
        inner + pad - aa,
        inner + pad + aa,
        outer - pad - aa,
        outer - pad + aa,
    ];
    let side = side_gap(inner, angle);
    let closed = side == 0.0;
    let edge = half_pixel.min(side);
    let steps = steps(span, outer * pixels_per_point);
    let columns = if closed { steps } else { steps + 3 };
    let base = mesh.vertices.len() as u32;
    mesh.reserve_vertices(columns * 4);
    mesh.reserve_triangles(columns * 6);
    for column in 0..columns {
        let cap = !closed && (column == 0 || column + 1 == columns);
        let step = if closed {
            column
        } else {
            column.saturating_sub(1).min(steps)
        };
        let t = step as f32 / steps as f32;
        // A fixed angular margin makes the outer end wider than the inner one.
        // Instead both end cuts stay parallel to the nominal radial boundaries.
        let inset = if cap { side - edge } else { side + edge };
        for (row, r) in radii.into_iter().enumerate() {
            let theta = angle.start - FRAC_PI_2 + t * span + (1.0 - 2.0 * t) * (inset / r).asin();
            let color = if cap || row == 0 || row == 3 {
                Color32::TRANSPARENT
            } else {
                fill
            };
            mesh.colored_vertex(center + Vec2::angled(theta) * r, color);
        }
        if column == 0 && !closed {
            continue;
        }
        let current = base + 4 * column as u32;
        let previous = if column == 0 {
            base + 4 * (columns as u32 - 1)
        } else {
            current - 4
        };
        for row in 0..3 {
            let a = previous + row;
            let b = current + row;
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(b, a + 1, b + 1);
        }
    }
}

pub(super) fn percent(bytes: u64, total: u64) -> String {
    let share = 100.0 * bytes as f64 / total.max(1) as f64;
    if share > 0.0 && share < 0.1 {
        format!("<{}%", crate::i18n::display::decimal(0.1, 1))
    } else {
        format!("{}%", crate::i18n::display::decimal(share, 1))
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    analysis: &Analysis,
    browser: &super::Browser,
    highlight: Option<NodeId>,
    height: f32,
    labels: bool,
) -> (Option<NodeId>, Option<NodeId>) {
    let folder = browser.folder;
    let node = &analysis.nodes[folder];
    let sense = if node.parent.is_some() {
        Sense::click()
    } else {
        Sense::CLICK
    };
    let (area, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), sense);
    let radius = area.width().min(area.height()) * 0.48;
    if radius < 20.0 || !ui.is_rect_visible(area) {
        return (None, None);
    }
    let chart = Chart::new(&analysis.nodes, folder, radius);
    let center = area.center();
    let pointer = response
        .interact_pointer_pos()
        .or_else(|| response.hover_pos())
        .map(|pos| pos - center);
    let in_center = pointer.is_some_and(|offset| offset.length() < chart.radii[0]);
    let hit = pointer.and_then(|offset| chart.hit(offset));
    let hovered = hit.and_then(Sector::entry);
    let target = if in_center { node.parent } else { hovered };
    if node.parent.is_some() {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, text!("В родительскую папку"))
        });
    }
    let clicked = if response.clicked_by(egui::PointerButton::Primary) {
        target
    } else if response.clicked() {
        node.parent
    } else {
        None
    };
    let selected = if in_center || hit.is_some() {
        hovered
    } else {
        highlight
    };
    let active = selected.and_then(|id| browser.color_index(analysis, id));
    let palette = Palette::from_ctx(ui.ctx());
    let painter = ui.painter().with_clip_rect(area);
    // A nested file can be below the last visible ring. In that case highlight
    // its branch, but retain the precise file name and size in the center.
    let visible = hit.or_else(|| {
        let index = active?;
        let mut branch = None;
        for sector in &chart.sectors {
            if sector.branch == index && sector.entry().is_some() {
                if sector.entry() == selected {
                    return Some(sector);
                }
                if sector.depth == 0 {
                    branch = Some(sector);
                }
            }
        }
        branch
    });
    chart.draw(&painter, center, &palette, visible, node.allocated, labels);

    let hub = chart.radii[0] * 0.95;
    let back = in_center && node.parent.is_some();
    let surface = if back {
        palette.selection
    } else if ui.visuals().dark_mode {
        palette.surface.lerp_to_gamma(palette.raised, 0.47)
    } else {
        palette.surface.lerp_to_gamma(Color32::WHITE, 0.72)
    };
    painter.circle_filled(center, chart.radii[0], palette.surface);
    painter.circle_filled(center, hub, surface);
    if response.has_focus() {
        painter.circle_stroke(center, hub, egui::Stroke::new(1.5, palette.ink));
    }
    let current = selected.filter(|_| active.is_some()).unwrap_or(folder);
    let item = &analysis.nodes[current];
    let name = node_name(analysis, item);
    let color = active.map_or(palette.blue, |index| accent(&palette, index));
    let caption = if item.coverage == Coverage::Partial {
        Some(text!("Папка проверена частично").to_owned())
    } else if current != folder && item.coverage == Coverage::Complete {
        Some(percent(item.allocated, node.allocated))
    } else {
        None
    };
    let show_caption = caption.is_some() && hub >= 50.0;
    let line = |text, y: f32, size, color| {
        let mut job =
            egui::text::LayoutJob::simple_singleline(text, FontId::proportional(size), color);
        let width = 1.84 * hub * (1.0 - y * y).sqrt();
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let label = painter.layout_job(job);
        painter.galley(
            center + egui::vec2(0.0, y * hub) - label.size() * 0.5,
            label,
            color,
        );
    };
    if hub >= 43.0 {
        let rise = if show_caption { 0.50 } else { 0.37 };
        let rect = Rect::from_center_size(
            center - egui::vec2(0.0, hub * rise),
            Vec2::splat((hub * 0.33).clamp(16.0, 32.0)),
        );
        if back {
            icons::paint(ui, rect, icons::Icon::Up, color);
        } else if item.kind == Kind::Folder {
            super::folder_icon(ui, rect, color);
        } else {
            icons::paint(ui, rect, icons::file_icon(&name, false), color);
        }
    }
    if hub >= 34.0 {
        let y = if show_caption {
            -0.14
        } else if hub < 43.0 {
            -0.22
        } else {
            -0.01
        };
        line(name, y, (hub * 0.195).clamp(11.0, 17.0), palette.ink);
    }
    if hub >= 20.0 {
        let offset = if hub < 34.0 {
            0.0
        } else if show_caption || hub < 43.0 {
            0.22
        } else {
            0.36
        };
        let amount = if item.coverage == Coverage::Unavailable {
            row_size(item)
        } else {
            human_size(item.allocated)
        };
        // Reduce the font for a long localized amount before resorting to an ellipsis.
        let size = (hub * 0.34).clamp(12.0, 30.0);
        let width = painter
            .layout_no_wrap(amount.clone(), FontId::proportional(size), palette.ink)
            .size()
            .x;
        let size = (size * (1.64 * hub / width.max(1.0)).min(1.0)).max(10.0);
        line(
            amount,
            offset,
            size,
            if item.coverage == Coverage::Complete {
                palette.ink
            } else {
                palette.yellow
            },
        );
    }
    if show_caption && let Some(caption) = caption {
        line(caption, 0.59, (hub * 0.14).clamp(11.0, 13.0), palette.muted);
    }
    let response = if target.is_some() {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    if let Some(sector) = hit {
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(sector.detail(analysis, node.allocated));
        });
    } else if in_center {
        response.on_hover_ui_at_pointer(|ui| {
            if node.parent.is_some() {
                ui.strong(text!("В родительскую папку"));
            }
            ui.label(node_detail(analysis, folder));
        });
    } else if chart.sectors.is_empty() {
        response.on_hover_text(text!("В этой папке пока нет учтённых блоков"));
    }
    (clicked, hovered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(allocated: u64, parent: Option<NodeId>, children: Vec<NodeId>) -> Node {
        Node::sample(
            if children.is_empty() {
                Kind::File
            } else {
                Kind::Folder
            },
            parent,
            children,
            allocated,
        )
    }

    #[test]
    fn children_use_their_parents_angle_and_partial_totals_include_own_blocks() {
        let mut nodes = [
            node(1000, None, vec![1, 2]),
            node(600, Some(0), vec![3, 4]),
            node(300, Some(0), vec![]),
            node(400, Some(1), vec![]),
            node(200, Some(1), vec![]),
        ];
        nodes[0].own_blocks = 100;
        nodes[0].coverage = Coverage::Partial;
        let chart = Chart::new(&nodes, 0, 200.0);
        for sector in &chart.sectors {
            let share = (sector.angle.end - sector.angle.start) / TAU;
            assert!((share - sector.bytes as f32 / 1000.0).abs() < 1e-5);
        }
        let at = |turn: f32, radius: f32| {
            chart
                .hit(Vec2::angled(turn * TAU - FRAC_PI_2) * radius)
                .map(|s| s.part)
        };
        assert_eq!(at(0.1, 100.0), Some(Part::Entry(1)));
        assert_eq!(at(0.1, 180.0), Some(Part::Entry(3)));
        assert_eq!(at(0.5, 180.0), Some(Part::Entry(4)));
        assert_eq!(at(0.7, 100.0), Some(Part::Entry(2)));
        assert_eq!(at(0.7, 180.0), None);
        assert_eq!(at(0.95, 100.0), Some(Part::OwnBlocks));
        assert_eq!(at(0.0, 0.0), None);
        assert_eq!(at(0.0, 201.0), None);
        assert_eq!(
            chart
                .sectors
                .iter()
                .find(|s| s.entry() == Some(4))
                .unwrap()
                .branch,
            0
        );
        assert_eq!(
            chart
                .sectors
                .iter()
                .find(|s| s.entry() == Some(2))
                .unwrap()
                .branch,
            1
        );
    }

    #[test]
    fn folds_a_wide_tail_without_losing_bytes_and_ignores_zero_size_entries() {
        let nodes = [
            node(
                200_000,
                None,
                std::iter::once(1)
                    .chain(std::iter::repeat_n(2, 100_000))
                    .collect(),
            ),
            node(100_000, Some(0), vec![]),
            node(1, Some(0), vec![]),
        ];
        let chart = Chart::new(&nodes, 0, 200.0);
        assert_eq!(chart.sectors.len(), 2);
        assert_eq!(chart.sectors[1].part, Part::Smaller);
        assert_eq!(chart.sectors[1].bytes, 100_000);
        assert_eq!(chart.sectors[1].angle, PI..TAU);
        let empty = [node(0, None, vec![1]), node(0, Some(0), vec![])];
        assert!(Chart::new(&empty, 0, 100.0).sectors.is_empty());
    }

    #[test]
    fn bounds_deep_rings_and_keeps_mesh_indices_local_to_each_sector() {
        let nodes: Vec<_> = (0usize..8)
            .map(|i| {
                node(
                    100,
                    i.checked_sub(1),
                    if i < 7 { vec![i + 1] } else { vec![] },
                )
            })
            .collect();
        let chart = Chart::new(&nodes, 0, 200.0);
        assert_eq!(chart.sectors.len(), WEIGHTS.len());
        let mut mesh = egui::Mesh::default();
        for sector in &chart.sectors {
            let start = mesh.vertices.len() as u32;
            let indices = mesh.indices.len();
            add_sector(
                &mut mesh,
                Pos2::ZERO,
                chart.radii[sector.depth],
                chart.radii[sector.depth + 1],
                &sector.angle,
                Color32::BLUE,
                2.0,
            );
            assert!(mesh.indices.len() > indices);
            assert!(mesh.indices[indices..]
                .iter()
                .all(|i| *i >= start && (*i as usize) < mesh.vertices.len()));
        }
    }

    #[test]
    fn transparent_fringe_is_one_physical_pixel_on_all_four_sides() {
        for dpi in [1.0, 1.5, 2.0, 3.0] {
            let mut mesh = egui::Mesh::default();
            add_sector(
                &mut mesh,
                Pos2::ZERO,
                80.0,
                150.0,
                &(0.0..FRAC_PI_2),
                Color32::BLUE,
                dpi,
            );
            let vertices = &mesh.vertices;
            let end = vertices.len() - 4;
            for (index, v) in vertices.iter().enumerate() {
                let edge = index < 4 || index >= end || matches!(index % 4, 0 | 3);
                assert_eq!(
                    v.color,
                    if edge {
                        Color32::TRANSPARENT
                    } else {
                        Color32::BLUE
                    }
                );
            }
            let close = |a: f32, b: f32| assert!((a - b).abs() < 0.0002, "{a} != {b}");
            for row in [1, 2] {
                let x = vertices[row].pos.x;
                let y = -vertices[end + row].pos.y;
                close((vertices[4 + row].pos.x - x) * dpi, 1.0);
                close((-vertices[end - 4 + row].pos.y - y) * dpi, 1.0);
                close(x + 0.5 / dpi, HALF_GAP);
                close(y + 0.5 / dpi, HALF_GAP);
            }
            for spoke in vertices.as_chunks::<4>().0 {
                let radius = |row: usize| spoke[row].pos.distance(Pos2::ZERO);
                close((radius(1) - radius(0)) * dpi, 1.0);
                close((radius(3) - radius(2)) * dpi, 1.0);
            }
        }
    }

    #[test]
    fn a_full_ring_has_shared_seam_vertices_and_subpixel_chord_error() {
        let mut previous = 0;
        for dpi in [1.0, 2.0, 3.0] {
            let mut mesh = egui::Mesh::default();
            add_sector(
                &mut mesh,
                Pos2::ZERO,
                80.0,
                235.0,
                &(0.0..TAU),
                Color32::BLUE,
                dpi,
            );
            let vertices = &mesh.vertices;
            assert!(vertices.len() > previous);
            previous = vertices.len();
            let last = (vertices.len() - 4) as u32;
            assert!(mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .any(|t| t.contains(&last) && t.contains(&0)));
            for (i, spoke) in vertices.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(spoke[1].color, Color32::BLUE);
                assert_eq!(spoke[2].color, Color32::BLUE);
                let a = spoke[3].pos;
                let b = vertices[((i + 1) * 4 + 3) % vertices.len()].pos;
                let midpoint = a.lerp(b, 0.5);
                assert!((a.distance(Pos2::ZERO) - midpoint.distance(Pos2::ZERO)) * dpi < 0.15);
            }
        }
    }

    #[test]
    fn picking_respects_both_gaps_and_keeps_the_full_circle_seam_active() {
        let nodes = [
            node(100, None, vec![1, 2]),
            node(50, Some(0), vec![3]),
            node(50, Some(0), vec![]),
            node(50, Some(1), vec![]),
        ];
        let chart = Chart::new(&nodes, 0, 200.0);
        assert!(chart.hit(egui::vec2(0.2, -100.0)).is_none());
        assert!(chart.hit(egui::vec2(chart.radii[1], 0.0)).is_none());
        assert_eq!(
            chart.hit(egui::vec2(1.0, -100.0)).and_then(Sector::entry),
            Some(1)
        );
        assert_eq!(
            chart.hit(egui::vec2(-1.0, -100.0)).and_then(Sector::entry),
            Some(2)
        );
        let full = Chart::new(&nodes, 1, 200.0);
        assert_eq!(
            full.hit(egui::vec2(0.0, -100.0)).and_then(Sector::entry),
            Some(3)
        );
    }
}
