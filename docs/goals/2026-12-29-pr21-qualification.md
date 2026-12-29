# PR #21 qualification — memory accounting and UI

## Objective and boundary

Evaluate PR #21 (a09f2e628e0fa7f6d25d1749c3e036d2ac7218b0), retain measured improvements and reject misleading or unsafe effects. The main baseline is f3f2f93ebca5e43e118b74781e605ab9a7e0e8e6. PR #21 is stacked on PR #20; the already-tested PR20 candidate 995dee54a0707b9d747daf8e0e14c305c6f42e8a is a comparison baseline in an isolated review branch only. The owner deferred PR20 landing. Neither PR is merged by this research; any promotion decision must distinguish their dependency and changed contracts.

## Iterative qualification

- P0: telemetry identity, dimensions, availability, non-additive accounting, kernel/driver semantics. Prove with red/green fixtures and a controlled live process/mapping probe. Never substitute guessed or clamped residuals for actual measurements.
- P0: helper privilege, identity fences, lifetime, unrelated global effects. No real host-wide cache eviction. Preserve the qualified one-shot swap contract.
- P1: service links, resource navigation, tree/selection/action semantics, GUI/locales and existing user settings; native, AppImage, Flatpak and Nix runtime gates.
- P2: exact candidate fmt/Clippy 1.96.1, workspace and backend tests, diagnostic gates, Python helper, gettext; installed package tests and ABBA native/synthetic resource usage where measurable. No claim of physical GPU coverage on virtual NC Lab.

## Initial observations and decisions

- Original root helper implements `drop_caches=2`, eviction of reclaimable kernel slab across the host, not a GPU-pool-specific operation. A synthetic mock test executed two reclaim requests after one authorization; absent/zero GPUReclaim still issued the mocked write. Reject this operation, retain read-only telemetry. No real kernel writes were performed.
- DRM shared/resident counters cannot establish exclusive physical ownership or disjointness with process PSS/RSS. Existing process metric is PSS where readable and RSS fallback otherwise, not a partition of `MemTotal - MemAvailable`. An owned eight-child shared mapping experiment measured summed RSS +514.16 MiB, summed PSS +64.93 MiB and the machine used estimate +5.51 MiB. Preserve distinct non-additive quantities. Reject privileged attribution and fabricated residual.
- Original source gathers extra memory counters from GUI namespace even in Flatpak; host daemon counters and sandbox proc/sys cannot be assumed to share the same scope. Moved optional GPU and verified-zram counters into the existing host daemon memory sample using optional protobuf fields. No GUI-namespace collection; actual old-wire absence remains unknown. Flatpak uses host IPC, with native/Nix and Flatpak package regression gates.
- Original PR adds 16 translation keys, none translated across the 16 formerly complete non-Russian catalogs. Reconcile only keys retained by qualification, preserve coverage and attribution.

## Independent regression receipts (pre-final candidate)

- Core: 120/120 unit and PR19 forest tests (Rust 1.96.1), exact negative controls for process RAM inflation (6 GiB became 10 GiB), unknown GPU owner inference, optional zero, and unknown-last sorting.
- GPU/backend: exact-source red/green four cases for cross-region resident caps, coherent shared-client merge, overflow, and allocation versus residence. 130 backend tests pass both as root and non-root CapEff=0, one pre-existing ignored; optional old/new protobuf wire test passes.
- Helper: 15/15 including real owned page-out/read-in; original unsafe commands rejected, one authorized operation retained.
- Original installed Flatpak red: private split namespace host fixture reports GPUActive=12,641,280 bytes and GPUReclaim=6,951,936 bytes; sandbox proc lacks those keys, original app reports null in all 3 paired IPC measurements. Candidate uses the existing host memory sample; qualify against the same fixture.
- UI: red exact source controls for missing MainPID linkage and loss of selection following search. Keep explicit widths, stable reveal, visible non-additive warning and independently observed host network. Immutable service glyph geometry prototype 53.248 → 16.309 ms for 150 frames × 40 icons; this is geometry-only, not app-wide speed. Exact mesh parity test retained.
- Local integration lint caught a duplicate incomplete swap outcome arm and a stale kernel glyph test color; restored exact qualified swap dialog and retargeted the test to the retained read-only glyph, no new privileged feature.
- Local gettext 1.0: 45 catalogs / 568 active keys, all 17 formerly complete catalogs complete.

## Installed-package qualification and measured rendering correction

- Exact intermediate `ae9b525f852b1902b02f85f917ec59d1007907d4`: CI run 52615831584 passed all nine required jobs (publication skipped); local Rust tests 744 passed, 0 failed, 16 ignored across required suites. Actual Debian 4/4 IPC snapshots, AppImage installed/extracted verifier passed, Flatpak 15/15 ordinary and 3/3 split-namespace matched host counters. The prior red fixture reported null. This intermediate passed correctness but did not yet meet the Services stress-performance objective.
- Exact intermediate versus qualified PR20 installed packages, ABBA synthetic 512 services/100 processes, 29 visible rows, 34 applied readings per arm: Glow median 1.479% to 2.604% of one core, WGPU 2.083% to 3.437%. The expensive dual-gear mesh (864 vertices and 1296 triangles per row) rather than telemetry is the tested cause. The initial geometry-template cache reduced generation work, but not rendering cost.
- Matched local release builds of the intermediate and the single-glyph variant `edfc31d`: eight ABBA arms, 24 seconds measured each, 34/34 applied snapshots. Glow median CPU 2.60360% to 1.52054% (-41.6%, -1.083 percentage points), PSS 108703 to 100223.5 KiB; WGPU 2.58279% to 2.06218% (-20.16%, -0.521 percentage points), PSS 144982 to 130988.5 KiB. All changed screenshot pixels were inside service icon regions, zero elsewhere; Services tests 4/4 and link-navigation test 1/1 passed. Retain the former lightweight glyph in the dense flat Services list; other cgroup/service-process icons keep their semantics and geometry. No physical GPU or dense expanded cgroup performance claim. Requalify the exact integrated candidate; do not promote the intermediate CI receipt to the final commit.
