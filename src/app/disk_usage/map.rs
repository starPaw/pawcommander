use super::{
    accent, human_size, node_detail, node_name, row_size, text, Analysis, Coverage, Kind, NodeId,
};
use crate::{icons, theme::Palette, vfs::usage::Node};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::ops::Range;

// The first ring should be easy to hit even in the compact tree inspector.
const WEIGHTS: [f32; 4] = [1.0, 0.77, 0.57, 0.45];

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
            Part::Entry(id) => node_detail(analysis, &analysis.nodes[id]),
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
        chart.split(nodes, folder, 0, 0, 0.0..TAU);
        let levels = chart.sectors.iter().map(|s| s.depth + 1).max().unwrap_or(1);
        let unit = (radius - chart.radii[0]) / WEIGHTS[..levels].iter().sum::<f32>();
        for (i, weight) in WEIGHTS[..levels].iter().enumerate() {
            chart.radii[i + 1] = chart.radii[i] + weight * unit;
        }
        chart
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
            // Children are sorted by descending allocation. Once the arc is narrower
            // than two points, fold the entire tail in O(1), even for a 100k-file scan.
            if (end - start) * self.radii[0] < 2.0 {
                self.sectors.push(Sector {
                    part: Part::Smaller,
                    bytes: remaining,
                    angle: start..boundary(children_size),
                    depth,
                    branch,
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
            });
        }
    }

    fn hit(&self, offset: Vec2) -> Option<&Sector> {
        let radius = offset.length();
        let angle = (offset.angle() + FRAC_PI_2).rem_euclid(TAU);
        self.sectors.iter().find(|s| {
            (self.radii[s.depth]..self.radii[s.depth + 1]).contains(&radius)
                && s.angle.contains(&angle)
        })
    }

    fn draw(
        &self,
        painter: &egui::Painter,
        center: Pos2,
        palette: &Palette,
        active: Option<usize>,
        total: u64,
    ) {
        let mut mesh = egui::Mesh::default();
        for sector in &self.sectors {
            let inner = self.radii[sector.depth];
            let outer = self.radii[sector.depth + 1];
            let mut fill = if let Some(id) = sector.entry() {
                let tint = if sector.depth == 0 {
                    0.0
                } else {
                    0.12 * sector.depth as f32 + 0.04 * (id % 4) as f32
                };
                accent(palette, sector.branch).lerp_to_gamma(palette.bg, tint)
            } else {
                palette.muted
            };
            if let Some(branch) = active
                && (branch != sector.branch || (sector.depth == 0 && sector.entry().is_none()))
            {
                fill = fill.lerp_to_gamma(palette.bg, 0.7);
            }
            add_sector(&mut mesh, center, inner, outer, &sector.angle, fill);
        }
        if !mesh.vertices.is_empty() {
            painter.add(egui::Shape::mesh(mesh));
        }
        // Keep small inspectors uncluttered. Rotate percentages along the tangent
        // and flip the bottom half of the circle so labels stay upright.
        if self.radii[0] >= 72.0 && active.is_none() {
            let radius = (self.radii[0] + self.radii[1]) / 2.0;
            for sector in &self.sectors {
                if sector.depth != 0
                    || sector.entry().is_none()
                    || (sector.angle.end - sector.angle.start) * radius < 54.0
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
                let ink = if accent(palette, sector.branch).intensity() > 0.5 {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                };
                let label = painter.layout_no_wrap(
                    percent(sector.bytes, total),
                    FontId::proportional(12.0),
                    ink,
                );
                painter.add(
                    egui::epaint::TextShape::new(pos - label.size() * 0.5, label, ink)
                        .with_angle_and_anchor(rotation, Align2::CENTER_CENTER),
                );
            }
        }
    }
}

// One annular triangle strip per sector, all in a single mesh. Gaps separate
// siblings without drawing a stroke over the smallest slices.
fn add_sector(
    mesh: &mut egui::Mesh,
    center: Pos2,
    inner: f32,
    outer: f32,
    angle: &Range<f32>,
    fill: Color32,
) {
    let span = angle.end - angle.start;
    if span * outer < 0.5 {
        return;
    }
    let gap = (0.8 / inner).min(span * 0.18);
    let steps = ((span * outer / 6.0).ceil() as usize).max(1);
    for step in 0..=steps {
        let theta = angle.start + gap + (span - gap * 2.0) * step as f32 / steps as f32;
        let direction = Vec2::angled(theta - FRAC_PI_2);
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(center + direction * inner, fill);
        mesh.colored_vertex(center + direction * (outer - 1.5), fill);
        if step != 0 {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i, i - 1, i + 1);
        }
    }
}

pub(super) fn percent(bytes: u64, total: u64) -> String {
    format!(
        "{}%",
        crate::i18n::display::decimal(100.0 * bytes as f64 / total.max(1) as f64, 1)
    )
}

pub(super) fn show(
    ui: &mut egui::Ui,
    analysis: &Analysis,
    browser: &super::Browser,
    highlight: Option<NodeId>,
    height: f32,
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
    let selected = hovered.or(highlight);
    let active = selected.and_then(|id| browser.color_index(analysis, id));
    let palette = Palette::from_ctx(ui.ctx());
    let painter = ui.painter().with_clip_rect(area);
    // A row can identify a tiny child folded into the neutral tail. Keep its
    // name in the hub without dimming the entire chart in that case.
    let visible = active.filter(|&index| {
        chart
            .sectors
            .iter()
            .any(|s| s.depth == 0 && s.branch == index && s.entry().is_some())
    });
    chart.draw(&painter, center, &palette, visible, node.allocated);

    let hub = chart.radii[0] - 2.0;
    painter.circle_filled(
        center,
        hub,
        if in_center && node.parent.is_some() {
            palette.selection
        } else {
            palette.surface
        },
    );
    if response.has_focus() {
        painter.circle_stroke(center, hub, egui::Stroke::new(1.5, palette.ink));
    }
    let current = selected.filter(|_| active.is_some()).unwrap_or(folder);
    let item = &analysis.nodes[current];
    let name = node_name(analysis, item);
    let color = active.map_or(palette.blue, |index| accent(&palette, index));
    let font = (hub * 0.25).clamp(11.0, 22.0);
    let line = |text, y, size, color| {
        let mut job =
            egui::text::LayoutJob::simple_singleline(text, FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(1.70 * hub);
        let label = painter.layout_job(job);
        painter.galley(
            center + egui::vec2(0.0, y) - label.size() * 0.5,
            label,
            color,
        );
    };
    if hub >= 42.0 {
        let icon = if in_center && node.parent.is_some() {
            icons::Icon::Up
        } else {
            icons::file_icon(&name, item.kind == Kind::Folder)
        };
        icons::paint(
            ui,
            Rect::from_center_size(center - egui::vec2(0.0, hub * 0.49), Vec2::splat(font)),
            icon,
            color,
        );
    }
    if hub >= 34.0 {
        line(name, -0.15 * hub, (font * 0.75).max(11.0), palette.ink);
    }
    if hub >= 20.0 {
        let offset = if hub >= 34.0 { 0.26 * hub } else { 0.0 };
        line(
            if item.coverage == Coverage::Unavailable {
                row_size(item)
            } else {
                human_size(item.allocated)
            },
            offset,
            font,
            if item.coverage == Coverage::Complete {
                palette.ink
            } else {
                palette.yellow
            },
        );
    }
    if hub >= 48.0 {
        if item.coverage == Coverage::Partial {
            line(
                text!("Папка проверена частично").into(),
                0.57 * hub,
                11.0,
                palette.muted,
            );
        } else if current != folder {
            line(
                percent(item.allocated, node.allocated),
                0.57 * hub,
                11.0,
                palette.muted,
            );
        }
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
            ui.label(node_detail(analysis, node));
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
        Node {
            path: Default::default(),
            kind: if children.is_empty() {
                Kind::File
            } else {
                Kind::Folder
            },
            parent,
            children,
            allocated,
            own_blocks: 0,
            logical: 0,
            hard_link: false,
            issue: None,
            coverage: Coverage::Complete,
        }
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
            );
            assert!(mesh.indices.len() > indices);
            assert!(mesh.indices[indices..]
                .iter()
                .all(|i| *i >= start && (*i as usize) < mesh.vertices.len()));
        }
    }
}
