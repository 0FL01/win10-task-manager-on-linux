# Atlas of the icons drawn by our own code (2026-12-30)

> Historical proposal by imakiri (PR #25). The standalone qualification narrowed this design to the expensive double-gear service row glyph, with direct drawing for the other glyphs and bounded fallback. The measurements below describe the original proposal, not the narrowed implementation.

**Problem.** Every icon drawn by our own code was tessellated and rendered again for every row in
every frame, so the cost of a list grew with the detail of its icons. Most icons are
simple, but the double gear of PR #21, which service groups on Processes have, is a mesh of 864
vertices and 1296 triangles for 256 pixels. Its review put the old single gear back into the Services
list because of that cost.

**Decision.** `win10/glyphs.rs` draws all icons and glyphs once, at the first frame and again when the
scale or theme changes, into one texture. Rows show them as rectangles of 4 vertices, however detailed
the drawing is. The drawing code stays the same egui painting; its triangles are rasterized on the CPU
with the rules of the GPU. Only a turning fan rotor is still drawn in every frame, because each frame
differs.

**Rejected.**
- Caching the geometry (review of PR #21): it saves the UI pass, not the rendering.
- Simpler icons: the look should not be limited by the cost of a row.
- SVG through resvg: the shapes would need a second description, and the snapping to whole pixels at
  fractional scales would be lost.

**Measured.** Services tab, 512 synthetic services, 100 processes, 1280x800, glow, nested KWin, Ryzen
7 9800X3D. Medians of 15 s runs side by side; UI CPU in % of one core (4 runs with llvmpipe, 2 with the
GPU), PSS in MiB (3 and 2 runs).

| Build | CPU, llvmpipe | CPU, RX 9070 XT | PSS, llvmpipe | PSS, RX 9070 XT |
| --- | ---: | ---: | ---: | ---: |
| `main` f3f2f93 | 1.96 | 0.33 | 48.5 | 34.9 |
| `main` + atlas | 1.87 | 0.37 | 49.4 | 35.5 |
| with the double gear (6c4b629) | 2.73 | 0.40 | 61.2 | 37.3 |
| the same + atlas | 1.87 | 0.33 | 49.7 | 35.6 |

With the simple icons of `main` f3f2f93 the difference is within the spread of the runs, except for up to 1 MiB
of memory. With a detailed icon the list stays as cheap as with simple ones.
