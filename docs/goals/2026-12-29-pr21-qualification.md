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
