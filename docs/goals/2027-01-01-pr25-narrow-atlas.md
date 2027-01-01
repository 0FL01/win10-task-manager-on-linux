# Narrow service gear atlas (PR #25)

## Objective

Reduce real UI drawing cost in dense service-group rows without changing the
measured look, text, controls, resource contract or unrelated UI. Keep ordinary
Services and small glyphs at least as efficient. No new dependency, background
polling or global renderer policy. Preserve original author imakiri's identity
and credit. Baseline `d273ec0e12fad805d3aecfa5a6d1a8a34df0de58` (v1.2.126),
original proposal `b0ceedcc5ebf89cf2ea5f66e87441a12992a5aca`, original-author
port `5c9cdfcf0b32a4540adeb453dc4ae2578bbc8daf`.

## Decision ledger: initial audit

- Original atlas phase test used integer physical anchors only. Our direct vs
  atlas WGPU phase sweep at 1.25/1.5/1.75 DPI, two themes, 16 glyphs and 16
  origins: 1038/1536 comparisons differ by more than 3 per channel even after
  best integer translation. In actual installed GUI at 125%, 362 Glow and
  399 WGPU pixels exceed that tolerance; repeated same-side captures equal.
- Original MenuRadio compared with pre-rasterized discs off on both sides.
  Production default is on, and this glyph already uses a textured quad.
  Six tested default-renderer comparisons diverge. Leave it direct.
- Actual max texture side is 2048. Original ppp8 atlas 384×2954, temporary
  raster canvas 76,693,504 bytes; debug context rejects the texture. No
  claim of installed release crash. Check budget before allocation, actual
  image dimensions, and fallback; no repeated rejected build.
- Cast from `rect.width()` to u16 truncates fractional subtraction:
  a 16 logical pixel rect at x=29.1 can become 15.999998 → glyph key15.
  Use only semantic size keys; do not cache arbitrary sizes.
- Exact CI Debian13 binaries (d273ec0 vs b0ceedc), software renderer NC Lab,
  24 valid ABBA arms. CPU percent of one core, median of two arms per side:
  Services100 Glow 1.468→1.437 (noise), WGPU2.156→1.937; dense100
  Glow2.374→1.875, WGPU2.624→2.218; dense125 Glow2.549→2.149,
  WGPU3.248→2.899. The dense workload has 100 distinct service groups,
  15 visible at100%/12 at125%, not 512 simultaneously painted rows.
  These data support narrowing to the expensive two-gear glyph, not a
  wholesale conversion of the UI.
- Settled mesh probe: dense row scene 233→258 meshes, 69,618→9,684 indices,
  0→42 texture switches; fewer indices can trade for more batches. Current
  ordinary Services keeps its inexpensive single gear.

## Acceptance

1. Preserve original small glyph paths and color semantics exactly; no
   general mask or texture cache for menu, expander, sort, scroll, caption,
   battery, fans, kernel/computer, simple process or ServiceProcess.
2. Cache only qualified two-gear sizes/scales. Match the original physical
   center snapping, not a new layout. Test actual fractional phase, both
   themes, foreground/background, clip/offset, 16/48 sizes; direct fallback
   for unsupported sizes/scale/cap. Test cache reuse, cap/theme/scale
   invalidation and bounded temporary/result allocation.
3. Full pinned Rust fmt/Clippy/workspace baseline checks, independently review
   code for new regressions including existing Stop/Restart confirmation.
   Exact CI all package jobs; installed synthetic GUI A/B, both renderers,
   Services and dense groups at 100%, dense 125%, reproducible screenshots
   and matched CPU/PSS/frame/readings. No physical GPU result inferred.
4. Retain the optimization only if the real dense workload gains meaningfully
   without regressions in comparable normal workload and screenshots. Treat
   an inconclusive bench as inconclusive. Record negative controls, actual
   evidence and qualification limits, not aspirational claims.

The plan may change based on measurements. No promotion or merge until owner
review of the exact candidate.

## Narrow implementation and source gate

Only the original double-gear drawing gets an optional two-size texture. All
other glyph callsites return to the baseline. The sprite offset is relative
to the original physical center of the large gear, including its rounding;
the original vector draw is also the atlas source. The eligible scales are
1, 1.25, 1.5, 1.75, and 2, physical anchors bounded to 4096 pixels; other
scales, unusual f32 width, and non-unit painter opacity stay direct. Cache
keys include scale, theme and negotiated texture limit, including rejected
attempts. Both canvas and texture are preflight-bounded at 512 KiB and
128 KiB respectively, and unexpected textured/callback primitives reject
the build. No broad cache for small marks.

The new seven glyph tests pass, including raw default WGPU comparisons at
the chosen scales, clipped and far physical center ties, odd-width/opacity
fallback, high zoom with the actual 2048 limit, and cache upload/free and
rejected-key reuse. The actual 48px properties dialog exercises the named atlas texture in at
least one case and remains visible across both themes and tested DPI; About contributor
credit remains visible at the minimum and default window sizes. An early
test harness failed by dropping an unapplied `TexturesDelta`; this was
corrected by consuming/clearing test deltas, with the runtime cache
unchanged. Independent review found no new source blocker. These results
do not establish a performance win or a physical GPU result; the installed
benchmark and exact CI remain separate promotion gates.

Local qualification: pinned Rust 1.96.1 formatting and locked workspace
Clippy (`--all-targets -- -D warnings`) passed. The complete locked workspace
test run passed **515 tests, zero failures, 13 ignored** (including the new
actual renderer/property regressions and doctests). Independent source review
passed. Initial two lint diagnostics in the test harness were fixed; no lint
was suppressed.
