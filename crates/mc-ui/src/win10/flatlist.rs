/* crates/mc-ui/src/win10/flatlist.rs
 *
 * Copyright 2026 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Flat Win32 list of the Details and Services tabs: frame line, single-line header, 19 px rows
//! (docs/win10-spec/spec.md, "Details tab", "Services tab").

use std::sync::Arc;

use egui::{Align, Id, Pos2, Rect, Ui, pos2, vec2};
use mc_core::config::SortOrder;
use mc_core::table::RowIcon;

use mc_core::config::{parse_widths, serialize_widths};

use super::listview::{self, ColumnHeader, HeaderKind, ListState};
use super::paint::{self, Font};
use super::{metrics as m, palette as pal, processes};
use crate::cx::Cx;

pub const ROW_H: f32 = 19.;
/// Frame line 12 px below the tab strip (y 89)
const FRAME_DY: f32 = 12.;

pub struct FlatColumn {
    pub title: String,
    pub width: f32,
    pub align: Align,
}

pub struct FlatRow {
    pub key: String,
    pub icon: Option<RowIcon>,
    pub cells: Vec<String>,
    /// Several GPU columns can share a telemetry explanation.
    pub tooltips: Vec<Option<Arc<str>>>,
}

/// Navigate by identity without formatting rows outside the viewport.
pub trait FlatListItem {
    fn matches_key(&self, key: &str) -> bool;
    fn row(&self) -> &FlatRow;
}

impl FlatListItem for FlatRow {
    fn matches_key(&self, key: &str) -> bool {
        self.key == key
    }

    fn row(&self) -> &FlatRow {
        self
    }
}

#[derive(Default)]
pub struct FlatResponse {
    /// Header clicked: the list's sort changed
    pub sorted: bool,
    /// Sort, column order or widths changed (to be saved)
    pub changed: bool,
    pub double_clicked: Option<String>,
    pub context_menu: Option<(String, Pos2)>,
    pub header_context_menu: Option<Pos2>,
}

pub struct FlatList {
    pub list: ListState,
    /// Sorted column (logical index, as in the page's column definitions)
    pub sort_column: usize,
    pub sort_order: SortOrder,
    pub selected: Option<String>,
    /// The selected row has to be scrolled into view
    reveal: bool,
    id: &'static str,
    /// Persistent ids of the logical columns
    ids: &'static [&'static str],
    /// Widths per logical column
    widths: Vec<f32>,
    /// Display order: logical column index per position (the first column stays first)
    order: Vec<usize>,
    visible: Vec<bool>,
}

impl FlatList {
    pub fn new(
        id: &'static str,
        ids: &'static [&'static str],
        widths: &[f32],
        sort_column: usize,
    ) -> Self {
        Self {
            list: ListState::new(widths),
            sort_column,
            sort_order: SortOrder::Ascending,
            selected: None,
            reveal: false,
            id,
            ids,
            widths: widths.to_vec(),
            order: (0..widths.len()).collect(),
            visible: vec![true; widths.len()],
        }
    }

    /// Selects a row and scrolls to it when the list is drawn.
    pub(crate) fn reveal(&mut self, key: String) {
        self.selected = Some(key);
        self.reveal = true;
    }

    /// Applies saved widths (`id=w;…`), order (`id;…`) and sort.
    pub fn restore(&mut self, widths: &str, order: &str, sort: &str, sort_order: SortOrder) {
        let saved = parse_widths(widths);
        for (i, id) in self.ids.iter().enumerate() {
            if let Some(w) = saved.get(*id) {
                self.widths[i] = w.max(24.);
            }
        }
        let mut new_order: Vec<usize> = order
            .split(';')
            .filter_map(|id| self.ids.iter().position(|x| *x == id))
            .filter(|i| *i != 0)
            .collect();
        let mut seen = std::collections::HashSet::new();
        new_order.retain(|index| seen.insert(*index));
        let mut full = vec![0];
        full.extend(new_order.iter().copied());
        for i in 1..self.ids.len() {
            if !full.contains(&i) {
                full.push(i);
            }
        }
        self.order = full;
        if let Some(i) = self.ids.iter().position(|x| *x == sort) {
            self.sort_column = i;
            self.sort_order = if sort_order == SortOrder::Descending {
                SortOrder::Descending
            } else {
                SortOrder::Ascending
            };
        }
    }

    /// Current (widths, order, sort column id) for the settings.
    pub fn saved(&self) -> (String, String, String) {
        let widths = serialize_widths(self.ids.iter().copied().zip(self.widths.iter().copied()));
        let order = self
            .order
            .iter()
            .map(|i| self.ids[*i])
            .collect::<Vec<_>>()
            .join(";");
        (widths, order, self.ids[self.sort_column].to_owned())
    }

    pub fn set_visible(&mut self, ids: &str) {
        for (index, id) in self.ids.iter().enumerate() {
            self.visible[index] = index == 0 || ids.split(';').any(|saved| saved == *id);
        }
    }

    pub fn visible_columns(&self) -> String {
        self.ids
            .iter()
            .zip(&self.visible)
            .filter(|(_, visible)| **visible)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>()
            .join(";")
    }

    pub fn column_visible(&self, index: usize) -> bool {
        self.visible[index]
    }

    pub fn toggle_column(&mut self, index: usize) {
        if index != 0 {
            self.visible[index] = !self.visible[index];
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        cx: &mut Cx,
        content: Rect,
        columns: &[FlatColumn],
        rows: &[impl FlatListItem],
    ) -> FlatResponse {
        let mut out = FlatResponse::default();
        let shown: Vec<_> = self
            .order
            .iter()
            .copied()
            .filter(|&i| self.visible[i])
            .collect();
        if !self.list.is_resizing() {
            self.list.widths = shown.iter().map(|&l| self.widths[l]).collect();
        }
        let horizontal = listview::horizontal_scrollbar(ui, content, &mut self.list);
        let frame_y = content.top() + FRAME_DY;
        paint::hline(
            ui.painter(),
            content.left(),
            content.right() - 1.,
            frame_y,
            pal::LIST_FRAME,
        );
        let header = Rect::from_min_max(
            pos2(content.left(), frame_y + 1.),
            pos2(
                content.right() - m::SCROLLBAR_W,
                frame_y + 1. + HeaderKind::Flat.height(),
            ),
        );
        let body = Rect::from_min_max(
            pos2(content.left(), header.bottom()),
            pos2(
                content.right() - m::SCROLLBAR_W,
                content.bottom() - horizontal,
            ),
        );
        let track = Rect::from_min_max(
            pos2(body.right(), frame_y + 1.),
            pos2(content.right(), body.bottom()),
        );

        // Header in display order
        let headers: Vec<ColumnHeader> = self
            .order
            .iter()
            .filter(|&&l| self.visible[l])
            .map(|&l| ColumnHeader {
                title: columns[l].title.clone(),
                summary: None,
                align: columns[l].align,
                sort: if l == self.sort_column {
                    self.sort_order
                } else {
                    SortOrder::None
                },
                alert: false,
            })
            .collect();
        let response = listview::header(ui, header, HeaderKind::Flat, &headers, &mut self.list);
        out.header_context_menu = response.context_menu;
        if response.resized {
            for (pos, &l) in shown.iter().enumerate() {
                self.widths[l] = self.list.widths[pos];
            }
            out.changed = true;
        }
        if let Some((from, to)) = response.moved {
            let source = self.order.iter().position(|l| *l == shown[from]).unwrap();
            let target = self.order.iter().position(|l| *l == shown[to]).unwrap();
            let moved = self.order.remove(source);
            self.order.insert(target, moved);
            out.changed = true;
        }
        if let Some(i) = response.clicked.map(|pos| shown[pos]) {
            out.changed = true;
            if i == self.sort_column {
                self.sort_order = match self.sort_order {
                    SortOrder::Ascending => SortOrder::Descending,
                    _ => SortOrder::Ascending,
                };
            } else {
                self.sort_column = i;
                self.sort_order = SortOrder::Ascending;
            }
            out.sorted = true;
        }

        self.handle_keys(ui, rows, body.height());
        let count = rows.len();
        listview::scrollbar(
            ui,
            track,
            &mut self.list,
            ROW_H,
            count as f32 * ROW_H,
            body.height(),
        );
        let (range, interaction) = listview::rows(
            ui,
            Id::new((self.id, "rows")),
            body,
            &mut self.list,
            ROW_H,
            count,
        );
        let painter = ui.painter().with_clip_rect(body);
        let spans = self.list.columns(content.left());
        for index in range {
            let row = rows[index].row();
            let top = listview::row_top(body, &self.list, ROW_H, index);
            if self.selected.as_deref() == Some(row.key.as_str()) {
                paint::fill(
                    &painter,
                    body.left(),
                    top,
                    body.right() - 1.,
                    top + ROW_H - 1.,
                    pal::SELECTION,
                );
            } else if interaction.hovered == Some(index) {
                paint::fill(
                    &painter,
                    body.left(),
                    top,
                    body.right() - 1.,
                    top + ROW_H - 1.,
                    pal::HOVER,
                );
            }
            for (i, &l) in shown.iter().enumerate() {
                let (column, text) = (&columns[l], &row.cells[l]);
                let (x0, sep) = spans[i];
                if let Some(Some(tooltip)) = row.tooltips.get(l) {
                    let rect =
                        Rect::from_min_max(pos2(x0, top), pos2(sep, top + ROW_H)).intersect(body);
                    if rect.is_positive() {
                        ui.interact(
                            rect,
                            Id::new((self.id, index, l, "tip")),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(&**tooltip);
                    }
                }
                let cell = painter.with_clip_rect(
                    Rect::from_min_max(pos2(x0, top), pos2(sep - 1., top + ROW_H)).intersect(body),
                );
                let mut x = x0 + 7.;
                if i == 0
                    && let Some(icon) = &row.icon
                {
                    let rect = Rect::from_min_size(pos2(x0 + 5., top + 2.), vec2(16., 16.));
                    match icon {
                        RowIcon::Service(_) => flat_service_glyph(&cell, rect),
                        _ => processes::row_icon(&cell, ui.ctx(), cx, icon, rect),
                    }
                    x = x0 + 23.;
                }
                match column.align {
                    Align::Max => paint::text(
                        &cell,
                        sep - 7.,
                        top + 5.,
                        text,
                        Font::Body,
                        pal::TEXT,
                        Align::Max,
                    ),
                    _ => {
                        let text = paint::elide(&painter, text, Font::Body, sep - 4. - x);
                        paint::text(&cell, x, top + 5., &text, Font::Body, pal::TEXT, Align::Min)
                    }
                };
            }
        }
        if let Some(index) = interaction.clicked {
            self.selected = Some(rows[index].row().key.clone());
        }
        if let Some(index) = interaction.double_clicked {
            out.double_clicked = Some(rows[index].row().key.clone());
        }
        if let Some((index, pos)) = interaction.context_menu {
            self.selected = Some(rows[index].row().key.clone());
            out.context_menu = Some((rows[index].row().key.clone(), pos));
        }
        out
    }

    fn handle_keys(&mut self, ui: &Ui, rows: &[impl FlatListItem], view_h: f32) {
        if std::mem::take(&mut self.reveal)
            && let Some(key) = &self.selected
            && let Some(index) = rows.iter().position(|row| row.matches_key(key))
        {
            self.list.scroll_to_row(index, ROW_H, view_h);
        }
        if !ui.is_enabled() || rows.is_empty() || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (up, down) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
            )
        });
        if !(up || down) {
            return;
        }
        let current = self
            .selected
            .as_deref()
            .and_then(|k| rows.iter().position(|r| r.matches_key(k)));
        let next = match current {
            Some(i) if up => i.saturating_sub(1),
            Some(i) => (i + 1).min(rows.len() - 1),
            None => 0,
        };
        self.selected = Some(rows[next].row().key.clone());
        self.list.scroll_to_row(next, ROW_H, view_h);
    }
}

/// Small service glyph used in the flat service list; same visual and geometry
/// as the pre-PR21 list. The larger cgroup/service-process icons keep their own
/// semantics and geometry.
fn flat_service_glyph(painter: &egui::Painter, rect: Rect) {
    let color = pal::resolve(painter.ctx(), pal::SERVICES_ICON);
    let c = rect.center();
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.;
        let (s, co) = a.sin_cos();
        painter.line_segment(
            [c + vec2(co, s) * 4.5, c + vec2(co, s) * 7.],
            egui::Stroke::new(2.2, color),
        );
    }
    painter.circle_stroke(c, 4.2, egui::Stroke::new(2., color));
}

/// A gear with smooth teeth, in steps of the 16×16 grid.
struct Gear {
    center: egui::Vec2,
    teeth: usize,
    /// Direction of the first tooth, radians
    turn: f32,
    /// Radius of the hole
    hole: f32,
}

/// Geometry independent of the row, scale and theme. There are exactly three
/// fixed gear outlines in the UI, so keep one immutable template of each.
struct GearTemplate {
    samples: Vec<(egui::Vec2, f32)>,
    indices: Vec<u32>,
}

impl GearTemplate {
    fn new(gear: &Gear) -> Self {
        let steps = gear.teeth as u32 * 12;
        let mut samples = Vec::with_capacity(steps as usize);
        let mut indices = Vec::with_capacity(steps as usize * 18);
        for step in 0..steps {
            let angle = step as f32 * std::f32::consts::TAU / steps as f32;
            samples.push((egui::Vec2::angled(angle), gear.outline(angle)));
            let base = step * 4;
            let next = (base + 4) % (steps * 4);
            for ring in 0..3 {
                indices.extend_from_slice(&[
                    base + ring,
                    base + ring + 1,
                    next + ring,
                    next + ring,
                    base + ring + 1,
                    next + ring + 1,
                ]);
            }
        }
        Self { samples, indices }
    }
}

impl Gear {
    /// Pitch radius per tooth. The same for both gears, otherwise they could not turn together.
    const MODULE: f32 = 0.48;
    /// Height of the wave of teeth above and below its middle
    const WAVE: f32 = 0.6;
    /// Distance of that middle from the pitch circle: the play between the gears
    const PLAY: f32 = 0.05;

    const LARGE_CENTER: egui::Vec2 = vec2(6.4, 9.6);

    /// A large and a small gear in mesh: a tooth of the second is in a gap of the first.
    fn pair() -> [Self; 2] {
        use std::f32::consts::{FRAC_PI_4, PI};
        let large = Self {
            center: Self::LARGE_CENTER,
            teeth: 12,
            turn: 0., // a gap points at the small gear, up and right
            hole: 2.,
        };
        let teeth = 6;
        let distance = Self::MODULE * (large.teeth + teeth) as f32;
        let small = Self {
            center: large.center + egui::Vec2::angled(-FRAC_PI_4) * distance,
            teeth,
            turn: PI - FRAC_PI_4,
            hole: 1.,
        };
        [large, small]
    }

    fn pitch_radius(&self) -> f32 {
        Self::MODULE * self.teeth as f32
    }

    /// Radius of the outline in a direction
    fn outline(&self, angle: f32) -> f32 {
        self.pitch_radius() - Self::PLAY
            + Self::WAVE * (self.teeth as f32 * (angle - self.turn)).cos()
    }

    fn mesh(
        &self,
        template: &GearTemplate,
        center: Pos2,
        unit: f32,
        soft: f32,
        color: egui::Color32,
    ) -> egui::Mesh {
        let hole = self.hole * unit;
        let mut mesh = egui::Mesh {
            vertices: Vec::with_capacity(template.samples.len() * 4),
            indices: template.indices.clone(),
            ..Default::default()
        };
        for &(direction, edge) in &template.samples {
            let edge = edge * unit;
            for (radius, color) in [
                (hole - soft, egui::Color32::TRANSPARENT),
                (hole + soft, color),
                (edge - soft, color),
                (edge + soft, egui::Color32::TRANSPARENT),
            ] {
                mesh.colored_vertex(center + direction * radius, color);
            }
        }
        mesh
    }

    fn paint(
        &self,
        template: &GearTemplate,
        painter: &egui::Painter,
        center: Pos2,
        unit: f32,
        color: egui::Color32,
    ) {
        let soft = 0.5 / painter.pixels_per_point(); // half of an antialiased edge
        painter.add(self.mesh(template, center, unit, soft, color));
    }
}

/// Own service glyph: a large gear and a small one in mesh.
pub fn service_glyph(painter: &egui::Painter, rect: Rect) {
    if !super::glyphs::paint_service(painter, rect) {
        service_glyph_direct(painter, rect);
    }
}

/// Physical center of the large gear, snapped exactly as in the direct drawing.
/// The atlas uses this anchor rather than rounding the top-left corner of the box.
pub(super) fn service_glyph_anchor(rect: Rect, ppp: f32) -> egui::Vec2 {
    let unit = rect.width() / 16.;
    ((rect.min.to_vec2() + Gear::LARGE_CENTER * unit) * ppp).round()
}

/// The original direct drawing; also used to rasterize the optional sprite.
pub(super) fn service_glyph_direct(painter: &egui::Painter, rect: Rect) {
    let ppp = painter.pixels_per_point();
    let unit = rect.width() / 16.;
    let color = pal::resolve(painter.ctx(), pal::SERVICES_ICON);
    let [large, small] = Gear::pair();
    // The centre of the large gear on a whole physical pixel keeps its opposite teeth equal
    let origin = service_glyph_anchor(rect, ppp) / ppp - large.center * unit;
    static LARGE: std::sync::OnceLock<GearTemplate> = std::sync::OnceLock::new();
    static SMALL: std::sync::OnceLock<GearTemplate> = std::sync::OnceLock::new();
    for (gear, cache) in [(large, &LARGE), (small, &SMALL)] {
        let center = (origin + gear.center * unit).to_pos2();
        gear.paint(
            cache.get_or_init(|| GearTemplate::new(&gear)),
            painter,
            center,
            unit,
            color,
        );
    }
}

/// The small gear of the service glyph alone, `unit` points per step of the 16×16 grid.
pub(super) fn small_gear(painter: &egui::Painter, center: Pos2, unit: f32) {
    let [_, small] = Gear::pair();
    // A tooth up and one down
    let gear = Gear {
        turn: std::f32::consts::FRAC_PI_2,
        ..small
    };
    let color = pal::resolve(painter.ctx(), pal::SERVICES_ICON);
    static TEMPLATE: std::sync::OnceLock<GearTemplate> = std::sync::OnceLock::new();
    gear.paint(
        TEMPLATE.get_or_init(|| GearTemplate::new(&gear)),
        painter,
        center,
        unit,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 4] = ["name", "pid", "cpu", "memory"];

    #[test]
    fn cached_gear_mesh_matches_the_original_at_all_tested_scales_and_colours() {
        let original = |gear: &Gear, center: Pos2, unit: f32, soft: f32, color| {
            let hole = gear.hole * unit;
            let steps = gear.teeth as u32 * 12;
            let mut mesh = egui::Mesh::default();
            for step in 0..steps {
                let angle = step as f32 * std::f32::consts::TAU / steps as f32;
                let edge = gear.outline(angle) * unit;
                let rings = [
                    (hole - soft, egui::Color32::TRANSPARENT),
                    (hole + soft, color),
                    (edge - soft, color),
                    (edge + soft, egui::Color32::TRANSPARENT),
                ];
                let base = mesh.vertices.len() as u32;
                let count = rings.len() as u32;
                for (radius, color) in rings {
                    mesh.colored_vertex(center + egui::Vec2::angled(angle) * radius, color);
                }
                let next = (base + count) % (steps * count);
                for ring in 0..count - 1 {
                    mesh.add_triangle(base + ring, base + ring + 1, next + ring);
                    mesh.add_triangle(next + ring, base + ring + 1, next + ring + 1);
                }
            }
            mesh
        };
        let [large, small] = Gear::pair();
        let [_, alone_base] = Gear::pair();
        let alone = Gear {
            turn: std::f32::consts::FRAC_PI_2,
            ..alone_base
        };
        for gear in [large, small, alone] {
            let template = GearTemplate::new(&gear);
            for ppp in [0.75, 1., 1.25, 1.5, 2., 4.] {
                for unit in [0.5, 1., 1.25] {
                    for color in [
                        egui::Color32::WHITE,
                        pal::SERVICES_ICON,
                        egui::Color32::BLACK,
                    ] {
                        let center = egui::pos2(11.25, 28.5);
                        let soft = 0.5 / ppp;
                        let a = original(&gear, center, unit, soft, color);
                        let b = gear.mesh(&template, center, unit, soft, color);
                        assert_eq!(a.vertices, b.vertices, "{ppp}/{unit}/{color:?}");
                        assert_eq!(a.indices, b.indices);
                        assert_eq!(a.texture_id, b.texture_id);
                    }
                }
            }
        }
    }

    /// The two gears of the service icon could really turn together.
    #[test]
    fn gears_of_the_service_icon_mesh() {
        use std::f32::consts::TAU;
        let [large, small] = Gear::pair();
        let distance = (small.center - large.center).length();
        assert!((distance - large.pitch_radius() - small.pitch_radius()).abs() < 1e-4);

        // Any position while they turn: no point is inside both
        let inside = |gear: &Gear, turned: f32, point: egui::Vec2| {
            let from = point - gear.center;
            from.length() < gear.outline(from.angle() - turned)
        };
        for turn in 0..12 {
            let turned = turn as f32 / 12. * TAU / large.teeth as f32;
            let back = -turned * large.teeth as f32 / small.teeth as f32;
            for y in 0..160 {
                for x in 0..160 {
                    let point = vec2(x as f32, y as f32) / 10.;
                    assert!(
                        !(inside(&large, turned, point) && inside(&small, back, point)),
                        "teeth collide at {point:?}, turned by {turned}"
                    );
                }
            }
        }

        // Both fit the 16×16 grid
        for gear in [&large, &small] {
            for step in 0..360 {
                let angle = (step as f32).to_radians();
                let point = gear.center + egui::Vec2::angled(angle) * gear.outline(angle);
                assert!(
                    point.min_elem() >= 0. && point.max_elem() <= 16.,
                    "{point:?}"
                );
            }
        }
    }

    #[test]
    fn restore_and_save_round_trip() {
        let mut list = FlatList::new("t", &IDS, &[100., 50., 40., 80.], 0);
        list.restore(
            "pid=70;memory=120;bogus=5",
            "memory;name;cpu",
            "memory",
            SortOrder::Descending,
        );
        let (widths, order, sort) = list.saved();
        assert_eq!(widths, "name=100;pid=70;cpu=40;memory=120");
        // Name stays first; unknown/missing columns are appended
        assert_eq!(order, "name;memory;cpu;pid");
        assert_eq!(sort, "memory");
        assert_eq!(list.sort_order, SortOrder::Descending);

        let mut again = FlatList::new("t", &IDS, &[100., 50., 40., 80.], 0);
        again.restore(&widths, &order, &sort, SortOrder::Descending);
        assert_eq!(again.saved(), (widths, order, sort));
        again.set_visible("memory;cpu");
        assert_eq!(again.visible_columns(), "name;cpu;memory");
        assert_eq!(
            again
                .order
                .iter()
                .copied()
                .filter(|&l| again.visible[l])
                .collect::<Vec<_>>(),
            vec![0, 3, 2]
        );
        again.toggle_column(1);
        assert!(again.column_visible(1));
        assert_eq!(
            again.saved(),
            list.saved(),
            "hiding never discards order or widths"
        );
    }
}
