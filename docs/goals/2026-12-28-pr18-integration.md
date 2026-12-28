# PR #18 qualification and integration

Intent: retain useful Apple/ARM and general telemetry improvements from Tockmachka's PR #18, correct regressions before integration, maintain continuous and truthful monitoring. Baseline main e6b072395884b27ccc384ba61eac68a8703ff855 (v1.2.96); incoming PR b0b29cc206db772bea218245f7c6c59d4e6c158c. Preserve contributor commits; no forced update to contributor's branch. No merge before candidate gates and owner authorization.

## Evidence and plan (mutable)

- P1: hidden sampling compresses real time into graph sample indexes. Keep periodic reduced-mode hardware telemetry and bounded process refresh contract, retain only independent wake/idle improvements. Verify real hidden workspace graph continuity and post-restore rates, benchmark timeout, signal exit, compositor liveness. A zero-read CPU claim is not equivalent to continuously monitoring hardware.
- P1: preserve virtual network visibility/filtering after correcting NM D-Bus DeviceType u32, with mapping/fallback and merge regression tests. Generic/TUN do not imply physical/VPN.
- P1: separate CPU frequency, RAM data rate and fan rotation labels; retain previously qualified 17 complete locales, all 45 catalogs, exact extraction and strict semantic checks. Preserve translation history.
- P2: deadline-only wake for active benchmark, no permanent hidden UI polling.
- P2: preserve visible Partial GPU telemetry warning and add sensor identity in hover.
- Independent review: CPU graph sample units must not mix Hz with BogoMIPS when hardware maximum exists but current frequency unavailable. Additional findings are triaged by evidence, not implementation novelty.

## Acceptance

Exact pinned Rust 1.96.1 locked fmt, workspace/all-target Clippy and tests; separate backend tests and existing diagnostic profiles; gettext pinned extraction/check and MO semantics. Verify actual native GUI + daemon both Glow/WGPU on isolated headless Wayland, hidden/refocus and auto-exit, localized picker/glyph gate, source/package checks and premerge CI across native distro, AppImage, Flatpak and Nix artifacts. Measure only matched cases and state limitations: no physical Apple M5, Wi-Fi PHY association/roaming or physical GPU/Hyprland validation available here. Do not equate synthetic fixtures with physical hardware. Release must remain on main until qualification succeeds.

## Follow-up discoveries and decisions

- Process PID reuse: require known matching start ticks before retaining raw per-process CPU/I/O baselines. This is a metrics rebaseline only, not a change to the process action protocol.
- `/proc/cpuinfo`: label frequency by actual source rather than the old `<100` heuristic. Clock graph resets only on Hz/BogoMIPS unit transition; unaffected graphs and locale refresh preserve samples.
- SMC temperature fallback: optional age of coherent asynchronous cooling sample, conservative timestamp before refresh; require age <= three configured refresh intervals. Missing age from old daemons or stale sample does not overwrite native CPU/GPU data or invent current Apple values. No additional polling or synchronous I/O.
- Apple DCS is optional custom-kernel telemetry: contributor's `7.4.0-j813dcs3` observations are useful but the public Aurora main/integration sources checked did not expose that attribute. Do not equate this with universally available Apple M5 DCS.
- CPU idle savings from suspending all scans are not comparable to the existing monitoring contract. Keep periodic reduced telemetry; expensive app/process/service scans remain omitted while hidden. Keep partial GPU state visible.
- Integration: use a maintainer branch containing the exact original PR head and separate fixups. Verify `git merge-base --is-ancestor b0b29cc206db772bea218245f7c6c59d4e6c158c HEAD`; use an ancestry-preserving merge or fast-forward when approved, not squash/rebase. This avoids changing the author's fork and gives GitHub a chance to mark the original PR merged automatically. Candidate CI must include explicit successful Nix check (the main publication condition alone does not require that success). Compare tested tree with landed tree and verify PR/release afterwards.
