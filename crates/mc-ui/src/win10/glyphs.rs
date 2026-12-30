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

//! Atlas of all icons and glyphs drawn by our own code. They are drawn once for the current scale
//! and theme, on the CPU, into one texture; rows then show them as rectangles of 4 vertices.
//!
//! The drawing code stays ordinary egui painting: it runs in a private [`egui::Context`], and its
//! triangles are rasterized here the way the GPU does it, so the pixels are the same.

use std::{collections::HashMap, sync::Arc};

use egui::{
    Color32, ColorImage, Context, Id, LayerId, Mesh, Painter, Pos2, RawInput, Rect, Shape,
    TextureHandle, TextureOptions, Theme, Vec2, ViewportId, epaint::Primitive, pos2, vec2,
};

use super::{
    chrome::{self, CaptionGlyph},
    dialog, flatlist, listview, menu, metrics as m, palette as pal,
    performance::{self, BatteryGlyph},
    processes,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RowGlyph {
    Service,
    /// The single gear of the Services tab
    FlatService,
    Kernel,
    Computer,
    Process,
    ServiceProcess,
}

/// Everything the atlas holds. Row icons have their own colours, all others are masks that take
/// the ink of the place they are painted at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Glyph {
    /// With its side in logical pixels
    Row(RowGlyph, u16),
    /// Of a row with children
    Expander {
        expanded: bool,
    },
    Sort {
        width: u8,
        down: bool,
    },
    ScrollArrow {
        up: bool,
    },
    /// Of the horizontal scroll buttons
    ScrollSideways {
        forward: bool,
    },
    GpuDropdown,
    Caption(CaptionGlyph),
    Battery(BatteryGlyph),
    Fan {
        scale: u8,
        rotor: bool,
    },
    MenuCheck,
    MenuRadio,
    MenuSubmenu,
    /// Mark of a check box
    Tick,
    /// "Fewer details" / "More details" in the footer
    DetailsToggle {
        expanded: bool,
    },
    /// Chevron of a collapsible section on the cooling page
    Section {
        expanded: bool,
    },
}

impl Glyph {
    /// The glyphs drawn at the start; others join the atlas when they are first painted.
    fn known() -> Vec<Self> {
        let mut all = vec![
            Self::GpuDropdown,
            Self::MenuCheck,
            Self::MenuRadio,
            Self::MenuSubmenu,
            Self::Tick,
        ];
        for icon in [
            RowGlyph::Service,
            RowGlyph::FlatService,
            RowGlyph::Kernel,
            RowGlyph::Computer,
            RowGlyph::Process,
            RowGlyph::ServiceProcess,
        ] {
            all.extend([16, 48].map(|side| Self::Row(icon, side)));
        }
        for expanded in [false, true] {
            all.extend([
                Self::Expander { expanded },
                Self::DetailsToggle { expanded },
                Self::Section { expanded },
            ]);
        }
        for first in [false, true] {
            all.extend([7, 8].map(|width| Self::Sort { width, down: first }));
            all.extend([
                Self::ScrollArrow { up: first },
                Self::ScrollSideways { forward: first },
            ]);
        }
        all.extend(CaptionGlyph::ALL.map(Self::Caption));
        all.extend(BatteryGlyph::ALL.map(Self::Battery));
        for scale in [1, m::COOLING_SIDEBAR_SCALE as u8] {
            all.extend([false, true].map(|rotor| Self::Fan { scale, rotor }));
        }
        all
    }

    /// Logical size of the box the glyph is drawn in. Soft edges and shadows may leave it.
    fn size(self) -> Vec2 {
        match self {
            Self::Row(_, side) => Vec2::splat(side.into()),
            Self::Expander { .. } => Vec2::splat(9.),
            Self::Sort { width, .. } => Vec2::splat(width.into()),
            Self::ScrollArrow { .. } | Self::ScrollSideways { .. } => Vec2::splat(7.),
            Self::GpuDropdown => Vec2::splat(m::GPU_DROPDOWN_W),
            Self::Caption(_) => Vec2::splat(11.),
            Self::Battery(battery) => battery.size(),
            Self::Fan { scale, .. } => Vec2::splat(performance::fan_glyph_size(scale.into())),
            Self::MenuCheck | Self::MenuRadio | Self::MenuSubmenu => Vec2::splat(menu::MARK_SIZE),
            Self::Tick => Vec2::splat(dialog::CHECK_BOX_SIZE),
            Self::DetailsToggle { .. } => Vec2::splat(m::FOOTER_ICON_SIZE),
            Self::Section { .. } => Vec2::splat(performance::SECTION_CHEVRON_SIZE),
        }
    }

    fn is_mask(self) -> bool {
        !matches!(self, Self::Row(..))
    }

    /// Made of [`super::paint::fill`] only, which leaves the choice of physical pixels to the GPU:
    /// a pixel belongs to a rectangle that starts exactly at its centre. The others round.
    fn is_filled(self) -> bool {
        matches!(
            self,
            Self::Expander { .. }
                | Self::Sort { .. }
                | Self::ScrollArrow { .. }
                | Self::ScrollSideways { .. }
                | Self::GpuDropdown
        )
    }

    /// Draws the glyph with its box at `min`; `ink` is the colour of a mask.
    fn draw(self, painter: &Painter, min: Pos2, ink: Color32) {
        let rect = Rect::from_min_size(min, self.size());
        match self {
            Self::Row(icon, _) => match icon {
                RowGlyph::Service => flatlist::service_glyph(painter, rect),
                RowGlyph::FlatService => flatlist::flat_service_glyph(painter, rect),
                RowGlyph::Kernel => processes::kernel_glyph(painter, rect, pal::KERNEL_BORDER),
                RowGlyph::Computer => processes::computer_glyph(painter, rect),
                RowGlyph::Process => processes::process_glyph(painter, rect),
                RowGlyph::ServiceProcess => processes::service_process_glyph(painter, rect),
            },
            Self::Expander { expanded } => processes::expander_glyph(painter, min, expanded, ink),
            Self::Sort { width, down } => listview::sort_glyph(painter, min, width, down, ink),
            Self::ScrollArrow { up } => listview::scroll_arrow_glyph(painter, min, up, ink),
            Self::ScrollSideways { forward } => {
                listview::scroll_sideways_glyph(painter, min, forward, ink);
            }
            Self::GpuDropdown => performance::gpu_dropdown_glyph(painter, min, ink),
            Self::Caption(caption) => chrome::caption_glyph(painter, min, caption, ink),
            Self::Battery(battery) => performance::battery_glyph(painter, min, battery, ink),
            Self::Fan { scale, rotor } => {
                performance::fan_glyph(painter, min, scale.into(), rotor, ink);
            }
            Self::MenuCheck => menu::check_glyph(painter, rect, ink),
            Self::MenuRadio => menu::radio_glyph(painter, rect, ink),
            Self::MenuSubmenu => menu::submenu_glyph(painter, rect, ink),
            Self::Tick => dialog::tick_glyph(painter, rect, ink),
            Self::DetailsToggle { expanded } => {
                chrome::details_toggle_glyph(painter, rect, expanded, ink);
            }
            Self::Section { expanded } => {
                performance::section_glyph(painter, min, expanded, ink);
            }
        }
    }
}

/// Place of a glyph in the atlas, in physical pixels.
#[derive(Debug, Clone, Copy)]
struct Sprite {
    /// Left top corner in the texture
    at: [usize; 2],
    size: [usize; 2],
    /// From the corner of the glyph's box to the corner of its first painted pixel
    offset: Vec2,
}

struct Atlas {
    pixels_per_point: f32,
    theme: Theme,
    glyphs: Vec<Glyph>,
    sprites: HashMap<Glyph, Sprite>,
    texture: TextureHandle,
}

impl Atlas {
    /// The atlas of `ctx`, drawn anew if the scale or theme changed or `glyph` is not in it.
    fn get(ctx: &Context, glyph: Glyph) -> Arc<Self> {
        let (pixels_per_point, theme) = (ctx.pixels_per_point(), ctx.theme());
        let old = ctx.data(|data| data.get_temp::<Arc<Self>>(Id::NULL));
        if let Some(old) = &old
            && old.pixels_per_point == pixels_per_point
            && old.theme == theme
            && old.sprites.contains_key(&glyph)
        {
            return old.clone();
        }
        let mut glyphs = old.map_or_else(Glyph::known, |old| old.glyphs.clone());
        if !glyphs.contains(&glyph) {
            glyphs.push(glyph);
        }
        let (image, sprites) = render(&glyphs, pixels_per_point, theme);
        let atlas = Arc::new(Self {
            pixels_per_point,
            theme,
            glyphs,
            sprites,
            texture: ctx.load_texture("glyphs", image, TextureOptions::NEAREST),
        });
        ctx.data_mut(|data| data.insert_temp(Id::NULL, atlas.clone()));
        atlas
    }
}

/// Paints a glyph that has its own colours, its box at the whole physical pixel nearest to `min`.
pub(super) fn paint(painter: &Painter, glyph: Glyph, min: Pos2) {
    debug_assert!(!glyph.is_mask());
    paint_tinted(painter, glyph, min, Color32::WHITE);
}

/// Paints a mask glyph with `color` of the palette.
pub(super) fn paint_mask(painter: &Painter, glyph: Glyph, min: Pos2, color: Color32) {
    paint_mask_ink(painter, glyph, min, pal::resolve(painter.ctx(), color));
}

/// The same with ink already chosen for its surface (no palette resolution).
pub(super) fn paint_mask_ink(painter: &Painter, glyph: Glyph, min: Pos2, ink: Color32) {
    debug_assert!(glyph.is_mask());
    paint_tinted(painter, glyph, min, ink);
}

fn paint_tinted(painter: &Painter, glyph: Glyph, min: Pos2, tint: Color32) {
    let ctx = painter.ctx();
    let atlas = Atlas::get(ctx, glyph);
    let ppp = atlas.pixels_per_point;
    let Some(sprite) = atlas.sprites.get(&glyph) else {
        return;
    };
    let [x, y] = sprite.at.map(|v| v as f32);
    let [w, h] = sprite.size.map(|v| v as f32);
    let min = min.to_vec2() * ppp;
    let min = if glyph.is_filled() {
        (min - Vec2::splat(0.5)).ceil()
    } else {
        min.round()
    };
    let corner = min + sprite.offset;
    let texture = atlas.texture.size_vec2();
    let mut mesh = Mesh::with_texture(atlas.texture.id());
    mesh.add_rect_with_uv(
        Rect::from_min_size((corner / ppp).to_pos2(), vec2(w, h) / ppp),
        Rect::from_min_max(
            pos2(x / texture.x, y / texture.y),
            pos2((x + w) / texture.x, (y + h) / texture.y),
        ),
        tint,
    );
    painter.add(Shape::mesh(mesh));
}

/// Width of the texture unless a single glyph is wider
const ATLAS_WIDTH: usize = 256;

/// Places boxes in rows, one empty pixel apart. Returns their corners and the size of it all.
fn pack(sizes: &[[usize; 2]], width: usize) -> (Vec<[usize; 2]>, [usize; 2]) {
    let width = sizes.iter().fold(width, |width, size| width.max(size[0]));
    let (mut x, mut y, mut row) = (0, 0, 0);
    let corners = sizes
        .iter()
        .map(|&[w, h]| {
            if x + w > width {
                (x, y, row) = (0, y + row + 1, 0);
            }
            let corner = [x, y];
            x += w + 1;
            row = row.max(h);
            corner
        })
        .collect();
    (corners, [width, (y + row).max(1)])
}

/// Where a glyph is drawn on the canvas, in physical pixels.
struct Cell {
    corner: [usize; 2],
    size: [usize; 2],
    /// Room around the glyph's box for soft edges and shadows
    margin: usize,
}

impl Cell {
    /// Corner of the glyph's box in logical pixels
    fn origin(&self, ppp: f32) -> Pos2 {
        let [x, y] = self.corner.map(|v| (v + self.margin) as f32 / ppp);
        pos2(x, y)
    }
}

/// Cells for `glyphs` and the size of the canvas that holds them.
fn cells(glyphs: &[Glyph], ppp: f32) -> (Vec<Cell>, [usize; 2]) {
    let boxes: Vec<_> = glyphs
        .iter()
        .map(|glyph| {
            let size = glyph.size();
            // Shadows grow with the glyph
            let margin = (3. * (size.max_elem() / 16.).max(1.) * ppp).ceil() as usize;
            let size = (size * ppp).ceil();
            (margin, [size.x, size.y].map(|v| v as usize + 2 * margin))
        })
        .collect();
    let sizes: Vec<_> = boxes.iter().map(|&(_, size)| size).collect();
    let (corners, canvas) = pack(&sizes, 4 * ATLAS_WIDTH);
    let cells = corners.into_iter().zip(boxes);
    let cells = cells.map(|(corner, (margin, size))| Cell {
        corner,
        size,
        margin,
    });
    (cells.collect(), canvas)
}

/// Draws `glyphs` and cuts them out into an atlas image.
fn render(glyphs: &[Glyph], ppp: f32, theme: Theme) -> (ColorImage, HashMap<Glyph, Sprite>) {
    let (cells, size) = cells(glyphs, ppp);
    let mut canvas = Canvas::new(size);
    // Masks are white in every theme; the light one does not change the colours of the palette
    for (masks, theme) in [(true, Theme::Light), (false, theme)] {
        for mesh in draw(size, ppp, theme, |painter| {
            for (glyph, cell) in glyphs.iter().zip(&cells) {
                if glyph.is_mask() == masks {
                    glyph.draw(painter, cell.origin(ppp), Color32::WHITE);
                }
            }
        }) {
            canvas.mesh(&mesh, ppp);
        }
    }

    let painted: Vec<_> = cells
        .iter()
        .map(|cell| canvas.painted(cell.corner, cell.size))
        .collect();
    let sizes: Vec<_> = painted.iter().map(|&(_, size)| size).collect();
    let (places, size) = pack(&sizes, ATLAS_WIDTH);
    let mut image = ColorImage::filled(size, Color32::TRANSPARENT);
    let mut sprites = HashMap::new();
    for (i, &glyph) in glyphs.iter().enumerate() {
        let ([left, top], size) = painted[i];
        let at = places[i];
        for y in 0..size[1] {
            for x in 0..size[0] {
                image[(at[0] + x, at[1] + y)] = canvas.color(left + x, top + y);
            }
        }
        let origin = cells[i].corner.map(|v| (v + cells[i].margin) as f32);
        let offset = vec2(left as f32 - origin[0], top as f32 - origin[1]);
        sprites.insert(glyph, Sprite { at, size, offset });
    }
    (image, sprites)
}

/// Runs egui painting on a private surface of `size` physical pixels; returns its triangles.
fn draw(size: [usize; 2], ppp: f32, theme: Theme, paint: impl Fn(&Painter)) -> Vec<Mesh> {
    let ctx = Context::default();
    ctx.set_fonts(egui::FontDefinitions::empty());
    ctx.set_theme(theme);
    // Discs come from the font texture otherwise
    ctx.tessellation_options_mut(|options| options.prerasterized_discs = false);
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
    // Nothing here is textured, and egui insists on the deltas being taken
    output.textures_delta.clear();
    ctx.tessellate(output.shapes, ppp)
        .into_iter()
        .filter_map(|clipped| match clipped.primitive {
            Primitive::Mesh(mesh) => Some(mesh),
            Primitive::Callback(_) => None,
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
    use super::*;

    /// Every glyph from the atlas has the pixels that egui and the GPU make of its drawing code.
    #[test]
    fn atlas_glyphs_look_like_the_drawn_ones() {
        let glyphs = Glyph::known();
        let ink = Color32::from_rgb(0x20, 0x60, 0xc0);
        for ppp in [1., 1.25, 1.5, 1.75, 2.] {
            // The same places as on the canvas: egui's rounding of halves depends on them
            let (cells, size) = cells(&glyphs, ppp);
            for theme in [Theme::Light, Theme::Dark] {
                let image = |from_atlas: bool| {
                    let (glyphs, cells) = (&glyphs, &cells);
                    let mut harness = egui_kittest::Harness::builder()
                        .with_size(vec2(size[0] as f32, size[1] as f32) / ppp)
                        .with_pixels_per_point(ppp)
                        .wgpu()
                        .build_ui(move |ui| {
                            ui.ctx().set_theme(theme);
                            ui.ctx()
                                .tessellation_options_mut(|o| o.prerasterized_discs = false);
                            let painter = ui.ctx().layer_painter(LayerId::background());
                            let gray = Color32::from_gray(0x90);
                            painter.rect_filled(ui.ctx().content_rect(), 0., gray);
                            for (&glyph, cell) in glyphs.iter().zip(cells) {
                                let min = cell.origin(ppp);
                                if !from_atlas {
                                    glyph.draw(&painter, min, ink);
                                } else if glyph.is_mask() {
                                    paint_mask(&painter, glyph, min, ink);
                                } else {
                                    paint(&painter, glyph, min);
                                }
                            }
                        });
                    harness.run_steps(3);
                    harness.render().expect("offscreen wgpu render unavailable")
                };
                let (drawn, atlas) = (image(false), image(true));
                for (glyph, cell) in glyphs.iter().zip(&cells) {
                    let ([left, top], [width, height]) = (cell.corner, cell.size);
                    let mut inked = false;
                    for y in top..(top + height).min(size[1]) {
                        for x in left..left + width {
                            let at = [x, y].map(|v| v as u32);
                            let (a, b) =
                                (drawn.get_pixel(at[0], at[1]), atlas.get_pixel(at[0], at[1]));
                            inked |= a.0[..3] != [0x90; 3];
                            // The GPU rounds after every blended triangle, the canvas once
                            assert!(
                                a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= 3),
                                "{glyph:?} at {ppp}, {theme:?}: {a:?} drawn, {b:?} in the atlas at {at:?}",
                            );
                        }
                    }
                    assert!(inked, "{glyph:?} at {ppp}, {theme:?} is empty");
                }
            }
        }
    }

    /// The atlas is made once and again only for another scale, theme or an unknown glyph.
    #[test]
    fn atlas_is_drawn_again_only_when_needed() {
        let ctx = Context::default();
        let glyph = Glyph::Row(RowGlyph::Process, 16);
        let atlas = |ppp: f32, glyph: Glyph| {
            let mut input = RawInput::default();
            let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
            viewport.native_pixels_per_point = Some(ppp);
            let mut atlas = None;
            let mut output = ctx.run_ui(input, |ui| atlas = Some(Atlas::get(ui.ctx(), glyph)));
            output.textures_delta.clear();
            atlas.expect("one pass")
        };
        ctx.set_theme(Theme::Light);
        let first = atlas(1., glyph);
        assert!(Arc::ptr_eq(&first, &atlas(1., Glyph::Tick)));
        let scaled = atlas(1.25, glyph);
        assert!(!Arc::ptr_eq(&first, &scaled));
        ctx.set_theme(Theme::Dark);
        let dark = atlas(1.25, glyph);
        assert!(!Arc::ptr_eq(&scaled, &dark));
        let unusual = Glyph::Row(RowGlyph::Process, 64);
        let more = atlas(1.25, unusual);
        assert!(more.sprites.contains_key(&unusual) && more.sprites.contains_key(&glyph));
        assert!(Arc::ptr_eq(&more, &atlas(1.25, glyph)));
    }
}
