/* crates/mc-ui/src/win10/paint.rs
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

//! Pixel-exact drawing helpers. Coordinates are logical points with the window's top-left at
//! (0, 0); rectangles are given as *inclusive* pixel ranges like in docs/win10-spec/spec.md.

use egui::{Align, Color32, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2};

use super::{fonts, metrics as m};

/// Fills the inclusive pixel rectangle `x0..=x1` × `y0..=y1`. Painted as a plain mesh: egui's
/// rect tessellation feathers thin rectangles into line segments, which loses single pixels.
pub fn fill(painter: &Painter, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32) {
    let color = super::palette::resolve(painter.ctx(), color);
    if x1 < x0 || y1 < y0 {
        return;
    }
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(
        Rect::from_min_max(pos2(x0, y0), pos2(x1 + 1., y1 + 1.)),
        color,
    );
    painter.add(Shape::mesh(mesh));
}

/// Physical pixel cell of logical pixel `v`: it starts at the rounded position and is
/// `round(scale)` pixels long, so 1 px lines keep one thickness at fractional scales.
fn cell(v: f32, ppp: f32) -> (f32, f32) {
    let start = (v * ppp).round();
    (start, start + ppp.round().max(1.))
}

/// Fills a rectangle given in physical pixels; `color` is already resolved for the theme.
pub(super) fn mesh_rect(
    painter: &Painter,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    color: Color32,
) {
    let ppp = painter.ctx().pixels_per_point();
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(
        Rect::from_min_max(pos2(left / ppp, top / ppp), pos2(right / ppp, bottom / ppp)),
        color,
    );
    painter.add(Shape::mesh(mesh));
}

/// Snap the inclusive span's boundaries independently, keeping only its thickness fixed.
/// Adjacent spans then share an endpoint at fractional scales.
fn rule(painter: &Painter, start: f32, end: f32, at: f32, vertical: bool, color: Color32) {
    let color = super::palette::resolve(painter.ctx(), color);
    if end < start {
        return;
    }
    let ppp = painter.ctx().pixels_per_point();
    let start = (start * ppp).round();
    let end = ((end + 1.) * ppp).round();
    let (a, b) = cell(at, ppp);
    if vertical {
        mesh_rect(painter, a, start, b, end, color);
    } else {
        mesh_rect(painter, start, a, end, b, color);
    }
}

pub fn hline(painter: &Painter, x0: f32, x1: f32, y: f32, color: Color32) {
    rule(painter, x0, x1, y, false, color);
}

pub fn vline(painter: &Painter, x: f32, y0: f32, y1: f32, color: Color32) {
    rule(painter, y0, y1, x, true, color);
}

/// 1 px outline of the inclusive rectangle.
pub fn outline(painter: &Painter, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32) {
    if x1 < x0 || y1 < y0 {
        return;
    }
    let color = super::palette::resolve(painter.ctx(), color);
    let ppp = painter.ctx().pixels_per_point();
    let (left, top) = ((x0 * ppp).round(), (y0 * ppp).round());
    let (right, bottom) = (((x1 + 1.) * ppp).round(), ((y1 + 1.) * ppp).round());
    let line = ppp.round().max(1.);
    if right - left <= 2. * line || bottom - top <= 2. * line {
        mesh_rect(painter, left, top, right, bottom, color);
        return;
    }
    for (l, t, r, b) in [
        (left, top, right, top + line),
        (left, bottom - line, right, bottom),
        (left, top + line, left + line, bottom - line),
        (right - line, top + line, right, bottom - line),
    ] {
        mesh_rect(painter, l, t, r, b, color);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// Columns of a chevron pointing down in physical pixels: `(top, bottom)` of each, from the left.
/// `length` and `stroke` are logical, `ppp` physical pixels per logical one.
fn chevron_columns(length: f32, stroke: f32, ppp: f32) -> Vec<(f32, f32)> {
    // As odd or even as `length`: the tip stays one or two pixels wide and both arms are equal
    let parity = length % 2.;
    let columns = (parity + 2. * ((length * ppp - parity) / 2.).round()) as i32;
    let stroke = (stroke * ppp).round().max(1.);
    (0..columns)
        .map(|c| {
            let depth = c.min(columns - 1 - c) as f32;
            (depth, depth + stroke)
        })
        .collect()
}

/// Chevron `length` long between the ends of its arms, `stroke` thick along its axis, with its
/// box starting at (`x`, `y`). Drawn in whole physical pixels: single logical pixels would come
/// out one or two wide at fractional scales and crumple the shape.
pub fn chevron(
    painter: &Painter,
    at: (f32, f32),
    length: f32,
    stroke: f32,
    direction: Direction,
    color: Color32,
) {
    arrow_head(painter, at, length, stroke, false, direction, color);
}

/// Solid triangle of the same outline as a 1 px [`chevron`].
pub fn triangle(
    painter: &Painter,
    at: (f32, f32),
    length: f32,
    direction: Direction,
    color: Color32,
) {
    arrow_head(painter, at, length, 1., true, direction, color);
}

fn arrow_head(
    painter: &Painter,
    (x, y): (f32, f32),
    length: f32,
    stroke: f32,
    solid: bool,
    direction: Direction,
    color: Color32,
) {
    let color = super::palette::resolve(painter.ctx(), color);
    let ppp = painter.ctx().pixels_per_point();
    let columns = chevron_columns(length, stroke, ppp);
    let height = columns.iter().fold(0., |h: f32, c| h.max(c.1));
    // Centred on the logical box
    let logical_height = (length / 2.).ceil() - 1. + stroke;
    let along = |start: f32| (start * ppp + (length * ppp - columns.len() as f32) / 2.).round();
    let across = |start: f32| (start * ppp + (logical_height * ppp - height) / 2.).round();
    let (x, y) = match direction {
        Direction::Up | Direction::Down => (along(x), across(y)),
        Direction::Left | Direction::Right => (across(x), along(y)),
    };
    for (i, &(near, far)) in columns.iter().enumerate() {
        let i = i as f32;
        let near = if solid { 0. } else { near };
        let (left, top, right, bottom) = match direction {
            Direction::Down => (i, near, i + 1., far),
            Direction::Up => (i, height - far, i + 1., height - near),
            Direction::Right => (near, i, far, i + 1.),
            Direction::Left => (height - far, i, height - near, i + 1.),
        };
        mesh_rect(painter, x + left, y + top, x + right, y + bottom, color);
    }
}

/// Single-line text field with a thin caret of the text colour, [`m::CARET_H`] high and as far from
/// the top of the field as from its bottom. That of egui is thicker and almost touches the border.
pub fn text_edit(ui: &mut egui::Ui, field: egui::TextEdit<'_>) -> egui::Response {
    let layer = ui.layer_id();
    let first = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0);
    let response = ui.add(field);
    let ppp = ui.ctx().pixels_per_point();
    let (top, bottom) = (
        (response.rect.top() * ppp).round(),
        (response.rect.bottom() * ppp).round(),
    );
    // Rounded so that what is left of the field divides into two equal gaps
    let gap = ((bottom - top - m::CARET_H * ppp) / 2.).round().max(0.);
    let width = ppp.round().max(1.);
    let ink = super::palette::resolve(ui.ctx(), super::palette::TEXT);
    let egui_stroke = ui.visuals().text_cursor.stroke;
    // egui decides when the caret is shown and where; only its line is replaced
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for index in first..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(index), |clipped| {
                if let Shape::LineSegment { points, stroke } = &clipped.shape
                    && *stroke == egui_stroke
                    && points[0].x == points[1].x
                {
                    let left = (points[0].x * ppp - width / 2.).round();
                    let mut mesh = Mesh::default();
                    mesh.add_colored_rect(
                        Rect::from_min_max(
                            pos2(left / ppp, (top + gap) / ppp),
                            pos2((left + width) / ppp, (bottom - gap) / ppp),
                        ),
                        ink,
                    );
                    clipped.shape = Shape::mesh(mesh);
                }
            });
        }
    });
    response
}

/// Vertical 1 px line whose grey level falls linearly from `top` to `bottom` (truncating, as
/// measured on the reference header separators).
pub fn vgradient(painter: &Painter, x: f32, y0: f32, y1: f32, top: Color32, bottom: Color32) {
    let rows = (y1 - y0).max(1.);
    let mut y = y0;
    while y <= y1 {
        let t = (y - y0) / rows;
        let c = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).floor() as u8;
        let color = Color32::from_rgb(
            c(top.r(), bottom.r()),
            c(top.g(), bottom.g()),
            c(top.b(), bottom.b()),
        );
        // Rows stay contiguous, the column keeps the line thickness
        let ppp = painter.ctx().pixels_per_point();
        let (left, right) = cell(x, ppp);
        let color = super::palette::resolve(painter.ctx(), color);
        mesh_rect(
            painter,
            left,
            (y * ppp).round(),
            right,
            ((y + 1.) * ppp).round(),
            color,
        );
        y += 1.;
    }
}

/// Anti-aliased 1 px line between pixel centres.
pub fn line(painter: &Painter, from: (f32, f32), to: (f32, f32), color: Color32) {
    let color = super::palette::resolve(painter.ctx(), color);
    line_ink(painter, from, to, color);
}

/// The same 1 px geometry, with ink already chosen for its surface (no palette resolution).
pub(super) fn line_ink(painter: &Painter, from: (f32, f32), to: (f32, f32), color: Color32) {
    painter.line_segment(
        [
            pos2(from.0 + 0.5, from.1 + 0.5),
            pos2(to.0 + 0.5, to.1 + 0.5),
        ],
        Stroke::new(1., color),
    );
}

/// Cap height of the bundled Open Sans in ems (1462 / 2048 units).
const CAP_HEIGHT: f32 = 1462. / 2048.;

/// Text roles of the interface (docs/win10-spec/spec.md, "Typography").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    /// 12 px Regular: body, menus, tabs, table cells
    Body,
    /// 12 px Semibold
    BodyStrong,
    /// 16 px Regular: Processes header summary
    Summary,
    /// 28 px Light: performance page title
    Title,
    /// 18 px Regular: device model on performance pages
    Model,
    /// 11 px Regular: graph captions
    Caption,
    /// 20 px Regular: statistic values
    StatValue,
    /// 15 px Regular: device names in the performance list
    DeviceName,
}

impl Font {
    pub fn id(self) -> FontId {
        let regular = FontFamily::Proportional;
        match self {
            Font::Body => FontId::new(12., regular),
            Font::BodyStrong => FontId::new(12., fonts::family(fonts::SEMIBOLD)),
            Font::Summary => FontId::new(16., regular),
            Font::Title => FontId::new(28., fonts::family(fonts::LIGHT)),
            Font::Model => FontId::new(18., regular),
            Font::Caption => FontId::new(11., regular),
            Font::StatValue => FontId::new(20., regular),
            Font::DeviceName => FontId::new(15., regular),
        }
    }

    /// Distance from the top of a laid-out row to the top of capital letters at scale 1, measured
    /// on the bundled Open Sans (`text` derives it from the row at other scales).
    pub fn cap_offset(self) -> f32 {
        match self {
            Font::Body | Font::BodyStrong => 3.,
            Font::Summary => 5.,
            Font::Title => 10.,
            Font::Model => 7.,
            Font::Caption => 4.,
            Font::StatValue => 7.,
            Font::DeviceName => 5.,
        }
    }
}

/// Paints `text` so that its capitals start at `cap_top`; `x` is the left edge, right edge or
/// centre depending on `align`. Returns the painted rectangle.
pub fn text(
    painter: &Painter,
    x: f32,
    cap_top: f32,
    text: &str,
    font: Font,
    color: Color32,
    align: Align,
) -> Rect {
    let color = super::palette::resolve(painter.ctx(), color);
    let galley = painter.layout_no_wrap(text.to_owned(), font.id(), color);
    let width = galley.size().x;
    let left = match align {
        Align::Min => x,
        Align::Center => x - width / 2.,
        Align::Max => x - width,
    };
    // Put the capitals on the physical pixel row of `cap_top`. The baseline comes from the laid
    // out row (egui snaps it per scale) and the hinted cap height is whole pixels, so this holds
    // at fractional scales too; at scale 1 it equals `cap_top - cap_offset()`.
    let ppp = painter.ctx().pixels_per_point();
    let baseline = galley
        .rows
        .first()
        .and_then(|row| row.row.glyphs.first())
        .map_or(font.cap_offset() + font.id().size * CAP_HEIGHT, |glyph| {
            glyph.pos.y
        });
    let cap_px = (font.id().size * CAP_HEIGHT * ppp).round();
    let top = ((cap_top * ppp).round() - (baseline * ppp).round() + cap_px) / ppp;
    let pos = Pos2::new((left * ppp).round() / ppp, top);
    let rect = Rect::from_min_size(pos, galley.size());
    painter.galley(pos, galley, color);
    rect
}

/// Width of `text` in `font`.
pub fn text_width(painter: &Painter, text: &str, font: Font) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), font.id(), Color32::BLACK)
        .size()
        .x
}

/// `text` shortened with "…" so that it fits `max_width` in `font`.
pub fn elide(painter: &Painter, text: &str, font: Font, max_width: f32) -> String {
    if text_width(painter, text, font) <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if text_width(painter, &candidate, font) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        return String::new();
    }
    chars[..lo].iter().collect::<String>().trim_end().to_owned() + "…"
}

/// Shared metadata interaction: copy the full value, even when its painted form is elided.
/// Only the current highlight is retained; it expires with one scheduled repaint.
pub fn copy_value(ui: &mut egui::Ui, rect: Rect, value: &str) {
    copy_value_with_tooltip(ui, rect, value, None);
}

/// Copy the value, with optional explanatory text in the same hover interaction.
pub fn copy_value_with_tooltip(ui: &mut egui::Ui, rect: Rect, value: &str, tooltip: Option<&str>) {
    if value.is_empty() || !ui.is_rect_visible(rect) {
        return;
    }
    let id = ui
        .id()
        .with(("copy-value", rect.min.x.to_bits(), rect.min.y.to_bits()));
    let response = ui.interact(rect.intersect(ui.clip_rect()), id, egui::Sense::click());
    let state_id = egui::Id::new("metadata-copy-highlight");
    let now = ui.input(|input| input.time);
    if response.clicked() {
        ui.ctx().copy_text(value.to_owned());
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                state_id,
                (id, now + super::metrics::METADATA_COPY_MS as f64 / 1000.),
            )
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(
                super::metrics::METADATA_COPY_MS,
            ));
    }
    let highlighted = ui
        .ctx()
        .data(|data| data.get_temp::<(egui::Id, f64)>(state_id))
        .is_some_and(|(active, until)| active == id && now < until);
    if highlighted {
        outline(
            ui.painter(),
            rect.left(),
            rect.top(),
            rect.right() - 1.,
            rect.bottom() - 1.,
            super::palette::BUTTON_HOVER_BORDER,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if highlighted {
            mc_core::i18n::i18n("Copied")
        } else {
            format!(
                "{}\n{}",
                tooltip.unwrap_or(value),
                mc_core::i18n::i18n("Click to copy")
            )
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chevrons_are_symmetric_at_any_scale() {
        for percent in (100..=400).step_by(5) {
            let ppp = percent as f32 / 100.;
            for (length, stroke) in [(7., 1.), (8., 1.), (9., 1.), (7., 2.)] {
                let columns = chevron_columns(length, stroke, ppp);
                let mirrored: Vec<_> = columns.iter().rev().copied().collect();
                assert_eq!(columns, mirrored, "{length} at {ppp}");
                assert_eq!(columns.len() % 2, length as usize % 2);
                assert!((columns.len() as f32 - length * ppp).abs() <= 1.);
                for pair in columns.windows(2) {
                    let step = (pair[1].0 - pair[0].0).abs();
                    let tip = length % 2. == 0. && step == 0.;
                    assert!(step == 1. || tip, "{length} at {ppp}: {columns:?}");
                }
            }
        }
    }
}
