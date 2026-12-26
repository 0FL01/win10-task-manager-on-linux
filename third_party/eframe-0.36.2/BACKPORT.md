# eframe 0.36.2 — Wayland frame-callback backport

This is the crates.io release eframe 0.36.2 (MIT OR Apache-2.0), whose original
archive SHA-256 is `55ad41fac6e3149abb4866e93df37dbd33baa95db525c3368c944584e95a5dc2`.
The original package manifest and source provenance are retained. The nested
Cargo.lock was omitted because the application's root lock is authoritative.

The four eframe source hunks from upstream
[emilk/egui#8631](https://github.com/emilk/egui/pull/8631),
commit [85de2e4a1c92f53a432fedf2662df8b66b6cd89c](https://github.com/emilk/egui/commit/85de2e4a1c92f53a432fedf2662df8b66b6cd89c),
by the upstream contributors, apply to 0.36.2 with zero fuzz (line offsets only).
The fifth file in that upstream commit is documentation in egui_glow and
does not change execution. On native Wayland Glow uses swap interval zero and
winit frame-callback pacing; the event loop performs a bounded logic-only pass
when a requested redraw is withheld. X11 retains its original swap setting.
The root [patch.crates-io] ensures all transitive eframe consumers use this same
backport; the rest of the egui stack and visual layout are not upgraded.

Remove this local patch when an upstream release including #8631 can be adopted
and the project passes its complete visual, packaging, and Wayland regressions.
