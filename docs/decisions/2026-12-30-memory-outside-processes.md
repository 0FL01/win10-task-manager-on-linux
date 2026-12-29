# Memory that no process accounts for (2026-12-30)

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

## Independent qualification amendment (2026-12-29 UTC)

The original observations above describe the submitted PR, not the qualified implementation.
The process metric uses hybrid estimated residency and RSS fallback; even exact PSS includes
reclaimable file pages. `MemAvailable` is an estimate, and DRM residency may overlap mapped
RAM or other clients. The original additive partition, inferred Other and per-process GPU RAM
addition do not follow from these counters. Preserve the observed host counters independently.
`drop_caches=2` drops reclaimable kernel slab across the system; it is not a GPU-pool-specific
operation. The global action and privileged owner inventory are removed, and the separately
qualified one-shot swap helper is unchanged apart from an explicit rejection regression test.
Optional host counters are sampled by the host daemon, preserving absent/zero distinction and
Flatpak scope; the wire additions are optional. See the [qualification ledger](../goals/2026-12-29-pr21-qualification.md).
