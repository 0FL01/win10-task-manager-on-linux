# Contributing

Task Manager is a familiar Windows 10 style task manager for Linux: light on
resources, with a clean-room interface built from measurements and real system
telemetry. It uses the Mission Center statistics backend and preserves its
attribution. See the [README](README.md), [architecture and rules](AGENTS.md)
and [project goals](docs/goals/).

## Rules

- Preserve the clean-room UI, measured geometry and existing interactions. Use
  the [Win10 specification](docs/win10-spec/spec.md); do not introduce Microsoft
  assets or code. Keep Mission Center and translator attribution.
- Keep collectors, data models and the GUI separated. No blocking I/O in the UI,
  unbounded queues, unconditional repainting or new polling without evidence
  that it is needed.
- Show real measurements only. Unknown, unsupported and inaccessible are not
  zero. Preserve units, identity, availability and sampling semantics across
  collectors, packages and views. Do not infer missing hardware data.
- Prefer the smallest architectural fix that addresses the root cause. Preserve
  existing behavior, configuration and supported environments. Do not add a
  dependency, workaround or abstraction without a demonstrated need.

## Regression contract

For affected paths, prove these invariants rather than just testing the happy
path. The [PR #19 qualification](docs/goals/2026-12-29-pr19-qualification.md)
contains concrete regression cases.

| Area | Required evidence |
| --- | --- |
| Process trees and totals | Exercise multiple roots, orphans, cycles, duplicate links, deep trees and incomplete memberships. No silent omissions or duplicate PIDs within a tree; collapsed and expanded totals conserve the represented values. Deduplicate shared GPU clients by device and client identity; do not sum overlapping app or GPU rows as if they were disjoint. |
| Identity and actions | Test PID reuse, missing data and partial snapshots. Keep row identity, persistence and action targets independent of display order, expansion or promoted roots. Malformed input must not widen a kill target; PID 0/1 must not become actionable. |
| UI and localization | Exercise selection, filtering, expansion, pause/resume, live language changes and old configuration. Use actual rendered UI for layout, glyph coverage, hit targets and long labels, including non-Latin scripts. Distinguish translated placeholders from literal system names. For a rendering cache, compare the real default renderer at fractional physical origins and under scale/theme and texture-budget changes; assert both the cached path and the direct fallback. |
| Dialog input and geometry | Test pointer and synthetic keyboard/accessibility events in opening, closing and stacked modal frames; a modal must not leak process/service actions or selection to the background. Test drag, long translated buttons, 0×0/1×1 transient configure and recovery; verify footer and complete measurements are reachable. Use fixture requests, not real process kills. |
| Collection and performance | Test normal, missing and denied data sources; run diagnostic-profile paths as well as default builds. Measure the same workload before and after (CPU, memory, I/O, update cadence and latency as relevant), including large or deep inputs. Explain regressions and keep optimizations only when the evidence supports them. |
| Packaging and portability | Test affected installed artifacts on the supported distribution/runtime matrix, not just a successful source build. Check native, AppImage, Flatpak and Nix paths where affected; validate real IPC, permission boundaries, dependencies and both renderers where relevant. Report untested hardware or DE/WM combinations rather than assuming parity. |

For a bug fix, first reproduce the failure on the baseline, then show that the
same test passes on the candidate and that nearby behavior still passes. Add a
regression test to the appropriate layer. Synthetic fixtures are useful, but
do not replace real end-to-end testing when the failure involves the operating
system, compositor, devices or packaging. Keep private live fixtures out of Git.

## Verify

Use the repository's [Verify checklist](AGENTS.md#verify) and exact pinned CI
toolchain (Rust 1.96.1), including formatting, locked Clippy, workspace and
backend tests, real/synthetic app smoke tests and the idle benchmark. For
affected paths, also run the diagnostic-profile tests, localization checks and
packaging checks from [native CI](.github/workflows/native-release.yml) and
[Nix CI](.github/workflows/nix.yml). Use the existing [performance
methodology](perf/README.md) for before/after measurements.

After pushing, verify the CI results for the exact SHA and the expected
artifacts; a passing build on a different commit is not evidence.

## Preparing a pull request

1. Run every check in [Verify](#verify) on the exact commit that goes into the
   PR. Name any failed or skipped check in the PR and explain its cause; do not
   present it as passing. Resolve failures or raise the limitation for review.
2. Recheck the solution against the overall aim of the project: a familiar
   Windows 10 style task manager for Linux, light on resources, built clean-room,
   that shows only real measurements. The aim is stated in the first paragraph
   of this file, README.md ([introduction](README.md#task-manager),
   [Features](README.md#features), [Limitations](README.md#limitations)), the
   Rules section above and the objectives of the related documents in
   [docs/goals/](docs/goals/). If the change works but pulls away from it,
   rework the change or raise the question before opening the PR.
3. Include the problem, root cause, scope, baseline and candidate SHA, test
   results (including negative controls), relevant before/after measurements
   and remaining limitations. Link reproducible evidence, not just a summary
   of the code. Review the final diff for unrelated changes.
4. Preserve contributor attribution when a PR is split, rebased or ported.
   Keep the original Author for directly carried work, use truthful
   `Co-authored-by` trailers for jointly authored changes, and link the
   original commit and PR when adapting a proposal. Independently written
   fixes remain attributed to their actual authors. Verify author credits in
   the final history, provenance and release notes before landing a port.

## Translations

The local gettext catalogs in [po/](po/) are authoritative. Direct translation
PRs are welcome; retain Mission Center translator credits and do not replace
these catalogs wholesale with an upstream Weblate export.

- Edit `msgstr` / `msgstr[n]` and translator notes, not source keys, contexts,
  references or format flags. Retain the locale's language, plural and encoding
  headers. Empty and fuzzy entries fall back to English; no coverage threshold
  is required. Clear fuzzy only after review.
- Preserve literal `{}` Rust-format placeholders and their argument order;
  named, indexed or escaped braces are unsupported. Gettext allows
  grammatically valid plural forms without an explicitly rendered number.
  Preserve the meaning of units, identifiers and product names.
- Use ISO locale identifiers, e.g. `fr` or `pt_BR`; English is built in. Create
  a new catalog from `po/taskmanager.pot` with
  `msginit --no-translator --locale=xx -i po/taskmanager.pot -o po/xx.po`
  in the pinned i18n shell, add it exactly once to `po/LINGUAS` and review
  its headers and attribution.
- Use the existing `mc_core::i18n` helpers for new strings; reuse keys only when
  their meaning is identical, and keep the gettext domain `taskmanager`.
  Synchronize source-key changes (including the POT and all catalogs) and
  review the diff before committing. The sync preserves exact-key
  translations, obsolete history and credits; it does not machine-translate.

Run the pinned GNU gettext 1.0 / Python polib tools:

```sh
nix develop --no-update-lock-file .#i18n --command python3 support/i18n.py check
# Only after source-key changes:
nix develop --no-update-lock-file .#i18n --command python3 support/i18n.py sync
```

Without Nix, use GNU gettext 1.0 and Python 3 with polib. Older versions can
compile catalogs but may not support Rust extraction and format validation.
The check is read-only and validates LINGUAS. `cargo xtask pot` regenerates
only the template; use `sync` for source changes. The POT freshness gate checks
active identities, plural forms and flags, not timestamps or line numbers.
Source extraction uses the generic AppStream ITS rules, not nested developer
credits or release changelog keys. Native, Flatpak, AppImage and Nix use the
same catalogs; contributor maintenance tools are not runtime dependencies.
