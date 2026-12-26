# Task Manager localization: contributor catalogs, quality coverage and live language selection

Owner approved implementation, subagents, commits/push and extensive tests on 2026-12-26. Issue #17 is the user-facing motivation. This goal is an evolving evidence ledger, not a rigid route.

## Objective

Make the project-local gettext catalogs the source of truth; enable direct community PO contributions with a reliable CI gate; improve human-quality translations in the first wave de/fr/es/it/nl/pl/ru/uk/tr/zh/zh_TW/ja/ko/pt_BR/pt, then ar/hi/id/vi subject to actual layout/font qualification and reporter priorities. Retain Mission Center attribution and good existing translations. No separate TMS or automated upstream overwrite. No claim of human-native review unless performed.

Add an Options -> Language dialog in Win10 style, System default and English first, native names, live switch without restarting the application or backend; persist selected locale, default system with English fallback. Do not lose selected page/device/process, graph history, paused state, search, configuration, or data identity. Performance is an acceptance gate, not a secondary objective.

## Baseline and evidence

- Source baseline fdffdb70292507751e01afba4c6b6bc11ac972a3 (v1.2.89).
- 45 PO/LINGUAS; stale POT 534 (155 keys absent universally, 7,503 missing slots); verified GNU gettext 1.0 regenerates 532, two generic-ITS AppStream-only obsolete empty metadata keys, no Rust/UI keys lost. Keep historical nonempty obsolete text. Exact merge of all 45 preserved existing translations/fuzzy flags and desktop/XML output; repeat idempotent.
- Debian gettext 0.23.1 compiles MO but cannot extract Rust. Pinned nixpkgs gettext 1.0 supports Rust; actual GNU 1.0 strict check passes 45 baseline catalogs. Numbered {0} and deletion of rust-format flag can bypass GNU checks but runtime freplace only literal {}. Arabic legitimate omitted plural counts; Thai empty extra form accepted by GNU. Tests must distinguish real bugs from legitimate forms.
- Existing runtime loads one catalog via OnceLock, config is loaded later, cached translated summaries/table group labels need one-time invalidation even when paused. Existing 45 MO total 478560 B; avoid added hot-path locks, per-frame parsing, polling, continuous repaint, repeating telemetry snapshots, and unbounded font cache.
- Platform constraints: NC Lab only, no Fedora; use private disposable worktrees/containers. Existing GUI performance protocol perf/README.md and AGENTS.md must be obeyed. Save evidence, cleanup only own artifacts. No external issue comment unless owner explicitly requests (owner may respond personally).

## Milestones / gates

P1. Catalog migration + reproducible gettext 1.0 tooling: exact-key semantic preservation, LINGUAS bijection, no missing/duplicate active keys and shape/format flag checks, fuzzy excluded from MO, partial/untranslated allowed; repeat no churn. Use existing Nix PR gate, not a new release pipeline. Negative fixtures and GNU baseline.

P2. Locale state + live UI: system precedence LC_ALL/LC_MESSAGES/LANG, LANGUAGE ignored in bare C/POSIX, explicit English/source and regional fallback, zh_TW/pt_BR mapping; selected language persisted only after validated latest load. Request token A-slow/B-fast; reject stale A. No I/O/blocking inside App UI/logic, no per-string global lock. One immutable active catalog; switch at frame boundary; cache invalidation from typed state, no synthetic graph samples. Stable locale controls and safe font coverage including CJK; RTL/Indic limitations measured, not hidden.

P3. Locale quality waves: glossary from actual UI semantic context, independent review, preserve valid nonempty upstream translation, fix fuzzy only after semantic check, no invented strings, no fabricated native review. First-wave coverage report for every locale, exclude unsupported glyph/shaping claims until actual GUI check; second-wave decision evidence.

P4. Qualification: Rust 1.96.1 locked fmt, Clippy, workspace/backend tests; real packaged MO and locale lookup/fallback with user-visible UI across native/AppImage/Flatpak/Nix. Compare baseline and candidate using same fixtures/renderers/context, alternating runs with warmup, CPU/PSS/RSS/allocations/UI pass p50/p95/frames per reading. Measure first active fully localized frame, repeated switches including paused/no data and latest-wins, keep graph samples and process identity exact, no memory growth. No new unrelated renderer changes.

P5. Stage independent commits, push feature branch, CI, user-authorized main fast-forward only after tests and unchanged unprotected main; verify release tag and eight expected assets, no checksum sidecars. Report successes, failures and limitations; cleanup own lab after evidence preserved. If any gate fails, isolate defect, iterate; do not promote blind fixes.

## Ledger
- 15:59 UTC: worktrees created from exact unprotected baseline, root coordinating; separate catalog/runtime/audit lanes. No code change yet.
