# PR #20 qualification: swap-in, dialog and glyph changes

Baseline main: `f3f2f93ebca5e43e118b74781e605ab9a7e0e8e6`; original
contribution `a7420ed384b2efc88fb94e4eca260eed6ba3e7ac`. Objective: retain
truthful UI and a bounded, explicitly authorized manual prewarm, without
weakening process identity, memory headroom or idle-cost contracts.

## Reproduced defects

| Original defect | Evidence and correction |
| --- | --- |
| Cancellation was checked after workers started | Pre-cancel synthetic fixture returned completed, one actual mocked read. Check before planning, before each bounded operation and after the operation; atomic cancellation/close, one active request. |
| Progress was scheduled bytes, even on failed reads | Two mocked 4 KiB failures reported 8192 done. Count actual full reads; short reads, errors and remaining swap have explicit failure/incomplete states. |
| Budget was VmSwap but shared-file extents were read | Synthetic 1 GiB scheduled, 4 KiB VmSwap, 64 KiB headroom passed. VmSwap excludes shared data; remove shared extent reads. Check available memory and visible cgroup ancestors including root before bounded reads, no inactive-file credit. |
| PID generation probe separated from later numeric path opens | Single start-tick check before smaps/mem/pagemap opens. Pin proc directory descriptor; recheck identity and all UIDs, reject protected PID 0/1, duplicate/stale/foreign targets, bounded request. |
| Privileged helper lived across multiple actions; EOF and competing cancellation | One operation per authorization, bounded valid stdin, closed-pipe exit, nonblocking caller writes and bounded EOF handling, no polling when idle. New request cannot override an active request. |
| Unsupported runtime still offered an actionable menu | Check native runtime, ordinary UID, cgroup v2 and read-only PAGEMAP_SCAN probe on our process; disable synthetic/recorded/Flatpak and unavailable runtime. Nix Python store path and polkit wrapper. Rendered test ensures synthetic cannot start privileged operation. |
| New translations left previously complete catalogs partial | All eight new keys translated for 17 complete locales. GNU gettext 1.0: 45 catalogs / 556 active keys, 11/11 maintenance tests. |
| New default Name width departs from measurements and increases horizontal pressure | Retain measured 234 logical pixels, user resizing remains; batched physical-pixel chevron mesh avoids a mesh allocation for every physical column. |

## Direct tests and boundaries

Original Python tests passed but missed the counterexamples. Corrected
unprivileged tests run on owned fixture mappings with MADV_PAGEOUT when actual
swap is available (14/14 on NC Lab). Rust worker focused tests 8/8. Private
container with own polkit daemon, disposable user and test-only AUTH_SELF
rule exercised real PAM authorization through pkexec. The exact helper
returned 96 MiB to RAM, and a registered authentication agent with app-style
piped stdin/stdout returned 64 MiB. Denied prompt, stale generation, a second
authorization, foreign-owned controlled 64 MiB fixture untouched, immediate
cancel and cgroup limit refusal also passed. Limit case: 102948864 bytes
swapped unchanged, 100663296-byte cgroup limit with 41881600 bytes current.
No reading of other live user processes and no host-wide swap pressure.

The guard is conservative, not an atomic kernel reservation; concurrent
allocations, cgroup migration, exec/mapping changes and swap faults may make a
return partial. This operation does not return shared memory or reclaim
physical RAM. Restrict elevated reads to the authorizing user's identity;
a group containing other owners can be refused, not silently widened.
The test-only AUTH_SELF policy is not shipped. Physical desktop graphical
authorization, real NixOS graphical agent, zram-only and slow-storage
performance are not established by this container.

## Performance: matched owned fixture

NC Lab has file swap, not a zram-only configuration. ABBAABBA, four arms each
with approximately 129 MiB logical VmSwap, threshold 2 GiB reserve and
no real authorization time: all eight returned to zero VmSwap. Original
median wall 0.063151 s, CPU 0.296206 s; corrected 0.408968 s, CPU 0.419737 s.
The original was faster but failed demonstrated safety/accounting contracts.
64 KiB guarded prototype took about 2 s; four 1 MiB concurrent reads did not
offer a meaningful wall improvement over one bounded read and cost more CPU.
Use single 1 MiB batch; no long-lived worker activity after action.

Actual next interaction comparison (ABBA for each workload, matching
logical swapped bytes and exact output digest, authorization excluded):

| Workload | Direct interaction | After prewarm | Total including prewarm |
| --- | ---: | ---: | ---: |
| Touch every page | 195.5 ms | 1.01 ms | 468.4 ms |
| Touch 1 in 16 pages | 16.19 ms | 0.32 ms | 513.3 ms |

Prefetching in advance can avoid subsequent page-fault latency, but manual
prewarm is not a general time-to-result optimization. No claim about
physical RAM recovered, disk I/O or benefit on the owner's Fedora zram
configuration. Preserve the explicit action; no automatic page-in.

Full CI and installed artifact qualification are separate gates; report
actual results and untested environments before deciding about merge.

## Hosted fixture portability

The first hosted checks attempt timed out while downloading Ubuntu packages
from the runner's Azure mirror. The second reached the Python tests and
exposed a fixture-only portability error: Python 3.12 does not export
`mmap.MAP_NORESERVE`. Reproduced on Ubuntu 24.04 / Python 3.12.3
(10 passing, 4 fixture startup failures). The large untouched virtual range
now uses an anonymous private PROT_NONE mapping; no extra committed pages
or version-specific flag is needed. Ubuntu 24.04 and Debian 13 both execute
all 14 Python tests successfully on NC Lab with real owned page-out.
Runtime source is unchanged from the fully exercised candidate.
