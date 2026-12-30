# Atlas of the icons drawn by our own code (2026-12-30)

**Problem.** The double gear of a service is a mesh of 864 vertices and 1296 triangles for 256
pixels. The review of PR #21 measured its cost in the Services list and put the old single gear back
there.

**Decision.** `win10/glyphs.rs` draws all icons and glyphs once, at the first frame and again when the
scale or theme changes, into one texture. Rows show them as rectangles of 4 vertices. The drawing code
stays the same egui painting; its triangles are rasterized on the CPU with the rules of the GPU. Only a
turning fan rotor is still drawn in every frame, because each frame differs.

**Rejected.**
- Caching the geometry (review of PR #21): it saves the UI pass, not the rendering.
- Fewer vertices or the single gear: changes the look.
- SVG through resvg: the shapes would need a second description, and the snapping to whole pixels at
  fractional scales would be lost.

**Measured.** Services tab, 512 synthetic services, 100 processes, 1280x800, glow, nested KWin, Ryzen
7 9800X3D, UI CPU in % of one core, medians.

Cost of the gear itself, one run at a time, 30 s each, 4 runs per value (PR #21 review tree):

| Renderer | double gear | with cached geometry | single gear |
| --- | ---: | ---: | ---: |
| RX 9070 XT | 0.35 | 0.33 | 0.33 |
| llvmpipe | 2.70 | 2.67 | 2.05 |

So the difference found in the review exists with software rendering and is within the resolution of
the measurement on a real GPU.

The atlas, four builds side by side, 15 s each, 4 runs per value with llvmpipe, 2 with the GPU:

| Build | llvmpipe | RX 9070 XT | UI pass p50, ms (llvmpipe) |
| --- | ---: | ---: | ---: |
| `main` f3f2f93 | 1.96 | 0.33 | 0.17 |
| `main` + atlas | 1.87 | 0.37 | 0.15 |
| `feat/service-impact` 6c4b629 | 2.73 | 0.40 | 0.42 |
| `feat/service-impact` + atlas | 1.87 | 0.33 | 0.16 |

On `main` the atlas gains nothing measurable, its icons are already cheap; with the double gear it makes
the list as cheap as on `main` without changing a pixel by more than 3 of 255 levels
(`atlas_glyphs_look_like_the_drawn_ones`).
