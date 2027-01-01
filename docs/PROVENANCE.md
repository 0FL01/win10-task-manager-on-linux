# Provenance and preserved notices

Task Manager is based on [Mission Center](https://missioncenter.io/) and remains licensed under
GPL-3.0-or-later (`COPYING`). Its statistics backend is magpie, its application logic was ported
from Mission Center, and its translations and embedded SVGs carry that project's history.
The Mission Center Developers copyright headers and About attribution are retained.

## Task Manager contributions

[imakiri](https://github.com/imakiri) contributed the process/control-group tree
([PR #19](https://github.com/0FL01/win10-task-manager-on-linux/pull/19)).
The independent ports of their later proposals initially failed to retain the
original Git attribution; the author credit has been restored in the corrected
history. The original source and the limits of each port are recorded here:

| Proposal | Original contribution | Integrated adaptation |
| --- | --- | --- |
| [PR #21](https://github.com/0FL01/win10-task-manager-on-linux/pull/21) | [4d35f68](https://github.com/imakiri/win10-task-manager-on-linux/commit/4d35f6829a483ec84c673738d6e161290295434f): memory outside processes, GPU accounting, service/control-group links, navigation, tests and translations | [41ed676](https://github.com/0FL01/win10-task-manager-on-linux/commit/41ed6768170fe2a42bb8ca04b94468e162c9e3d5), [f4e4c94](https://github.com/0FL01/win10-task-manager-on-linux/commit/f4e4c94502033404887ecd7d2c3b8992a6178e6a); original Author and maintainer co-author on the direct ports; independently adapted telemetry, Russian translations and historical notes also credited. |
| [PR #23](https://github.com/0FL01/win10-task-manager-on-linux/pull/23) | [6c4b629](https://github.com/imakiri/win10-task-manager-on-linux/commit/6c4b6296a1e12853e20975f866241ad177edd0cf): service impact analysis, confirmation design, initial implementation and translations | [5c4ea13](https://github.com/0FL01/win10-task-manager-on-linux/commit/5c4ea13d673fd00ccb884d59b66bab4e36a73406); independently reworked guarded action protocol/confirmation, with original proposal credited and shared Russian translations co-authored. The original decision note is preserved under its original Author. |
| [PR #25](https://github.com/0FL01/win10-task-manager-on-linux/pull/25) | [b0ceedc](https://github.com/imakiri/win10-task-manager-on-linux/commit/b0ceedcc5ebf89cf2ea5f66e87441a12992a5aca): CPU glyph rasterization and texture atlas | [5c9cdfc](https://github.com/0FL01/win10-task-manager-on-linux/commit/5c9cdfcf0b32a4540adeb453dc4ae2578bbc8daf); original Author on the direct port, followed by a maintainer adaptation restricting the optimization to the expensive service-group gear. See [qualification](goals/2027-01-01-pr25-narrow-atlas.md). |
| [PR #26](https://github.com/0FL01/win10-task-manager-on-linux/pull/26) | [9f362ac](https://github.com/imakiri/win10-task-manager-on-linux/commit/9f362ac76baa63379aa16eb7d594b1e552c3946c): shared dialog frame, measurement display, memory layout and pixel-aligned drawing | All 27 original commits retained as merge ancestry, with integration fixes for modal input ownership, explicit pointer confirmations, viewport/label geometry, and the qualified lightweight Services icon/gear atlas. See [qualification](goals/2027-01-02-pr26-qualification.md). |

The [memory proposal](decisions/2026-12-30-memory-outside-processes.md) and
[service-impact proposal](decisions/2026-12-30-service-impact.md) are historical
source documents, not claims that all of the original designs shipped.
PR #20, GPU reclaim actions, privileged GPU-owner lookup, and the original
selective service confirmation were not imported. See the [#21 qualification](goals/2026-12-30-pr21-standalone.md)
and [#23 qualification](goals/2027-01-01-pr23-service-impact.md) for the final behavior.

The published v1.2.118 and v1.2.122 tags still identify the exact source of
their existing binary artifacts. The corrected history preserves the source
trees of those integration points:

| Published integration | Corrected commit | Identical tree |
| --- | --- | --- |
| [db20e75](https://github.com/0FL01/win10-task-manager-on-linux/commit/db20e758b6f9e137e5935907762e27ed32904f87) | [f3e1cc9](https://github.com/0FL01/win10-task-manager-on-linux/commit/f3e1cc9791042d96e42d476092f25c4779f7d722) | `682fed7d497f8bbf1709c24311bf39d2e5f97b76` |
| [d2c9bfe](https://github.com/0FL01/win10-task-manager-on-linux/commit/d2c9bfe05da47c5de36b61a158365d7057cb4310) | [40ad697](https://github.com/0FL01/win10-task-manager-on-linux/commit/40ad6978f068cccbf49db3b446f13cde632f1ebb) | `16c1d0c1e0a74f757ec8b3fb53e696d4212bdebd` |

No existing release artifact is relabelled as a build from a different commit.

## Mission Center sources

The original root manifest at
[`671bc544ac4f7a3149c53db6df8a453252547d0a`](https://github.com/0FL01/win10-task-manager-on-linux/blob/671bc544ac4f7a3149c53db6df8a453252547d0a/Cargo.toml)
lists these authors:

- Jan Luca <janluca.oster@proton.me>
- jojo2357
- Romeo Calota <mail@romeocalota.me>

The removed GTK application (`src/`), Blueprint templates and SVG resources (`resources/`),
GSettings schema and Meson files are available in the
[historical root tree](https://github.com/0FL01/win10-task-manager-on-linux/tree/671bc544ac4f7a3149c53db6df8a453252547d0a).
`docs/port-spec/` is frozen evidence of those sources, not a map of the active build.
The SVGs used by the egui application now live in `crates/mc-ui/assets/icons/`.
`subprojects/magpie` contains the tracked sources from
[gng upstream](https://gitlab.com/mission-center-devs/gng/-/tree/49573fffefd0c1dc9c2ebcc6a24b0619b3403725)
at `49573fffefd0c1dc9c2ebcc6a24b0619b3403725`, with local host-side GPU telemetry,
process-identity and private-library bootstrap changes. Its GPL notice and authors are retained.
The nested `platform-linux/crates/app-rummage` dependency remains a submodule at
`26b93b8c6f0de6912f0a17022f7ece76bad87612` from
[app-detection](https://gitlab.com/mission-center-devs/app-detection).

## GPU libraries

System information grouping and placeholder filtering were informed by the Mission Center fork
[mission-mge-center](https://github.com/DurkaEbanaya/mission-mge-center/blob/863dfbfb19fe0a5f6be56a4fad48196fdb8e7bd2/src/about_system_dialog.rs)
at `863dfbfb19fe0a5f6be56a4fad48196fdb8e7bd2`. The egui System page is a local implementation
using the existing Win10 metadata layout. Mission Center attribution remains intact.
CPU identification uses documented Intel CPUID 1A and AMD extended topology 80000026 layouts;
Linux sysfs hwmon/EDAC interfaces provide sensor units and counter semantics. The optional Intel
ratio reader uses Intel's model-specific-register documentation for IA32_PERF_STATUS.

The local SPD decoder implements EEPROM byte layouts described by JEDEC SPD specifications
and checked against i2c-tools `eeprom/decode-dimms` (DDR2–4) and illumos libjedec
`common/spd_ddr5.h` (DDR5). Only field offsets, units and checksum facts were used; no source
code from those implementations is included. Linux's eeprom/ee1004/spd5118 sysfs interfaces
provide the registered EEPROM reads.

The helper's version-gated Ryzen PM-table field layouts were checked against
[ryzen_monitor](https://github.com/hattedsquirrel/ryzen_monitor/tree/7529c7cfc2688d9781912c84adfc0343d83dc78c)
(`src/pm_tables.c`, Florian Huehn and contributors, GPL-3.0) and the ryzen_smu driver ABI.
AMD FID/DFSID facts were checked against AMD PPR/OSRR and
[zenmonitor](https://github.com/ocerman/zenmonitor/tree/fa17e94b30611513c7b863422a1215fcea74f369).
Intel scheduler gear bits follow Intel's 12th-generation datasheet volume 2,
SC_GS_CFG (E088); fixed BCLK_FREQ fields follow Core Ultra 200S/200HX register layouts.
Linux igen6_edac and HSMP UAPI confirm MCHBAR masks/DIMM occupancy and the read-only HSMP ABI.
CoreFreq was consulted for register facts; its source code is not included. The adapters are
local implementations with fixed reads and explicit unsupported-model handling.

NVTOP is built into magpie from revision `3d4a953da02bc18886734613bb9f60ff80669de7`;
the archive checksum and existing patches remain in `platform-linux/3rdparty/nvtop/`.
The new Rust collector reads formal DRM fdinfo counters and dynamically calls the installed
NVIDIA driver's NVML interface. No NVIDIA library or SDK is redistributed.

Packaged open libraries live in `lib/taskmanager/gpu`, separate from the UI's graphics-driver
lookup. Their generated `manifest.json` records actual source/package versions, architecture,
SONAMEs, checksums, symbol versions and preserved notices. Flatpak uses separate glibc/musl
bundles and checksum-pinned libdrm/eudev source notices; native builds use matching builder
package notices or explicitly supplied matching-source notices. These binaries are build
artifacts, not repository source assets.

## Logitech battery protocol

`subprojects/magpie/platform-linux/src/battery/hidpp.rs` is a local Rust implementation of
the Bolt receiver registers and HID++ 2.0 Unified Battery wire formats. The receiver IDs,
interface, register selectors, field offsets and request/response framing were checked against
[Solaar 1.1.20](https://github.com/pwr-Solaar/Solaar/tree/b2afd88129533997eb3112fe9b8e75e6d9e2b1b4),
particularly `lib/logitech_receiver/{base_usb,base,receiver,hidpp10,hidpp20}.py` and their
constants. Solaar is GPL-2.0-or-later, copyright Daniel Pavel and Solaar Contributors. Its
Python implementation and receiver/device lifecycle were not copied or translated; only
protocol facts were used. Solaar is not a runtime dependency.

The Unified Battery capability bits and its feature-specific charging status values were
also checked against [OpenLogi's protocol documentation](https://openlogi.org/hidpp/features/x1004-unified-battery).
Linux's hidraw API and HID++ driver were consulted for queue/serial behavior only; no
GPL-2.0-only kernel implementation is included. Existing Mission Center notices remain intact.

## Local graph core

`crates/mc-graph-core/` carries the GUI-free `core/` portion of
[Mission Center graph-widget](https://gitlab.com/mission-center-devs/graph-widget), based on
[`8aadf1cd9df0dbaa75a909ca9e3af43d4aac47dc`](https://gitlab.com/mission-center-devs/graph-widget/-/tree/8aadf1cd9df0dbaa75a909ca9e3af43d4aac47dc/core).
It retains GPL-3.0-or-later and Mission Center Developers headers. Local dynamic-dataset fixes
are preserved: dataset groups grow to accept additional series and retain series for which an
update supplies no point. The core has no GUI dependencies; `crates/mc-graph/` supplies egui
rendering. The graph-widget GTK renderer and its submodule are no longer part of the active tree.

## Silver: original historical notice

The removed `rust-gui-silver-bullet/` experiment served as a reference during the GUI port.
The following is the entire original `LICENSES.md`, preserved verbatim. Its paths, fonts and
licensing statements describe that historical experiment, not the contents or license of the
current Task Manager application. Current bundled Open Sans notices are in
`crates/mc-ui/assets/fonts/OFL.txt`.

```markdown
# License / provenance

- Исходный код **Silver** и оригинальный геометрический SVG в `workspace/assets/icons/spark.svg`: предоставлены по `MIT OR Apache-2.0` (пользователь может выбрать одну лицензию). Это новая реализация; большие участки WordCraft и PhotoCraft не скопированы.
- WordCraft: лицензии MIT OR Apache-2.0 согласно репозиторию; исследованы чтением исходников. Исходники, логотип, фотографии и исходные assets **не включены**.
- PhotoCraft: лицензии MIT OR Apache-2.0 согласно репозиторию; исследованы чтением исходников. Его shaders/assets **не включены**.
- egui/eframe/egui-wgpu: MIT OR Apache-2.0 (проверить конкретные лицензионные условия используемых версий при распространении сборки).
- Inter: SIL Open Font License 1.1; JetBrains Mono: SIL Open Font License 1.1. **Бинарные шрифты не включены**. `typography.rs` использует локально установленные версии, если они имеются, затем egui fallback.
- SVG иконки собственного дизайна, 20×20 Painter-геометрия также оригинальная.
- В каталоге нет фирменных логотипов WordCraft/PhotoCraft и нет растровых скриншотов, взятых из чужих приложений.

При распространении compiled app сохраняй license notices реально собранных транзитивных Rust crates и native libraries. Это не заявление об отсутствии системных зависимостей.
```
