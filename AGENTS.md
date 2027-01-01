# Task Manager

Task Manager: system monitor (processes, CPU, memory, disk, network, GPU, services) in Rust with an egui/eframe UI (pure-Rust GUI stack) in the style of the Windows 10 Task Manager, built clean-room from measurements (`docs/win10-spec/`). Based on Mission Center: its statistics backend (magpie) and ported logic; keep the attribution (README "Based on Mission Center", About dialog, `Mission Center Developers` copyright headers) intact. Goals: `docs/goals/2026-10-10-egui-gui-port.md` (GTK → egui port), `docs/goals/2026-10-10-win10-skin.md` (Win10 look).

## Map
- `crates/mc-magpie/` — GUI-free client of the magpie daemon (NNG IPC, gatherer thread, `LatestSlot` hand-off, bounded event channel, fixtures, synthetic data); gatherer-side extras without privileges: `users` (process owners), `cgroups` (cgroup v2 path per process), `host` (which machine a snapshot is from), `sockets` (per-process TCP traffic, the only per-process network source; no nethogs, no setup script), `service_impact` (bounded on-demand advisory systemd dependencies, never action permission).
- `crates/mc-core/` — GUI-free logic: settings (`config.rs`, keys = former GSettings keys), formatting, i18n (pure-Rust `.mo` reader), sidebar ordering, process/service tree model; `gpu.rs` owns GPU identity, availability and aggregation for every view.
- `crates/mc-graph-core/` — local, GUI-free graph data/scaling core carried from upstream graph-widget; provenance in `docs/PROVENANCE.md`.
- `crates/mc-graph/` — egui time-series graph on top of `mc-graph-core`; `GraphStyle::Win10`.
- `crates/mc-ui/` — egui UI, depends on egui only:
  - `app.rs` shell (state, data intake, commands);
  - `win10/` the Win10 look: `palette`/`metrics` (all numbers from the spec), `fonts` (Open Sans), `paint` (pixel-exact helpers), `chrome` (CSD title bar, menu bar, tabs, footer), `menu`, `listview`/`flatlist`, tabs `processes`, `performance`, `details`, `services`, and `style`/`dialog` for standard egui widgets;
  - `perf/` device models (`DevicePage::win10_view`; consolidated `batteries` and `cooling` group pages own keyed children), `table.rs` (process/service tree view state), `dialogs.rs`, `smart.rs`. There is no settings window: options live in the View/Options menus and context menus; everything else is fixed.
- `crates/mc-ui/assets/fonts/` — bundled Open Sans variable font (SIL OFL 1.1, `OFL.txt`).
- `crates/mc-ui/assets/icons/` — SVGs carried from Mission Center, embedded by the egui UI.
- `apps/taskmanager/` — eframe binary `taskmanager` (app id `io.github.taskmanager.TaskManager`, settings `~/.config/taskmanager/config.toml`, copied once from `~/.config/missioncenter/`) (`--fixture`, `--synthetic`, `--dump-readings`, `--renderer wgpu|glow`, `--perf-overlay`, `--bench-seconds`).
- `xtask/` — dev/packaging tasks (`cargo xtask help`).
- `docs/port-spec/` — frozen historical GTK specs (msgids, formats, behaviours); source-history links are in their headers.
- `docs/win10-spec/` — clean-room visual spec (`spec.md`) and pixel probes (`probes.json`); `tools/measure_refs.py` reproduces the measurements from local screenshots in `references/` (git-ignored, never committed).
- `subprojects/magpie` — tracked backend sources, separate Cargo workspace; GPU collectors are in `platform-linux/src/gpus/`; hwmon fans and temperature sensors in `platform-linux/src/fan/`. Only its nested `platform-linux/crates/app-rummage` is a required submodule.
- `support/bundle-gpu-libs.py` — private GPU ABI staging/verification; daemon-only relative RUNPATH, no redistributed NVIDIA driver or global loader override.
- `po/` — gettext translations (project-owned, Mission Center attribution preserved); `data/` — icons, desktop/metainfo.

## Rules (Win10 look, clean room)
- Implement only from `docs/win10-spec/spec.md`: no Microsoft pixels, icons, fonts or code in the repository; draw icons ourselves; never commit `references/`.
- Geometry and colours live in `win10/metrics.rs` and `win10/palette.rs`; mark own design (not measured) as such in the spec.
- Draw 1 px lines and fills with `win10::paint` (meshes; egui's rect tessellation loses single pixels). Place text by cap top (`paint::text`).
- Only the expensive double-gear service glyph is eligible for the bounded `win10/glyphs.rs` atlas. Preserve the direct geometry, physical snapped center, palette and clip. Unsupported DPI, unusual box widths, opacity or texture limits use the original direct draw; ordinary marks remain direct.
- Names: `mc_ui::APP_NAME` ("Task Manager"), binary/package `taskmanager`, app id `io.github.taskmanager.TaskManager`, gettext domain `taskmanager`. The Mission Center backend keeps its names (`missioncenter-magpie`, `share/missioncenter/hw.db`, flatpak `missioncenter-spawner`). Internal crate names (`mc-*`) are unchanged.
- The application icon (`data/icons/hicolor/*/apps/io.github.taskmanager.TaskManager.png`) was provided by the user (fan redraw) and is outside the clean-room rule.

## Rules (egui port)
- Layers: `mc-magpie` → `mc-core` → `mc-graph`/`mc-ui` → app; `mc-graph-core` is GUI-free. `mc-core`/`mc-magpie`/`mc-graph-core` must never depend on egui/eframe/GTK.
- No I/O, IPC or blocking calls in `App::ui`/`App::logic`; talk to magpie only via `Request`s and `Event`s; persist settings via `ConfigWriter`.
- No unbounded channels. Snapshots go through `LatestSlot` (overwrite), events through bounded `sync_channel`.
- Modal input has one explicit owner; opening/closing and asynchronous receipt frames must not dispatch background actions, even when egui hit testing still reflects the previous pass. Confirm destructive actions only by a real primary pointer click; synthetic keyboard/accessibility clicks do not authorize a kill. Do not construct UI geometry on transient unusable viewports; preserve the geometry state machine and restore the dialog on a usable viewport.
- Service Stop/Restart always requires explicit target-specific confirmation. Unknown/empty dependency evidence does not authorize an action; use the guarded oneof request and manager-qualified identity check under its daemon cache lock plus a targeted live manager check, no raw-ID fallback or automatic destructive IPC retries. Do not stop real host services during tests.
- GPU percentages use the busiest engine; groups deduplicate PIDs/DRM clients before summing each engine. Unknown is not zero; device memory never comes from process sums. Collect counters on the host-side backend, not the Flatpak GUI.
- Processes → System is read-only and non-additive: retain the existing process-memory estimate; display optional GPUActive, GPUReclaim and verified zram allocator counters from the host daemon's memory sample. Never infer an Other residual or exclusive per-process physical RAM ownership by adding DRM telemetry. Preserve measured zero versus unavailable. No GPU-pool reclaim or additional privilege path.
- Repaint only on events (new readings, input, icon decoded). Never call `request_repaint()` unconditionally. Hidden windows run `logic` only. The one continuous animation is the Cooling fan glyphs (`win10/fan_spin.rs`): it requests frames (≥ 1/240 s apart, vsync-paced) only while a visible rotor moves, View → "Animate fans" is on and updates are not paused.
- Rebuild table rows / format strings / graph geometry only when data, sort, filter, size or expansion change.
- Translatable strings use `mc_core::i18n::{i18n, i18n_f, ni18n_f, ...}` with shared msgids preserved from the GTK app (see `docs/port-spec/`); mnemonic underscores are part of the msgid, strip them for display with `strip_mnemonic`.
- New Task Manager strings and direct translation PRs are maintained in `po/` (see `CONTRIBUTING.md`). Use the pinned `i18n` Nix dev shell and `python3 support/i18n.py sync` after source-key changes; run `python3 support/i18n.py check` without mutating catalogs before commit. Preserve translator credits, plural rules, and fuzzy/obsolete history.
- No `Arc<Mutex<AppState>>`; views mutate state through `Cx` and typed `Command`s.
- Recorded fixtures (`--dump-readings`) contain private process data: keep them under `testkit/fixtures/live/` (git-ignored). Tests use `mc_magpie::synthetic_series`.
- Start nested compositors only after establishing an owned private session bus and private HOME/XDG/runtime boundary, including in ad-hoc ignored scripts; `--virtual`, a separate socket or a process session is not isolation. Use supported `cargo xtask bench-idle` (`perf/README.md`).
- Report only measured numbers (method and historical evidence in `perf/README.md`); screenshots only from real renders (`target/ui-snapshots/`).
- Run `cargo fmt` after touching Rust code.

## Verify
- `cargo fmt --all --check` — nonmutating formatting check.
- `cargo test --workspace` — includes local graph core and xtask, Win10 pixel probes (`tests/win10_probes.rs`) and offscreen snapshots (needs a wgpu adapter); renders go to `target/ui-snapshots/`.
- The native-release CI pins Rust 1.96.1 and runs `cargo clippy --locked --workspace --all-targets -- -D warnings`. Before push, run Clippy with that exact toolchain and fix every diagnostic; fmt/tests or Clippy on another toolchain do not substitute, and do not silence a lint without a documented reason.
- After every push, use GitHub Actions tools to wait for CI/CD on the pushed SHA and verify all required jobs and expected artifacts/releases; only then report success.
- Backend edits: `cargo fmt --manifest-path subprojects/magpie/Cargo.toml --all --check`; `cargo test --manifest-path subprojects/magpie/Cargo.toml -p magpie-platform-linux -p magpie-types --locked --release` (not included in root `--workspace`).
- `cargo run -p taskmanager-app -- --synthetic 300` — run without the daemon (glow renderer by default, `--renderer wgpu` optional); `cargo xtask run-dev` — run with the real magpie.
- `cargo xtask bench-idle` — egui wgpu/glow idle and synthetic-table benchmarks (see `perf/README.md`).

## Docs
- `README.md` — dependencies, packaging, env vars.
- `docs/PROVENANCE.md` — Mission Center authors, upstream graph revision and original Silver notice.
- `docs/goals/2026-10-10-egui-gui-port.md` — port contract and current state; `docs/goals/2026-10-10-egui-gui-port-plan.md` — approved plan.
