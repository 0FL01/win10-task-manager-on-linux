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
