# PR #21 standalone port — memory and service navigation

## Objective and approved boundary

Port the qualified parts of [imakiri's PR #21](https://github.com/0FL01/win10-task-manager-on-linux/pull/21)
without importing its deferred dependency, PR #20. Base this independent implementation on current
main `f3f2f93ebca5e43e118b74781e605ab9a7e0e8e6`, not on the original PR21 author branch
`a09f2e628e0fa7f6d25d1749c3e036d2ac7218b0` or the previously qualified PR20 baseline
`995dee54a0707b9d747daf8e0e14c305c6f42e8a`. Preserve author attribution and the
[historical decision note](../decisions/2026-12-30-memory-outside-processes.md).

Retain the read-only, non-additive System rows; wire-compatible host-side optional GPU/zram sample;
coherent DRM telemetry corrections; explicit GPU allocation provenance; dedicated GPU memory default
column; verified service/group links and stable numeric largest-user navigation. Keep existing
process memory and existing app/group collapse/expand semantics. No PR20 swap-return worker,
privileged owner lookup, global cache eviction, dialog frame/palette redesign, default Swap column,
or expanded app/group dash redesign. Do not copy PR20 decisions, tests, helper packaging or commits.
Do not modify main or the original PR branch during qualification.

## Historical evidence, not the standalone acceptance receipt

The reviewed stacked candidate `f3808fb` passed [CI run 52622022882](https://github.com/0FL01/win10-task-manager-on-linux/actions/runs/52622022882)
(9/9 required jobs; publisher skipped). It contained the separately deferred PR20. Prior negative
controls showed incorrect additive memory accounting, unreliable GPU-owner inference, unsafe global
cache eviction, and GUI-namespace telemetry in Flatpak. The owned eight-child shared-mapping probe
measured summed RSS +514.16 MiB, summed actual PSS +64.93 MiB and the machine used estimate +5.51 MiB.
These observations refute additivity; the application itself uses an RSS-derived approximation,
not exact smaps PSS. A split-namespace test established that GUI proc/sys cannot substitute for host
telemetry. An unnecessary dual-gear Services mesh increased measured CPU use; the qualified stack
restored the simpler existing dense-list icon. Those experiments inform the port but do not prove
new standalone behavior, runtime parity, packaging, or CI status.

## Standalone acceptance gates (new evidence required)

1. Diff and ancestry: exact original main is the base; the deferred PR20 head/qualified commit
   and original stacked PR21 head are not ancestors. Confirm no swap-return helper, request, UI,
   packaging, translation keys or dialog redesign; original Swap column remains optional.
   Preserve explicit saved widths/order, custom column sets and their sorting.
2. Memory and GPU: assert unchanged process memory in Apps, Processes, cgroups and Details;
   independently sampled host total matches Performance's used estimate. Non-additive counters
   cannot inflate process memory or manufacture a residual. Optional zero versus absent, missing
   and malformed kernels, overflow, partial zram devices, shared-client identity, cross-region
   eviction and inconsistent DRM residency have negative controls. Physical GPU behavior is not
   inferred from virtual-lab fixtures.
3. UI: System heading survives ungrouped view, read-only rows never dispatch process actions,
   missing optional rows/host data cannot retain a stale selection. Ordinary expandable
   app/group/process display remains the main behavior. Navigation clears conflicting search
   state, resolves a stable key against current rows, and links only observed service membership.
   Preserve clean-room geometry/theme and the dense Services glyph; check both renderers.
4. Host and packaging: verify old and new protobuf replies (including optional counter absence);
   confirm matching native and isolated Flatpak host samples, no privilege acquisition or
   sandbox-local telemetry. Re-run the exact package verification matrix (Fedora 45, Arch,
   openSUSE, Debian, Ubuntu, AppImage, Flatpak and Nix), native and installed smoke tests, all
   active gettext keys and previously complete catalog coverage.
5. Qualification: exact Rust 1.96.1 fmt/Clippy/workspace and separate backend/diagnostic
   suites, fresh exact-head CI and runtime tests. Test relevant clean-room probes and measure
   performance on matched real/synthetic workloads. Do not assert physical GPU/zram, DE or
   all-system performance coverage from the virtual lab. Report any skipped tests and why.

Append the standalone commit, measurements, negative controls, limitations and verified artifact
receipts when qualification completes. A later landing must use an explicitly approved independent
commit range; merging the original stacked PR would violate this boundary.

## Port-specific negative controls and preliminary receipts

- Exact current main is the sole ancestry base. The scoped source gate rejects the qualified #20 and stacked #21 source trees, including their active catalog keys; the original main and integrated standalone source pass. The compiled negative gate rejects the actual stripped v1.2.113 qualified #20 Debian application due to its embedded swap-return action and accepts exact v1.2.110 main. The old optional read-only Swap column and existing hardware helper remain. Standalone layout 5→6 changes only the exact old default column set; custom order, width, explicit Swap, and geometry/expansion settings have roundtrip tests.
- Independent core + backend pre-integration tests: 124/124 core (115 unit + 9 existing PR19 integration), Clippy clean; backend 130/130 root and 130/130 non-root CapEff=0 (one pre-existing ignored), protobuf optional wire 1/1. Exact Rust1.96.1 DRM red/green oracle: seven failure cases and one control on main, all eight pass after port, including 1024 deterministic complete-region pairs. Physical AMD GPU/zram remains untested.
- The first integrated lint exposed two tests referencing the deferred branch's `page_harness`; share the existing main fixture harness rather than importing deferred test/UI code. New default-visible GPU memory revealed incomplete aggregates rendered as exact: one shared formatter marks partial counters with `~`, distinguishes absent/stale values from measured zero, and provides existing provenance tooltips across Processes/Details/Properties. New tests specifically cover those cases.
- GNU gettext1.0: 45 catalogs / 559 active keys, 17/17 formerly complete catalogs remain complete, all eight #20-only msgids disjoint. The standalone package negative gate covers installed native, AppImage, Nix and real Flatpak payloads; incomplete startup snapshots may legitimately omit the derived fields, but a settled sample must agree with the host IPC exactly. 64 Python CI test executions, no failures, one local RPM parser skip. Re-run every gate on the exact final commit before any promotion.
