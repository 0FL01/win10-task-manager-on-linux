# Collapsed process rows show the branch total (2026-12-29)

**Problem.** App rows summed all their processes, but process rows showed only their own usage.
Opening an app at 80% could reveal three collapsed processes at 1% each, with nothing to say
which of them held the rest.

**Decision.**
- A collapsed process row shows itself plus all descendants; an expanded one shows only itself.
  Leaves show their own values. Fully expanded, the section reads like `top` with structure.
- App rows follow the same rule since the Apps section came back the same day: total when
  collapsed, "—" when expanded, because an app itself is not a process (zeros at first; they
  read as measurements).
- Siblings are always sorted by the branch total, so a row stays in place when it is expanded.
- Search has no expanders: a matching process shows its total when no descendant matched,
  otherwise only itself.
- The process details dialog keeps showing the process alone.

**Rejected.**
- Sorting by the shown value: an expanded 80% row would drop to its own 1% and move away from
  the cursor together with its children.
- Always showing the total in process rows (branch `process-tree-totals`): with everything
  expanded the same usage is repeated on every level.
- Summing GPU rows: clients shared by several processes would be counted twice, so a branch
  aggregates its set of PIDs again (`Tree::apply_branch_gpu`).

**Code.** `Node::own`, `Node::branch`, `Node::shown_usage` in `crates/mc-core/src/table.rs`; the
look is specified in `docs/win10-spec/spec.md`, "Processes tab".

## Qualification amendments

A branch total covers the actual represented subtree. Every observed process must be represented
exactly once in the Processes forest, even when parent links are missing, invalid or exceed the
depth limit. An app includes each process in its descendant closure once, even if the app matches
both an ancestor and a deeper descendant. App closures can overlap across distinct app mappings, as before;
there is no exclusive process ownership assignment between apps.

GPU aggregation deduplicates unique clients within the branch's PIDs; that guarantee does not
make sibling rows additive when they share a DRM client. Different sections may also describe
the same processes. Their displayed values are not mutually exclusive machine-wide totals.
