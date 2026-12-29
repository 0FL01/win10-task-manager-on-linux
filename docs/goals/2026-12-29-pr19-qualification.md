# PR #19 qualification

Baseline main: `153927ccce52aa5d6446802f8e4e5593a6eba7d8`. Original contribution:
`cf37a7fbe13a7d234947cb923925c843a2f16962`. Preserve the contributor's commits.
The qualification branch is independent of the Dec 28 performance research branch.

## Reproduced defects and gates

| Original defect | Qualification and correction |
|---|---|
| Minimum-PID tree root silently drops kernel/orphan roots, depth cap drops tail | [1,2,10,20,30] → [1,10]; 513/520 visible; complete bounded forest, unique PIDs |
| Indirect app match double-counts descendants; GPU cache keyed only by PID | [10,11,12,12] → [10,11,12], 64 MiB expected vs zero on different represented subtrees; aggregate actual branch |
| Partial cgroup map omits metrics; PID reuse and CR truncation misattribute group | Explicit Unknown group, generation fence, LF-only record separator |
| Expansion delimiter collision and old root layout | Escape reserved components; one-time migration retaining explicit collapsed root and old Apps keys |
| Newly exposed PID 0/1 can receive End task/Kill; recovery widens app action set | Shared action guard, semantic app targets separate from display roots; test commands only, no real signals |
| Deep tree names and expander hit targets leave name column | Bound indentation and hit targets; full UI interaction fixture |
| Profile phase table misses new Cgroups slot | Active final span panics index 47 / length 47; phase-name table and bound fixed |
| Incomplete translations, stale synthetic Unknown on paused locale switch | 32 translations restore 17 complete catalogs; paused live switch retains selection and graph state |
| Arch gcc-libs is a transitional meta-package | Unchanged PKGBUILD makepkg exit 8 in clean Arch, actual ELF uses libgcc_s; use direct libgcc runtime in recipe and builder |

Original forest regression suite: five red cases, two controls; fixed cases green. The integrated
forest suite includes cycles, duplicate/missing links, shared clients across sibling cgroups, the
same numeric client on distinct devices, and 128 seeded adversarial graphs checking unique PIDs,
unique row keys, collapsed/expanded scalar conservation and partial memberships. Apps closures can
overlap across distinct app identities; individual GPU rows are non-additive across shared clients.

## Measured boundaries

Release microbench on equal synthetic PID counts (not whole application, not physical GPU):
the original PR increases GPU apply on 500-deep chain from 0.014 ms in main to 9.440 ms; it
adds actual branch totals that main did not compute. A separate exact-client postorder prototype
reduces active 500-deep aggregation from 23.976 to 11.106 ms but regresses active 1000 and 5000
shallow trees by 9.1% and 14.4% respectively (ABBA, 30 measured iterations per arm). **HOLD**:
not included in this branch. Retain the correctness-only no-device shortcut with field parity.
Cgroup generation verification measures 2.7–3.3 → 6.4–7.5 ms/sweep on 316 live PIDs, exactly
matching memberships. This is measured extra work for correct identity, not a leak.

Local pinned Rust 1.96.1 workspace qualification: 454 passing, 13 pre-existing ignored, no
failures before the final seeded regression addition (which passed, 9/9 forest tests). Diagnostic
collector 54 passing, 2 ignored; gettext 1.0 validated 45 catalogs / 548 source keys. Native
Arch and AppImage migration preflight used the exact published v1.2.103 payload, not the feature
candidate. Confirm exact candidate packages and CI separately; no hardware GPU, physical
suspend, or cross-host monitoring claim.
