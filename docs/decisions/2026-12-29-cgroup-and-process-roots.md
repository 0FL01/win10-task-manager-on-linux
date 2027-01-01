# Control group and process trees next to Apps (2026-12-29)

**Problem.** "Background processes" was in fact every descendant of PID 1, app processes
included, while Apps held only what the backend matched to a desktop entry: a browser could show under 1 MiB
there with gigabytes of its processes listed only below.

**Decision.**
- Three sections: "Apps", then "Control groups" from the root group and "Processes" from PID 1,
  the last two with one root row each.
  See [collapsed process totals](2026-12-29-collapsed-process-totals.md) for the process rows.
- A collapsed control group shows the sum of its processes, nested groups included; an expanded
  one shows "—" (zeros at first; they read as measurements), because its processes have rows of their own. Fully expanded, the section adds
  up to the plain process list, kernel threads (in the root group) included.
- Processes inside a group are flat: parent and child may be in different groups.
- Values are summed from processes, not read from `memory.current` and the like. The kernel's
  figures also include page cache and would not match the rows below.
- Apps were hidden at first and came back as the first section the same day: the short list of
  running programs is still the quickest entry, and the other two sections cover what the app
  matching misses. An expanded app shows "—" like a control group.
- No End task or Kill on a group: for `/` or `user.slice` it would end the system or the session.

**Rejected.** Control groups nested inside app rows (branch `process-tree-totals`): it depends on
the app matching that loses processes. The cgroup reader comes from that branch.

## Several machines (groundwork only)

**Context.** One kernel has one cgroup v2 root and one PID space, so a second machine would bring
its own roots, and its PIDs and group paths would collide with the local ones.

**Decision.**
- The root control group is named after the machine (host name, `/` if unknown) instead of `/`.
  PID 1 keeps its process name, because it is a real process.
- `Readings::host` says which machine a snapshot describes. Row keys in all three sections
  include its id: `apps/h<id>/a<app>/…`, `cgroups/h<id>/…`, `processes/h<id>/p1/…`. Saved app
  keys without a host are read as local ones.
- The id is not the host name: this machine is always `local`, so renaming it does not lose the
  expanded rows saved in the settings.

**Not done.** Collecting from other machines, merging several snapshots into one tree, sending
End task to the right host, and host ids in the Services and Details keys.

**Code.** `crates/mc-magpie/src/host.rs`; `Tree::add_cgroups` in `crates/mc-core/src/table.rs`, `crates/mc-magpie/src/cgroups.rs`.

## Qualification amendments

- Processes is a forest, not just descendants of PID 1. Include missing-parent roots (in
  particular kernel threads), and promote unvisited processes after invalid links, cycles or
  depth limits. Distinct PIDs appear once in this section. App branches similarly deduplicate
  overlapping descendant trees within an app. Independent app closures may overlap (for example,
  a terminal launching another app), so Apps rows are not mutually exclusive.
- If no observed process has a valid unified cgroup membership, omit the Control groups section.
  When coverage is partial, processes whose memberships are unknown are collected in a synthetic
  "Unknown" subgroup of the machine's root. Their process metrics are retained, but their real
  group membership is not inferred.
- The default configuration expands the control-group root and PID 1; newly exposed PID 1
  is not actionable for End task or Kill, just as control group rows are not.
- GPU totals deduplicate within each branch, not across unrelated rows or sections. Shared
  clients may appear in multiple expanded rows, so summing displayed GPU values cannot
  recover the machine total.
