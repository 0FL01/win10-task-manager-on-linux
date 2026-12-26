# Localization qualification (P4)

Baseline: fdffdb70292507751e01afba4c6b6bc11ac972a3 (v1.2.89).
This is a test procedure/evidence note; it does not assert that a newly
packaged application passed tests that have not actually run.

## MO package contract

support/ci/verify-locales.py checks the installed domain in an actual
package against the source PO catalog independently compiled by msgfmt.
It compares the complete parsed translation map (including contexts and
plural indices), locale/charset/plural rule metadata and GNUTranslations
lookup behavior. MO byte offsets, byte order, hash tables, and timestamps
are not ABI. Fuzzy/untranslated entries excluded by normal msgfmt must also
be absent from the installed translations. A missing catalog is an error
even if the remaining catalogs are correct.

Example, with the candidate checkout's matching source catalogs and pinned
GNU gettext 1.0 available:

    python3 support/ci/verify-locales.py /path/to/installed/share/locale

Or compile an independent reference tree once and pass it to an isolated
artifact verifier without a compiler:

    cargo xtask mo /absolute/independent/reference
    python3 support/ci/verify-locales.py /actual/package/share/locale --expected-root /absolute/independent/reference

The reference must be the same candidate source revision, not a copy of the
tested package. Never compare an installation to itself.

Check all 45 catalogs in:

- Native RPM/DEB/Arch archive or installed stage at usr/share/locale.
- Extracted AppImage at squashfs-root/share/locale; smoke the AppRun entry,
  which must select the relocated directory instead of host translations.
- Flatpak final exported app's files/share/locale; also check the installed
  runtime-visible path with its actual language settings. If a deliberately
  filtered install exposes only a subset, require the intended locales
  explicitly (e.g. --subset --require de --require zh_TW); do not mislabel
  a missing catalog in the unfiltered bundle as a filtered-install success.
- Nix output's share/locale; smoke the installed/profile UI, not the source
  directory alone.

The existing CI jobs call the verifier against installed native packages,
extracted AppImages and installed Nix profiles using the gettext compiler
available in their disposable verification environments. The Flatpak job
checks the copied app payload, imports the actual finished bundle into a
fresh temporary OSTree repository, then checks out only its locale subtree
for strict full-catalog verification. No extra release job or artifact
is added. The optional local Flatpak smoke also checks the installed
app location before runtime testing; normal bundles have no split locale
extension, so this check is strict. Manual subset verification is reserved
for deliberately filtered installations with explicit required locales.

Run the existing native/AppImage/Flatpak/Nix smoke checks on the final
packages. A compiler comparison cannot prove that the UI found the MO.
Use actual GUI locale selection/lookup below. Keep all unexercised package
variants explicit; a native pass is not an AppImage/Flatpak pass.

### Measured before translation quality wave

Independent PO merge output was compiled with GNU gettext 0.23.1 and compared
semantically to GNU gettext 1.0 output:
45/45 locale files passed, 8,003 non-header translation entries/forms
(7,652 singular, 351 plural forms; contextual baseline untranslated).
GNU gettext 1.0 vs 1.0 also passed 45/45. Both were independent scratch
compiles, not final release-package claims. Only baseline default-header
warnings in ia/lt/th appeared.

Unit/negative controls exercise byte-order differences, wrong translated
text, context and plural differences, mismatched plural metadata, missing
or unexpected catalog, filtered install missing a required locale, malformed
MO and LINGUAS inconsistency.

CI integration additionally checked the **actual v1.2.89 Debian release
artifact** against independently compiled PO files from its exact tag commit:
45/45 catalogs, 7,917 singular and 351 plural forms, no contextual entries.
The same released binary payload compared against the new candidate source
was correctly rejected as stale (cs: 10 unexpected entries). A small
synthetic Flatpak carrying the candidate's real 45 MO files exercised the
actual Flatpak 1.16.6 / OSTree 2025.2 build-bundle, fresh import and locale
subtree checkout commands; all 45 passed the independent GNU gettext 0.23.1
semantic check. That was a bundle transport/verification test, not a build
or runtime qualification of the final application Flatpak.

## Matched steady-state performance

Use the repository's existing private-session xtask bench-idle, not
the language switching test as a steady-state measurement.

Build baseline and candidate with the same Rust 1.96.1 locked release profile
and features. Freeze each UI and matching daemon in separate bundles before
building the next. Use one compiled xtask snapshot (the P4 patch exposes
p50 from the already-emitted stats). Both UIs receive the identical MO
tree and hardware database; no changed translation bytes confound the
steady-state hot-path comparison. Do not select the baseline English UI
and compare it to a new CJK-rendering workload.

    python3 support/compare-i18n-idle.py \
      --xtask /immutable/xtask \
      --baseline /immutable/before/bin/taskmanager \
      --candidate /immutable/after/bin/taskmanager \
      --locale-root /immutable/common/share/locale \
      --hwdb /immutable/common/share/missioncenter/hw.db \
      --locale C.UTF-8 --locale de_DE.UTF-8 \
      --blocks 2 --warmup 8 --seconds 40 --out target/i18n-abba

The script runs ABBA blocks, one sample per existing benchmark invocation,
both Glow/WGPU, live Performance/CPU and 1000 synthetic processes. The
optional static-fan Cooling scenario is separately selectable. Every
sample must report 1/1 valid, both renderers, and measured CPU, PSS/RSS,
frame/readings and p50/p95. Live daemon identity/CPU must be available;
unavailable VRAM remains null. Reports, manifest of UI/backend/xtask/fixture
hashes, individual samples and matched medians/ranges are saved. There is
no claim of identical live telemetry across runs; synthetic workload is
controlled, and ABBA mitigates drift in the live test.

- Compare UI CPU (% of one core), UI pass p50/p95 (ms), frames/reading, UI
  and daemon final RSS/PSS and **maximum sampled** RSS/PSS. These are not
  peak heap allocations or physical frame presentation latency.
- Report absolute changes and medians/ranges in addition to relative
  percentages; do not divide by zero. No discarded failure may improve a
  median. If effects overlap drift/noise, label them inconclusive; repeat
  with longer windows / more blocks if needed.
- A repeatable material regression is grounds to inspect allocation and
  CPU profiles before promotion. CPU, allocation, and heap profiling are
  separate opt-in diagnostic runs, with the same release optimization and
  synthetic workload under the private session boundary; use heaptrack
  (when installed) on the real UI executable, not the entire benchmark or
  compositor. Compare equal phase lengths, report allocation counts and
  bytes by stack; never compare profiler-instrumented timing directly with
  quiet runs. If heaptrack is unavailable, state that rather than label
  PSS as allocations.
- A translated script requiring additional font glyphs can have a bounded
  first-switch cost; compare the same script/locale in the steady-state
  test, and measure repeated switching separately. Do not hide CJK/RTL
  layout issues or resource growth in the aggregate median.

## Actual switch latency and UI smoke

The real UI dialog is Options -> Language, single click selects
asynchronously, and the modal remains open. Its text labels have stable
identifiers; coordinate calibration is intentionally external (no runtime
test API or invisible bypass). Use a synthetic 300-process workload or
--memory-preview and test in both renderers. The opt-in
support/measure-i18n-switch.py driver creates a private HOME/XDG boundary,
starts a private session bus, then Xvfb, and uses xdotool and Pillow with XCB
support. Only the owned synthetic app is shown; no desktop or user process
data are captured. X11 is measured, not native Wayland. The existing nested
KWin benchmark remains the native Wayland steady-state path.

1. Choose two languages with real translated static labels (e.g. en/de).
   Make a JSON plan for the actual candidate, with locale codes/settings
   and independent initial cold-start references. First run --reference-only
   to inspect actual synthetic screenshots and calibrate window-relative
   coordinates. Add each locale's prepare_clicks/prepare_steps to navigate
   to the same page, open the same modal, and optionally pause. (Step
   actions are click coordinates, key ctrl+a/BackSpace/Escape/Home/End,
   or type a short ASCII query.) The modal remains open between selections.
2. Select two or more static label ROIs that visibly change in the expected
   language. Include an independent underlying-page label, not only the
   language list, and a modal label. Confirm references against the expected
   translated strings by inspection; never include changing graph numbers,
   cursor/hover, or highlighted list row in a static ROI. Compare both
   references and choose positions where geometry is stable. If the language
   list uses search, use the same search/layout when capturing each matching
   reference. Never manufacture expected PNGs from the actual switch.
3. Populate the cyclic transitions en->de->en; preparation actions navigate
   without selecting a locale. Last click is the actual row selection.
   A skeleton plan (replace deliberately missing coordinates and ROIs using
   actual captures; this is not a runnable coordinate fixture):

       {
         "start": "en",
         "locales": {
           "en": {"lang": "C.UTF-8", "config_id": "en", "prepare_clicks": []},
           "de": {"lang": "de_DE.UTF-8", "config_id": "de", "prepare_clicks": []}
         },
         "rois": [],
         "transitions": [
           {"from":"en","to":"de","clicks":[]},
           {"from":"de","to":"en","clicks":[]}
         ]
       }

4. Run repeated actual clicks:

       python3 support/measure-i18n-switch.py \
         --app /immutable/candidate/bin/taskmanager \
         --locale-root /actual/package/share/locale \
         --plan /absolute/calibrated-plan.json \
         --renderer glow --repeats 10 --out target/i18n-switch-glow

   Repeat WGPU, and repeat paused/no-new-sample state separately. The script
   requires >=2 distinct independent reference regions, all selected ROIs
   matching target and a second matching check 300 ms later. It retains
   synthetic before/after screenshots, submit-to-input-return and first
   matching screenshot times, optional last nonmatching observation, and
   sampled UI PSS/RSS when the launcher is the real UI ELF. First matching
   screenshot is observed visible completion including input dispatch and
   polling/capture delay, not exact compositor/scanout time. The chosen ROIs
   qualify those labels, not unseen views or the whole catalog. Optionally add
   close_steps (dismiss modal, then actual CSD close button) to require exit 0
   and the real frames/passes/readings_applied stats file; those counters
   cover the complete switch run, not a per-click telemetry delta.
5. For an explicit language persistence test, add --persist and keep modal
   opening coordinates language-independent. The test only writes under
   private config, waits for the selected canonical language to be saved
   and then restarts with a different locale environment to check that the
   chosen language still wins. It must not be used with --memory-preview,
   which intentionally bypasses configuration.

A real app image comparison cannot prove that no hidden graph sample was
appended. Runtime tests must also check graph history bitwise, same selected
page/device/process identity (PID plus start ticks), search/paused/filter
state, reading counter unchanged across paused switches, no fake graph
sample, cached summaries retranslated, and stale request rejected. Include
no-data startup and repeated switches. No continuously repainting loop,
catalog parsing on the GUI thread or growing cache is an acceptable shortcut.
When available, use sample counts or diagnostics on the same paused fixture
before/after; do not infer graph history from screenshots or CPU.

For package-specific real launch smoke, use the actual package entry and
private environment (no installed host locale fallback). The switch runner
accepts a direct executable; wrapper processes are not eligible for UI
memory claims unless the actual UI ELF is the launcher. Keep separate
report rows for the package paths and clearly identify untested variants.

### Harness activation control (not an application benchmark)

The screenshot runner was exercised on an independent two-label Tk control
in a disposable Xvfb container with real xdotool clicks, two consecutive
en/de/en cycles, and a private persisted-config restart with German LANG.
The deliberately mixed frame (only the first label switched) was rejected
with a failed-frame screenshot and nonzero exit rather than counted as
success. The initial prototype inherited a 100 ms xdotool click delay; it
was removed and the real control repeated. Input-dispatch overhead then
ranged 3.82–8.09 ms; first matching screenshot 14.67–37.48 ms over the four
toy transitions. Those numbers describe the measurement harness and
scheduler overhead only, **not Task Manager language switch latency**.

The optional control fixture is in support/ci/tests/fixtures/i18n-switch/.
To reproduce in an environment with Xvfb, xdotool, dbus-run-session, xauth,
Python tkinter and Pillow XCB:

    d=$(mktemp -d)
    mkdir -p "$d/locale/de/LC_MESSAGES"
    touch "$d/locale/de/LC_MESSAGES/taskmanager.mo"
    python3 support/measure-i18n-switch.py \
      --app support/ci/tests/fixtures/i18n-switch/toy.py \
      --locale-root "$d/locale" \
      --plan support/ci/tests/fixtures/i18n-switch/plan.json \
      --out "$d/good" --repeats 2 --persist
    TM_TOY_MIXED=1 python3 support/measure-i18n-switch.py \
      --app support/ci/tests/fixtures/i18n-switch/toy.py \
      --locale-root "$d/locale" \
      --plan support/ci/tests/fixtures/i18n-switch/plan.json \
      --out "$d/mixed" --repeats 1 --timeout 2

The latter invocation must exit nonzero. Its empty placeholder MO is only
used by the toy, which intentionally does not implement gettext; never use
it for actual application qualification.
