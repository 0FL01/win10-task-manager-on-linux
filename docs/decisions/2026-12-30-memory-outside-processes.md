# Memory that no process accounts for (2026-12-30)

> Historical proposal by [imakiri](https://github.com/imakiri), submitted in [PR #21](https://github.com/0FL01/win10-task-manager-on-linux/pull/21). The text below records the original observations and proposed design, not the behavior of the standalone port. See the qualification amendment at the end.

**Problem.** The sum of the processes was about 10 GiB below the used memory of the machine. Most of
the gap was RAM that the GPU driver uses for buffers (`GPUActive` in `/proc/meminfo`, 10.7 GiB): the
kernel counts it in no process's RSS. The rest is kernel memory and zram.

**Decision.**
- A section "System" splits the machine: all processes, the parts the kernel counts itself, and
  "Other" as the remainder. Its totals are those of the Performance tab. A resource may repeat
  between sections, never inside one.
- RAM the GPU driver has freed but keeps for its next buffers (`GPUReclaim`) has a row of its own.
  The kernel can take it back, but `MemAvailable` does not include it, so it counts as used: 6.2 of
  17.2 GiB right after a desktop session ended. Before that it was hidden in "Other". Its menu
  returns the RAM (`2` to `/proc/sys/vm/drop_caches`, as root): 6.5 GiB became 12 MiB. This also
  drops the caches of file names, which fill again by themselves; there is no way to free the pool
  alone.
- Columns go by the physical medium: CPU Memory is what is in the RAM, GPU Memory only what is on
  the adapter. The sum of both is a hidden column, "Total GPU memory".
- RAM used for the GPU is added to the processes that own it, in every section and in Properties.
  Without root this covers processes whose `/proc/PID/fdinfo` is readable. For the others (KWin has
  `cap_sys_nice`) the footer offers to read them as root when more than 1 % of the RAM has no known
  owner. Nothing asks for a password by itself. Values read as root are marked with a shield.
- The root helper of "Return from swap to memory" answers this too: one password per run for both.
- amdgpu keeps counting discarded buffers in `drm-resident-*` (one process had 1769 MiB resident with
  488 MiB allocated; the sum was 4.2 GiB on a card using 2.2 GiB). Resident memory is therefore
  capped: VRAM by `drm-total-vram`, the other regions by the sum of all totals, because buffers
  evicted from VRAM still have their total there.
- Control groups named `*.service` are linked to the Services tab and back, and their processes have
  a gear in the icon. The nearest service counts; a service of another user is not linked.
- Default sorting: Processes by CPU Memory; Services by status (Running, Stopped, Disabled, Failed),
  so that one click on the header puts the failed ones first.
- A double click on a value goes down to the process with the largest usage of its own, not the
  largest branch: many small processes must not hide a big one.

**Rejected.**
- A locked row in System that asks for the password when opened: hard to find, and the processes
  themselves kept showing too little.
- Separate rows with the RAM used for the GPU by process: they repeated the processes of the section.

**Limits.**
- "Other" also holds the errors of the measurement: values are read one after another.
- A GPU client shared by processes counts for each of them; the driver's own counter
  (`mem_info_gtt_used`) was 1.3 GiB above `GPUActive`, the reason is not known.
- The Details tab shows the memory of the process alone.
- Restarting a service has no check of what depends on it: `plasma-kwin_wayland.service` is bound to
  the target of the whole session.

## Independent qualification amendment

The original observations above describe the submitted PR, not the standalone implementation.
The existing process metric estimates residence using anonymous and shmem RSS plus an approximate
share of file-backed RSS, with a plain RSS fallback. Even exact PSS includes reclaimable file
pages. MemAvailable is an estimate, and DRM residency may overlap mapped RAM or other clients.
The original additive partition, inferred Other and per-process GPU RAM addition do not follow
from these counters. Preserve the observed host counters independently, with a visible
non-additive heading, including when ordinary type grouping is disabled.

The proposed global cache action does not release only GPU pages: the Linux kernel documents
`drop_caches=2` as a system-wide reclaim of reclaimable kernel slab. Privileged GPU owner
inventory likewise cannot establish exclusive physical ownership. Both are excluded. The owner
chose the **standalone** PR21 port: PR20's swap return helper/action, dialog changes, new default
Swap column and expanded group display changes are not included.

Optional GPUActive, GPUReclaim and zram allocator counters are sampled by the host daemon,
preserving absent/zero distinction and Flatpak scope; the wire additions are optional. Zram
allocator bytes include allocator overhead and need not belong to swap. Keep the existing process
memory metric unchanged in every tab. Reject inconsistent amdgpu residence instead of capping it
to a guessed regional allocation; legitimate eviction between preferred and current placements
must not be treated as overcount by itself.

Service/cgroup links use the observed main PID and manager context. Navigation follows a stable
row key through sort/filter/snapshot changes.

Changed 2027-01-01: the Services list shows the same two gears as Processes and Service Details,
so that a service looks the same everywhere. Before, it kept its own single gear because the
dual-gear mesh was slower. Measured for 40 icons, drawing and tessellation, release build, best of
2000 frames at scale 1: 26 µs for the single gear, 234 µs for the two gears. The list repaints
only on events, and a glyph atlas (PR #25) would draw each icon as one rectangle.

See the [standalone port qualification contract](../goals/2026-12-30-pr21-standalone.md).
The independently tested stacked candidate is historical evidence only, not a qualification of
this different code tree.
