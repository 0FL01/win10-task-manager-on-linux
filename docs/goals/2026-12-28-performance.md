# Task Manager performance — live R&D ledger (2026-12-28)

Owner request (Russian): «А что по перфомансу task manager? сними профиль на нескольких стендах и подумай что можно оптимизировать, оптимизируешь на прототипы, проверяешь на регресс очень тщательно и анализируешь. Long Horizon, с саб агентами».

## Objective and invariants

Improve actual end-to-end resource cost at unchanged telemetry fidelity, responsiveness and presentation, not merely microbench numbers. Baseline `153927ccce52aa5d6446802f8e4e5593a6eba7d8` / v1.2.103; all hardware and session experiments isolated on NC Lab (virtual AMD EPYC KVM, Debian 13, six logical CPUs). No interaction with the owner's Fedora or live production. Distinguish renderer/compositor/host/hardware from app costs; synthetic workload controls are not claims about physical hardware. Keep shared source immutable during each matched measurement. Only independent work in parallel, never overlap noisy measurements with builds. Preserve refresh rate and all fields, PID generation, history, translations, responsiveness, geometry and package boundaries.

## Evidence acquisition

1. Baseline: quiet actual package, a private Wayland compositor and Xorg, Glow/WGPU, visible/hidden/paused, live backend and controlled synthetic process counts, CPU ticks per core including actual descendant daemon, PSS/RSS, read/write syscall and wakeup counts, frames/UI phase and first paint. Trace/instrument separate from quiet measurements. Note denied PMU and software renderer limits. Warmup, repeats, ambient load/pressure, exact commands and binary hashes. No process names/command lines in public receipts.
2. Parallel independent RECON: collectors and process models, GUI/rendering, daemon/hardware IPC, external review/negative findings. Read AGENTS.md and historical perf receipts before reopening hypotheses. Each hypothesis needs measured activation and falsifiable control; prototype minimal local diff, regression contracts.
3. Round selection: observed cost x attainable reduction; reject unknown or confounded claims. Profile → hypothesis → prototype → measure paired ABBA → analysis. On positive result reprofile baseline and candidate; no feature removal, hidden latency increase, or silently stale readings. Use exact Rust 1.96.1 locked release production flags, matched renderer and daemon siblings. Analyze matched pairs and spread; treat low CPU ticks near measurement resolution conservatively. Gate meaningful gains against correctness, p95 interaction/startup, memory, metrics freshness and workload scaling.
4. Release gate: review independently, all locked workspace/backend tests and exact Clippy/fmt, native package/Flatpak/Nix compatibility checks if source is promoted, actual user entrypoint E2E (localization, resize/monitor+tiling, pause/visibility, live metrics and process identity). No external push until qualified; no PR without approval. Preserve negative results and scripts; archive receipts and remove only task-owned scratch/build resources.

## Iteration log

- R0: fresh baseline checkout, exact SHA and clean source verified. Host free ~132 GiB, available RAM ~4 GiB; `perf_event_paranoid=3`. Five independent agents tasked (GUI measurement, process collector, renderer, daemon, reviewer). No candidate promoted.
