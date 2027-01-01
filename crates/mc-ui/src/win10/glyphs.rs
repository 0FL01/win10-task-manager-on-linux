/* crates/mc-ui/src/win10/glyphs.rs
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

//! Bounded optional atlas for the expensive double-gear service glyph. The original drawing
//! is still the reference; cheap icons, masks and animated glyphs do not use this texture.

use std::sync::Arc;

use egui::{
    Color32, ColorImage, Context, Id, LayerId, Mesh, Painter, Pos2, RawInput, Rect, Shape,
    TextureHandle, TextureOptions, Theme, Vec2, ViewportId, epaint::Primitive, pos2, vec2,
};

use super::flatlist::{service_glyph_anchor, service_glyph_direct};

/// Fixed semantic sizes in the Processes tree and its properties dialogs.
/// Never truncate an arbitrary f32 box width into a new atlas key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServiceSize {
    Row,
    Details,
}

impl ServiceSize {
    const ALL: [Self; 2] = [Self::Row, Self::Details];

    fn index(self) -> usize {
        match self {
            Self::Row => 0,
            Self::Details => 1,
        }
    }

    fn side(self) -> f32 {
        match self {
            Self::Row => 16.,
            Self::Details => 48.,
        }
    }

    fn for_width(width: f32) -> Option<Self> {
        Self::ALL.into_iter().find(|size| width == size.side())
    }
}

/// Place of a glyph in the atlas, in physical pixels.
#[derive(Debug, Clone, Copy)]
struct Sprite {
    at: [usize; 2],
    size: [usize; 2],
    /// From the *snapped physical center* of the large gear to the first painted pixel.
    offset: Vec2,
}

struct Atlas {
    sprites: [Sprite; 2],
    texture: TextureHandle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    ppp_bits: u32,
    theme: Theme,
    max_texture_side: usize,
}

impl CacheKey {
    fn new(ctx: &Context, ppp: f32) -> Self {
        Self {
            ppp_bits: ppp.to_bits(),
            theme: ctx.theme(),
            max_texture_side: ctx.input(|i| i.max_texture_side),
        }
    }
}

/// One cached result per context. A rejected build is cached too, so unsupported zoom or a
/// failed size check cannot force another rasterization for every row/frame.
struct Cached {
    key: CacheKey,
    atlas: Option<Atlas>,
}

impl Cached {
    fn get(ctx: &Context, key: CacheKey) -> Arc<Self> {
        let id = Id::new("win10_service_glyph_atlas");
        let old = ctx.data(|data| data.get_temp::<Arc<Self>>(id));
        if let Some(old) = old
            && old.key == key
        {
            return old;
        }

        let atlas = render(
            f32::from_bits(key.ppp_bits),
            key.theme,
            key.max_texture_side,
        )
        .map(|(image, sprites)| Atlas {
            sprites,
            texture: ctx.load_texture("service-glyphs", image, TextureOptions::NEAREST),
        });
        let result = Arc::new(Self { key, atlas });
        ctx.data_mut(|data| data.insert_temp(id, result.clone()));
        result
    }
}

/// Returns false for every unqualified drawing so the caller uses its unchanged direct path.
/// In particular, retain direct per-shape opacity during dialog transitions rather than fading
/// a precomposited texture, and preserve the original width arithmetic for unusual f32 boxes.
pub(super) fn paint_service(painter: &Painter, rect: Rect) -> bool {
    let Some(size) = ServiceSize::for_width(rect.width()) else {
        return false;
    };
    if !painter.is_visible() || painter.opacity() != 1. {
        return false;
    }

    let ppp = painter.pixels_per_point();
    if !qualified_scale(ppp) {
        // The rejected key replaces any old texture and remains cached.
        let _ = Cached::get(painter.ctx(), CacheKey::new(painter.ctx(), ppp));
        return false;
    }
    let anchor = service_glyph_anchor(rect, ppp);
    // At very large/offscreen coordinates below-pixel arithmetic is not qualified.
    if !anchor.x.is_finite()
        || !anchor.y.is_finite()
        || anchor.x.abs() > 4096.
        || anchor.y.abs() > 4096.
    {
        return false;
    }
    let cached = Cached::get(painter.ctx(), CacheKey::new(painter.ctx(), ppp));
    let Some(atlas) = &cached.atlas else {
        return false;
    };
    let sprite = atlas.sprites[size.index()];
    let [x, y] = sprite.at.map(|v| v as f32);
    let [w, h] = sprite.size.map(|v| v as f32);
    let corner = anchor + sprite.offset;
    let texture = atlas.texture.size_vec2();
    let mut mesh = Mesh::with_texture(atlas.texture.id());
    mesh.add_rect_with_uv(
        Rect::from_min_size((corner / ppp).to_pos2(), vec2(w, h) / ppp),
        Rect::from_min_max(
            pos2(x / texture.x, y / texture.y),
            pos2((x + w) / texture.x, (y + h) / texture.y),
        ),
        Color32::WHITE,
    );
    painter.add(Shape::mesh(mesh));
    true
}

fn qualified_scale(ppp: f32) -> bool {
    // At larger zooms there are few visible rows; direct drawing avoids a rasterization spike.
    // These are the scales with pixel-comparison coverage; all other values stay direct.
    [1., 1.25, 1.5, 1.75, 2.].contains(&ppp)
}

const MAX_CANVAS_BYTES: usize = 512 * 1024;
const MAX_TEXTURE_BYTES: usize = 128 * 1024;

/// Pack exactly two boxes horizontally, with a transparent pixel between them.
fn pack(sizes: [[usize; 2]; 2]) -> Option<([[usize; 2]; 2], [usize; 2])> {
    let second = sizes[0][0].checked_add(1)?;
    let width = second.checked_add(sizes[1][0])?;
    let height = sizes[0][1].max(sizes[1][1]);
    Some(([[0, 0], [second, 0]], [width, height]))
}

fn fits(size: [usize; 2], max_side: usize, bytes_per_pixel: usize, budget: usize) -> bool {
    size.into_iter().all(|side| side > 0 && side <= max_side)
        && size[0]
            .checked_mul(size[1])
            .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
            .is_some_and(|bytes| bytes <= budget)
}

/// A cell with enough margin for the anti-aliased edges and shadows of the reference draw.
struct Cell {
    glyph: ServiceSize,
    corner: [usize; 2],
    size: [usize; 2],
    margin: usize,
}

impl Cell {
    fn rect(&self, ppp: f32) -> Rect {
        // Integral logical source coordinates preserve the semantic width exactly.
        let [x, y] = self.corner.map(|v| ((v + self.margin) as f32 / ppp).ceil());
        Rect::from_min_size(pos2(x, y), Vec2::splat(self.glyph.side()))
    }
}

fn cells(ppp: f32, max_side: usize) -> Option<([Cell; 2], [usize; 2])> {
    // Reject pathological values before any float-to-integer conversion or allocation.
    if !qualified_scale(ppp) {
        return None;
    }
    let mut sizes = [[0; 2]; 2];
    let mut margins = [0; 2];
    for glyph in ServiceSize::ALL {
        let margin = (4. * (glyph.side() / 16.) * ppp).ceil() as usize;
        let side = (glyph.side() * ppp).ceil() as usize;
        margins[glyph.index()] = margin;
        sizes[glyph.index()] = [side.checked_add(margin.checked_mul(2)?)?; 2];
    }
    let (corners, canvas) = pack(sizes)?;
    if !fits(
        canvas,
        max_side,
        std::mem::size_of::<[f32; 4]>(),
        MAX_CANVAS_BYTES,
    ) {
        return None;
    }
    Some((
        ServiceSize::ALL.map(|glyph| Cell {
            glyph,
            corner: corners[glyph.index()],
            size: sizes[glyph.index()],
            margin: margins[glyph.index()],
        }),
        canvas,
    ))
}

/// Draw the two semantic sizes, then crop them to the painted extent and check the final texture.
fn render(ppp: f32, theme: Theme, max_side: usize) -> Option<(ColorImage, [Sprite; 2])> {
    let (cells, size) = cells(ppp, max_side)?;
    // Source cell widths must also be exact: never rasterize from a different reference geometry.
    if cells
        .iter()
        .any(|cell| cell.rect(ppp).width() != cell.glyph.side())
    {
        return None;
    }
    let mut canvas = Canvas::new(size);
    for mesh in draw(size, ppp, theme, |painter| {
        for cell in &cells {
            service_glyph_direct(painter, cell.rect(ppp));
        }
    })? {
        canvas.mesh(&mesh, ppp);
    }
    let painted = cells
        .each_ref()
        .map(|cell| canvas.painted(cell.corner, cell.size));
    // A clipped or empty glyph is not a valid reference sprite.
    if painted.iter().zip(&cells).any(|((at, size), cell)| {
        (0..2).any(|i| {
            size[i] == 0
                || at[i] <= cell.corner[i]
                || at[i] + size[i] >= cell.corner[i] + cell.size[i]
        })
    }) {
        return None;
    }
    let (places, size) = pack(painted.map(|(_, size)| size))?;
    if !fits(
        size,
        max_side,
        std::mem::size_of::<Color32>(),
        MAX_TEXTURE_BYTES,
    ) {
        return None;
    }
    let mut image = ColorImage::filled(size, Color32::TRANSPARENT);
    let sprites = ServiceSize::ALL.map(|glyph| {
        let i = glyph.index();
        let ([left, top], size) = painted[i];
        let at = places[i];
        for y in 0..size[1] {
            for x in 0..size[0] {
                image[(at[0] + x, at[1] + y)] = canvas.color(left + x, top + y);
            }
        }
        let anchor = service_glyph_anchor(cells[i].rect(ppp), ppp);
        let offset = vec2(left as f32, top as f32) - anchor;
        Sprite { at, size, offset }
    });
    Some((image, sprites))
}

/// Runs the reference mesh drawing in an isolated egui context and returns its triangles.
/// No prepared font discs or textured shapes are part of the double-gear geometry.
fn draw(size: [usize; 2], ppp: f32, theme: Theme, paint: impl Fn(&Painter)) -> Option<Vec<Mesh>> {
    let ctx = Context::default();
    ctx.set_fonts(egui::FontDefinitions::empty());
    ctx.set_theme(theme);
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            vec2(size[0] as f32, size[1] as f32) / ppp,
        )),
        ..Default::default()
    };
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.native_pixels_per_point = Some(ppp);
    let mut output = ctx.run_ui(input, |ui| {
        paint(&ui.ctx().layer_painter(LayerId::background()));
    });
    output.textures_delta.clear();
    ctx.tessellate(output.shapes, ppp)
        .into_iter()
        .map(|clipped| match clipped.primitive {
            Primitive::Mesh(mesh)
                if mesh.texture_id == egui::TextureId::default()
                    && mesh.vertices.iter().all(|v| v.uv == egui::epaint::WHITE_UV) =>
            {
                Some(mesh)
            }
            // This CPU rasterizer can only evaluate solid-color triangles. If the reference
            // ever acquires textured or callback geometry, use direct drawing instead.
            _ => None,
        })
        .collect()
}

/// Premultiplied colours, blended like the GPU backends blend them.
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    /// Steps per pixel that vertices are snapped to, as on a GPU. Whole numbers make the edges
    /// exact: triangles with a common edge neither overlap nor leave a gap.
    const STEPS: i64 = 256;

    fn new([width, height]: [usize; 2]) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0.; 4]; width * height],
        }
    }

    fn mesh(&mut self, mesh: &Mesh, ppp: f32) {
        for triangle in mesh.indices.chunks_exact(3) {
            let corners = [0, 1, 2].map(|i| {
                let vertex = &mesh.vertices[triangle[i] as usize];
                let snap = |v: f32| (f64::from(v * ppp) * Self::STEPS as f64).round() as i64;
                (
                    [snap(vertex.pos.x), snap(vertex.pos.y)],
                    vertex.color.to_array().map(f32::from),
                )
            });
            self.triangle(corners);
        }
    }

    fn triangle(&mut self, mut corners: [([i64; 2], [f32; 4]); 3]) {
        // Twice the area to the right of the edge `a` → `b` as seen from `p`
        let side = |a: [i64; 2], b: [i64; 2], p: [i64; 2]| {
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
        };
        let mut area = side(corners[0].0, corners[1].0, corners[2].0);
        if area == 0 {
            return;
        }
        if area < 0 {
            corners.swap(1, 2);
            area = -area;
        }
        let [a, b, c] = corners.map(|(at, _)| at);
        // A pixel centre on an edge belongs to the triangle only if that is a top or left edge
        let edges = [(b, c), (c, a), (a, b)].map(|(from, to)| {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            (from, to, i64::from(!(dy < 0 || (dy == 0 && dx > 0))))
        });
        let range = |axis: usize, end: usize| {
            let values = [a[axis], b[axis], c[axis]];
            let low = values
                .into_iter()
                .min()
                .unwrap_or(0)
                .div_euclid(Self::STEPS);
            let high = values
                .into_iter()
                .max()
                .unwrap_or(0)
                .div_euclid(Self::STEPS)
                + 1;
            (low.max(0) as usize)..(high.max(0) as usize).min(end)
        };
        for y in range(1, self.height) {
            for x in range(0, self.width) {
                let centre = [x, y].map(|v| v as i64 * Self::STEPS + Self::STEPS / 2);
                let weights = edges.map(|(from, to, least)| (side(from, to, centre), least));
                if weights.iter().any(|&(weight, least)| weight < least) {
                    continue;
                }
                let mix = |channel: usize| {
                    let sum = (0..3).map(|i| weights[i].0 as f32 * corners[i].1[channel]);
                    sum.sum::<f32>() / area as f32
                };
                let source = [mix(0), mix(1), mix(2), mix(3)];
                let pixel = &mut self.pixels[y * self.width + x];
                for (below, above) in pixel.iter_mut().zip(source) {
                    *below = above + *below * (1. - source[3] / 255.);
                }
            }
        }
    }

    fn color(&self, x: usize, y: usize) -> Color32 {
        let [r, g, b, a] = self.pixels[y * self.width + x].map(|v| v.round() as u8);
        Color32::from_rgba_premultiplied(r, g, b, a)
    }

    /// Corner and size of the painted part of a cell.
    fn painted(&self, corner: [usize; 2], cell: [usize; 2]) -> ([usize; 2], [usize; 2]) {
        let mut low = [usize::MAX; 2];
        let mut high = [0; 2];
        for y in corner[1]..corner[1] + cell[1] {
            for x in corner[0]..corner[0] + cell[0] {
                if self.color(x, y) != Color32::TRANSPARENT {
                    low = [low[0].min(x), low[1].min(y)];
                    high = [high[0].max(x + 1), high[1].max(y + 1)];
                }
            }
        }
        if high == [0; 2] {
            return (corner, [0; 2]);
        }
        (low, [high[0] - low[0], high[1] - low[1]])
    }
}

#[cfg(test)]
mod tests {
    use super::super::{flatlist, palette as pal};
    use super::*;

    /// Same egui settings and raw positions for the reference and the actual service glyph path.
    /// The grid includes fractional origins in both axes, selected/hover/heatmap backgrounds,
    /// two semantic sizes, and partially clipped rows. No image alignment is permitted.
    #[test]
    fn service_atlas_matches_direct_at_fractional_origins() {
        let phases = [0., 0.25, 0.5, 0.75];
        for ppp in [1., 1.25, 1.5, 1.75, 2., 3., 4.] {
            let should_cache = [1., 1.25, 1.5, 1.75, 2.].contains(&ppp);
            assert_eq!(qualified_scale(ppp), should_cache);
            let tile = (64_f32 * ppp).ceil();
            let physical_size = [tile * 8., tile * 4.];
            for theme in [Theme::Light, Theme::Dark] {
                let image = |from_atlas: bool| {
                    let mut harness = egui_kittest::Harness::builder()
                        .with_size(vec2(physical_size[0], physical_size[1]) / ppp)
                        .with_pixels_per_point(ppp)
                        .wgpu()
                        .build_ui(move |ui| {
                            ui.ctx().set_theme(theme);
                            let painter = ui.ctx().layer_painter(LayerId::background());
                            let mut atlas_draws = 0;
                            for glyph in ServiceSize::ALL {
                                for (yi, fy) in phases.into_iter().enumerate() {
                                    for (xi, fx) in phases.into_iter().enumerate() {
                                        let i = yi * 4 + xi + glyph.index() * 16;
                                        let start =
                                            vec2((i % 8) as f32 * tile, (i / 8) as f32 * tile);
                                        let bounds = Rect::from_min_size(
                                            (start / ppp).to_pos2(),
                                            Vec2::splat(tile / ppp),
                                        );
                                        let bg = pal::resolve(
                                            ui.ctx(),
                                            [
                                                pal::WHITE,
                                                pal::SELECTION,
                                                pal::HOVER,
                                                pal::HEAT_LEVELS[2],
                                            ][(xi + yi) % 4],
                                        );
                                        painter.rect_filled(bounds, 0., bg);
                                        let min =
                                            ((start + vec2(5. + fx, 5. + fy)) / ppp).to_pos2();
                                        let rect =
                                            Rect::from_min_size(min, Vec2::splat(glyph.side()));
                                        let cell = if (xi + yi) % 5 == 0 {
                                            painter.with_clip_rect(Rect::from_min_max(
                                                rect.min + vec2(2., 1.),
                                                rect.max - vec2(1., 2.),
                                            ))
                                        } else {
                                            painter.with_clip_rect(bounds)
                                        };
                                        if from_atlas {
                                            if ServiceSize::for_width(rect.width()).is_some()
                                                && should_cache
                                            {
                                                // A failed build/fallback must not mask a parity failure.
                                                assert!(
                                                    paint_service(&cell, rect),
                                                    "{ppp}/{theme:?}/{glyph:?}/{fx}/{fy}"
                                                );
                                                atlas_draws += 1;
                                            } else {
                                                flatlist::service_glyph(&cell, rect);
                                            }
                                        } else {
                                            service_glyph_direct(&cell, rect);
                                        }
                                    }
                                }
                            }
                            if from_atlas && should_cache {
                                assert!(
                                    atlas_draws >= 16,
                                    "only {atlas_draws} cached draws at {ppp}"
                                );
                            }
                        });
                    harness.run_steps(3);
                    harness.render().expect("offscreen WGPU available")
                };
                let (direct, atlas) = (image(false), image(true));
                assert_eq!(direct.dimensions(), atlas.dimensions());
                let changes = direct
                    .pixels()
                    .zip(atlas.pixels())
                    .filter(|(a, b)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 3))
                    .count();
                assert_eq!(changes, 0, "pixel mismatch at {ppp}/{theme:?}");
            }
        }
    }

    /// Small-height 4K strips cover actual GPU pixels at the far qualified coordinates.
    /// The negative center is partially clipped on the left; the far positive center on the
    /// right. Construct physical center ties first, then sample neighboring representable mins.
    #[test]
    fn service_atlas_matches_direct_at_far_and_clipped_center_ties() {
        for ppp in [1., 1.25, 1.5, 1.75, 2.] {
            let band = (48_f32 * ppp + 16.).ceil();
            for theme in [Theme::Light, Theme::Dark] {
                let image = |from_atlas: bool| {
                    let mut harness = egui_kittest::Harness::builder()
                        .with_size(vec2(4096., band * 6.) / ppp)
                        .with_pixels_per_point(ppp)
                        .wgpu()
                        .build_ui(move |ui| {
                            ui.ctx().set_theme(theme);
                            let painter = ui.ctx().layer_painter(LayerId::background());
                            for glyph in ServiceSize::ALL {
                                let mut hits = [0; 2];
                                let unit = glyph.side() / 16.;
                                for variant in 0..3 {
                                    let row = glyph.index() * 3 + variant;
                                    let row_top = row as f32 * band;
                                    let bg = pal::resolve(ui.ctx(), [
                                        pal::WHITE, pal::SELECTION, pal::HOVER, pal::HEAT_LEVELS[2],
                                    ][row % 4]);
                                    painter.rect_filled(
                                        Rect::from_min_size(
                                            pos2(0., row_top / ppp),
                                            vec2(4096., band) / ppp,
                                        ), 0., bg,
                                    );
                                    for (side, cx) in [-2.5, 4088.5].into_iter().enumerate() {
                                        let cy = row_top + band * 0.5 + 0.5;
                                        let x = cx / ppp - 6.4 * unit;
                                        let y = cy / ppp - 9.6 * unit;
                                        let min = match variant {
                                            0 => pos2(x.next_down(), y.next_up()),
                                            1 => pos2(x, y),
                                            _ => pos2(x.next_up(), y.next_down()),
                                        };
                                        let rect = Rect::from_min_size(min, Vec2::splat(glyph.side()));
                                        if from_atlas {
                                            if ServiceSize::for_width(rect.width()).is_some() {
                                                assert!(paint_service(&painter, rect),
                                                    "cache absent at {ppp}/{theme:?}/{glyph:?}/{side}/{variant}");
                                                hits[side] += 1;
                                            } else {
                                                flatlist::service_glyph(&painter, rect);
                                            }
                                        } else {
                                            service_glyph_direct(&painter, rect);
                                        }
                                    }
                                }
                                if from_atlas {
                                    assert!(hits.into_iter().all(|n| n > 0),
                                        "no cached clipped draw at {ppp}/{theme:?}/{glyph:?}");
                                }
                            }
                        });
                    harness.run_steps(3);
                    harness.render().expect("offscreen WGPU available")
                };
                let (direct, atlas) = (image(false), image(true));
                assert_eq!(direct.dimensions(), atlas.dimensions());
                let changes = direct
                    .pixels()
                    .zip(atlas.pixels())
                    .filter(|(a, b)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 3))
                    .count();
                assert_eq!(changes, 0, "4K/clipped pixel mismatch at {ppp}/{theme:?}");
            }
        }
    }

    /// The original snapped center must be used at near-half ties too, not the box origin.
    /// Exercise negative coordinates and ties one representable f32 step on either side.
    #[test]
    fn service_atlas_anchor_uses_reference_physical_center() {
        for ppp in [1., 1.25, 1.5, 1.75, 2.] {
            for glyph in ServiceSize::ALL {
                let (_, sprites) = render(ppp, Theme::Light, 2048).expect("qualified raster");
                let offset = sprites[glyph.index()].offset;
                for x in [-4096., -8., 8., 1024., 4096.] {
                    let unit = glyph.side() / 16.;
                    let min =
                        vec2((x + 0.5_f32) / ppp, (x + 0.5_f32) / ppp) - vec2(6.4, 9.6) * unit;
                    for (mx, my) in [
                        (min.x.next_down(), min.y.next_up()),
                        (min.x, min.y),
                        (min.x.next_up(), min.y.next_down()),
                    ] {
                        let rect = Rect::from_min_size(pos2(mx, my), Vec2::splat(glyph.side()));
                        if ServiceSize::for_width(rect.width()) != Some(glyph) {
                            continue;
                        }
                        let unit = rect.width() / 16.;
                        let expected = ((rect.min.to_vec2() + vec2(6.4, 9.6) * unit) * ppp).round();
                        assert_eq!(service_glyph_anchor(rect, ppp), expected);
                        assert_eq!((expected + offset) - expected, offset);
                    }
                }
            }
        }
    }

    #[test]
    fn service_atlas_rejects_bad_sizes_and_bounds_before_raster() {
        for (min, side) in [(29.1, 16.), (120.4, 48.)] {
            let rect = Rect::from_min_size(pos2(min, 0.), Vec2::splat(side));
            assert_ne!(rect.width(), side);
            assert!(ServiceSize::for_width(rect.width()).is_none());
        }
        for width in [0., 15., 17., 47., 49., f32::INFINITY, f32::NAN] {
            assert!(ServiceSize::for_width(width).is_none());
        }
        for ppp in [0., -1., 3., 4., 8., f32::MAX, f32::INFINITY, f32::NAN] {
            assert!(cells(ppp, 2048).is_none());
            assert!(render(ppp, Theme::Light, 2048).is_none());
        }
        assert!(cells(2., 16).is_none());
        assert!(!fits([usize::MAX, 2], usize::MAX, 16, MAX_CANVAS_BYTES));
        for ppp in [1., 1.25, 1.5, 1.75, 2.] {
            let (_, canvas) = cells(ppp, 2048).unwrap();
            assert!(fits(canvas, 2048, 16, MAX_CANVAS_BYTES));
            let (image, _) = render(ppp, Theme::Light, 2048).unwrap();
            assert!(fits(image.size, 2048, 4, MAX_TEXTURE_BYTES));
        }
    }

    #[test]
    fn service_atlas_rebuilds_only_for_scale_theme_or_cap_and_caches_rejection() {
        let ctx = Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let frame = |ppp: f32, theme: Theme, cap: usize| {
            let mut input = RawInput {
                max_texture_side: Some(2048),
                ..Default::default()
            };
            input
                .viewports
                .entry(ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let mut cache = None;
            let mut output = ctx.run_ui(input, |ui| {
                ui.ctx().set_theme(theme);
                // Simulate a smaller negotiated cap without asking egui itself to allocate an
                // invalid font texture: the atlas preflight uses exactly this cache key.
                cache = Some(Cached::get(
                    ui.ctx(),
                    CacheKey {
                        max_texture_side: cap,
                        ..CacheKey::new(ui.ctx(), ppp)
                    },
                ));
            });
            let uploaded: Vec<_> = output.textures_delta.set.keys().copied().collect();
            let freed = output.textures_delta.free.clone();
            output.textures_delta.clear();
            (cache.expect("one frame"), uploaded, freed)
        };
        let (first, uploaded, _) = frame(1., Theme::Light, 2048);
        let id = first.atlas.as_ref().unwrap().texture.id();
        assert!(uploaded.contains(&id));
        let (same, unchanged, _) = frame(1., Theme::Light, 2048);
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!unchanged.contains(&id));
        drop(first);
        drop(same);
        let (scaled, uploaded, freed) = frame(1.25, Theme::Light, 2048);
        let scaled_id = scaled.atlas.as_ref().unwrap().texture.id();
        assert_ne!(id, scaled_id);
        assert!(uploaded.contains(&scaled_id));
        assert!(freed.contains(&id));
        drop(scaled);
        let (dark, uploaded, freed) = frame(1.25, Theme::Dark, 2048);
        let dark_id = dark.atlas.as_ref().unwrap().texture.id();
        assert_ne!(dark_id, scaled_id);
        assert!(uploaded.contains(&dark_id));
        assert!(freed.contains(&scaled_id));
        drop(dark);
        let (rejected, _, freed) = frame(1.25, Theme::Dark, 16);
        assert!(rejected.atlas.is_none());
        assert!(freed.contains(&dark_id));
        let (same_reject, _, _) = frame(1.25, Theme::Dark, 16);
        assert!(Arc::ptr_eq(&rejected, &same_reject));
        drop(rejected);
        drop(same_reject);
        let (restored, uploaded, _) = frame(1.25, Theme::Dark, 2048);
        let restored_id = restored.atlas.as_ref().unwrap().texture.id();
        assert!(uploaded.contains(&restored_id));
        drop(restored);
        let (zoom, _, freed) = frame(8., Theme::Dark, 2048);
        assert!(zoom.atlas.is_none());
        assert!(freed.contains(&restored_id));
        let (same_zoom, _, _) = frame(8., Theme::Dark, 2048);
        assert!(Arc::ptr_eq(&zoom, &same_zoom));
    }

    #[test]
    fn service_atlas_high_zoom_respects_actual_context_cap() {
        let ctx = Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        let mut input = RawInput {
            max_texture_side: Some(2048),
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(8.);
        let mut output = ctx.run_ui(input, |ui| {
            let painter = ui.ctx().layer_painter(LayerId::background());
            let rect = Rect::from_min_size(pos2(0., 0.), Vec2::splat(16.));
            assert_eq!(painter.pixels_per_point(), 8.);
            assert!(!paint_service(&painter, rect));
            let cache = ui
                .ctx()
                .data(|data| data.get_temp::<Arc<Cached>>(Id::new("win10_service_glyph_atlas")))
                .unwrap();
            assert!(cache.atlas.is_none());
            assert_eq!(cache.key.max_texture_side, 2048);
            flatlist::service_glyph(&painter, rect);
        });
        // The fallback still draws the original colored vector meshes; no oversized upload.
        let meshes = ctx.tessellate(output.shapes, output.pixels_per_point);
        assert!(
            meshes
                .iter()
                .any(|p| matches!(&p.primitive, Primitive::Mesh(m)
            if m.texture_id == egui::TextureId::default() && m.vertices.len() > 4))
        );
        assert!(
            output
                .textures_delta
                .set
                .values()
                .flat_map(|ds| ds.iter())
                .all(|d| d.image.width() <= 2048 && d.image.height() <= 2048)
        );
        output.textures_delta.clear();
    }

    #[test]
    fn service_atlas_uses_direct_fallback_for_opacity_and_odd_width() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            let mut painter = ui.ctx().layer_painter(LayerId::background());
            let exact = Rect::from_min_size(pos2(0., 0.), Vec2::splat(16.));
            let odd = Rect::from_min_size(pos2(29.1, 0.), Vec2::splat(16.));
            assert!(!paint_service(&painter, odd));
            painter.set_opacity(0.5);
            assert!(!paint_service(&painter, exact));
            // No atlas constructed at all for unqualified draws.
            assert!(
                ui.ctx()
                    .data(|data| data.get_temp::<Arc<Cached>>(Id::new("win10_service_glyph_atlas")))
                    .is_none()
            );
            painter.set_opacity(1.);
            assert!(paint_service(&painter, exact));
        });
        output.textures_delta.clear();
    }
}
