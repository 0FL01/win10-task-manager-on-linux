<img align="left" src="data/icons/hicolor/64x64/apps/io.github.taskmanager.TaskManager.png" alt="Task Manager icon" width="64"/>

# Task Manager

See your processes, performance, process details and services in a familiar tabbed task manager.

Task Manager is based on [Mission Center](https://missioncenter.io/): it uses the Mission Center statistics
backend (magpie, shipped as `missioncenter-magpie`) and code from the Mission Center project by the Mission Center
Developers. The user interface is written from scratch with egui; see [Based on Mission Center](#based-on-mission-center).

## Screenshots

The familiar layout, in light and dark. Click a screenshot to view it at full size.

| Light theme | Dark theme |
| :---: | :---: |
| **Performance**<br>[![Performance tab with per-thread CPU graphs in the light theme](docs/screenshots/performance-light.png)](docs/screenshots/performance-light.png) | **Performance**<br>[![Performance tab with per-thread CPU graphs in the dark theme](docs/screenshots/performance-dark.png)](docs/screenshots/performance-dark.png) |
| **Processes**<br>[![Processes tab with per-process resource usage in the light theme](docs/screenshots/processes-light.png)](docs/screenshots/processes-light.png) | **Processes**<br>[![Processes tab with per-process resource usage in the dark theme](docs/screenshots/processes-dark.png)](docs/screenshots/processes-dark.png) |

Captured from the actual egui interface using synthetic demo data, not live system readings.
Choose your theme in **View → Theme → Light / Dark / System**.

## Features

* Monitor overall or per-thread CPU usage
* See system process, thread, and handle count, uptime, clock speed (base and current), cache sizes
* Monitor RAM and Swap usage
* See a breakdown how the memory is being used by the system
* Monitor Disk utilization and transfer rates
* Monitor network utilization and transfer speeds
* See network interface information such as network card name, connection type (Wi-Fi or Ethernet), wireless speeds and
  frequency, hardware address, IP address
* Monitor overall GPU usage, video encoder and decoder usage, memory usage and power consumption, powered by the popular
  NVTOP project
* See a breakdown of resource usage by app, process tree and control group (native cgroup v2),
  with collapsed rows showing branch totals.
* Inspect independently reported memory counters in Processes → System (non-additive), and navigate
  between verified service control groups and Services.
* Stop and Restart service actions ask for confirmation, with advisory systemd dependency information where available.
* Familiar interface in the style of the Windows 10 Task Manager (Processes, Performance, Details and Services tabs),
  re-created clean-room from measurements; compact "Fewer details" view for simple monitoring
* Optional search in Processes and Services: press Ctrl+F or choose View → Search, then Esc to
  close it. The search bar stays hidden by default.
* Use hardware accelerated rendering for all the graphs in an effort to reduce CPU and overall resource usage
* Pure-Rust user interface ([egui](https://github.com/emilk/egui)/eframe); repaints only when new data arrives
* Written in Rust
* Light, Dark and System themes in View → Theme, preserving the Win10 layout
* Live language switching in Options → Language, with System default and English fallback; the current
  view and metric history are preserved and the choice is saved without restarting.
* Performance → System groups software, motherboard, BIOS and hardware information
* Click metadata values to copy the full value, with a brief highlight
* Hardware-reported core types, supported voltage sensors, EDAC memory counters and SSD remaining endurance
* DIMM/SO-DIMM slot diagrams, module metadata and on-demand SPD JEDEC timings (DDR2–DDR5)

## Limitations

Please note there is ongoing work to overcome all of these.

* Per-process network usage counts TCP traffic of your own processes only (kernel socket
  statistics, no privileges): UDP such as QUIC and other users' processes are not visible.
* Intel GPU monitoring is only supported for Broadwell and later GPUs; and does not support VRAM, power, or temperature
  monitoring.
* When using Linux Mint/Cinnamon, launched applications may not show up in the "Applications" section. (Upstream
  issue: https://github.com/linuxmint/cinnamon/issues/12015)

Task Manager draws its own widgets and window decorations. View → Theme chooses Light, Dark or
System (follows desktop light/dark changes); desktop stylesheets do not change its Win10 geometry.
Translations use installed fonts; some scripts may require additional fonts. Existing partial catalogs
fall back to English; full right-to-left and complex-script shaping are not qualified.

Hardware telemetry availability depends on the processor, board, driver and permissions, rather
than just the device's release year. See [hardware monitoring](docs/hardware-monitoring.md).

## Installing

Native packages are published in [GitHub Releases](https://github.com/0FL01/win10-task-manager-on-linux/releases)
for Fedora 45 (`.rpm`), openSUSE Tumbleweed (`.rpm`), Arch Linux (`.pkg.tar.zst`), Debian 13 (`.deb`)
and Ubuntu 26.04 (`.deb`, x86_64). Builds run on every branch push. Successful `main` builds are
released automatically when release inputs differ from the latest published release: Rust sources,
Cargo manifests and lockfiles, the pinned app-rummage revision, or the package targets, runtime
and asset collection inputs. Documentation-only changes do not trigger a new release on their own.
Older workflow runs do not release after a newer version has been published.
The application patch version increases for each workflow run, so gaps are expected when
other branches, failed runs or unchanged release inputs consume version numbers. The packages replace/conflict with older
Mission Center package names where they install the same `missioncenter-magpie` daemon.

For local Fedora development, `cargo xtask rpm` still builds an RPM using the current workspace version.

Settings live in `~/.config/taskmanager/config.toml`; settings of earlier builds
(`~/.config/missioncenter/config.toml`) are copied on the first start.

### Nix (x86_64 Linux)

The repository provides a Nix flake for native Task Manager and its Magpie backend.
With Nix 2.27 or newer and the `nix-command` and `flakes` features enabled:

```bash
nix run github:0FL01/win10-task-manager-on-linux
nix profile install github:0FL01/win10-task-manager-on-linux
```

The first command launches the application; the second installs it in your profile
(`nix profile add` is the newer spelling). Append `/<tag-or-commit>` to pin a
specific revision. The explicit `git+https` flake URL with `submodules=1` also
works. `flake.lock` pins the Nix toolchain, native dependencies and the exact
app-rummage source (the same revision as the Git submodule); the two Cargo.lock
files and checked NVTOP archive pin the other source dependencies. The `github:`
archive does not include Git submodules; the flake fetches the locked source
independently, and CI checks that the pin matches the native Git submodule.
The flake builds from source rather than downloading a GitHub Release binary.
Its source version is the workspace version plus a Git revision, independent of
the patch number assigned to the native release workflow. Normal Nix binary
substitution is used for dependencies; the application may compile on first use.

The GUI and Magpie run as your user, outside a Flatpak-style runtime sandbox.
Real telemetry still depends on host permissions and drivers. On NixOS enable the
normal graphics configuration; on non-NixOS the host graphics driver may need
separate Nix-specific integration (e.g. nixGL). The optional privileged hardware
helper and permanent systemd/polkit service are not qualified for the Nix layout;
do not use the GUI installer for these on NixOS. That integration is covered
separately by the existing distro-native packages. No host configuration is
changed by the flake.

From a recursive checkout, `nix flake check` and `nix build .#taskmanager` validate
the locked package. `nix develop .#smoke --command bash support/ci/verify-nix.sh result`
exercises the installed result and both software renderers. The optional
`nix build .#nixos-smoke` test boots an isolated NixOS VM; it does not qualify
physical GPUs or privileged services.

## Building and running

### Building - Native

**Requirements:**

| Dependency                | Comment                                         | Minimum Version |
|---------------------------|-------------------------------------------------|----------------:|
| Rust                      |                                                 |            1.92 |
| CMake                     | builds the bundled NNG library                  |            3.15 |
| C/C++ compiler, pkg-config, patch | native backend libraries and upstream patches |          N/A |
| Python3                   | generates the hardware database for magpie      |            3.10 |
| gettext                   | `msgfmt`, compiles translations                 |             N/A |
| DRM development libraries | magpie                                          |             N/A |
| GBM development libraries | magpie                                          |             N/A |
| udev development libraries| magpie                                          |             N/A |
| patchelf, readelf          | builder-only private GPU library staging        |             N/A |
| Vulkan or OpenGL driver   | run time only (wgpu or glow renderer)           |             N/A |

No UI toolkit development packages are needed: the interface is written with egui and talks to Wayland/X11 directly.

**Build instructions**

```bash
git clone --recurse-submodules https://github.com/0FL01/win10-task-manager-on-linux.git
cd win10-task-manager-on-linux

# On Ubuntu 26.04 all dependencies, except for the Rust toolchain, can be installed with:
sudo apt install build-essential cmake curl desktop-file-utils gettext git libdbus-1-dev libdrm-dev libgbm-dev libudev-dev pkg-config python3 patchelf binutils

# Fedora alternative:
# sudo dnf install gcc gcc-c++ cmake curl desktop-file-utils gettext git libdrm-devel mesa-libgbm-devel systemd-devel pkgconf-pkg-config python3 patch patchelf binutils

cargo build --release -p taskmanager-app
```

To run the application from the source tree (builds the magpie daemon and the translations on first use):

```bash
cargo xtask run-dev
```

`run-dev` uses the host's installed GPU libraries; it does not redistribute them or require
`patchelf` or extra library license-notice files. `cargo xtask install`, `rpm` and `magpie`
build the relocatable private bundle and require the packaging tools and matching notices.

Native startup begins live collection inside the native app creator, after renderer initialization.
CPU, memory and processes appear before slower disk/GPU discovery; missing-yet devices do not reset
the saved Performance selection. Three short startup follow-ups then restore the configured refresh
interval. Rate counters still require successive measurements. Startup measurements and their
limitations are documented in [perf/README.md](perf/README.md#native-startup-2026-10-17).

Useful flags of the `taskmanager` binary:

* `--renderer wgpu|glow` — select the renderer; glow (OpenGL) is the default, both are compiled in by default builds
  (`cargo build -p taskmanager-app --no-default-features --features glow,production-logging` produces an OpenGL-only build)
* `--synthetic N` — run on generated data with `N` processes, without the daemon
* `--perf-overlay` (or F12) — show frame and UI pass timings

Environment variables: `MC_LOCALEDIR` (translations directory), `MC_MAGPIE_HW_DB` (hardware database of the daemon),
`RUST_LOG` (logging). On glibc both processes limit malloc to two arenas unless `MALLOC_ARENA_MAX` (or the
`glibc.malloc.arena_max` tunable) is set. In diagnostic builds,
`RUST_LOG=warn,TaskManager::Memory=debug,magpie::footprint=debug` logs resident memory and malloc state
around each periodic heap trim (at most every 10 s) of the UI and the daemon.

Production release builds compile logging down to WARN/ERROR; DEBUG/TRACE cannot be enabled
with `RUST_LOG`, and the aggregate profiler is compiled out. Local profiling requires the
separate `cargo +1.96.1 xtask diagnostic` build (see [perf/README.md](perf/README.md)).
Release builds with custom `--no-default-features` must select `production-logging`, unless
they explicitly select the mutually exclusive `diagnostic-profile` mode.

### Always on top

On native KDE Plasma 6 Wayland (source builds, native packages and AppImage),
Options → Always on top uses KWin's scripting API to change only this instance's window.
No separately installed script or utility is required. The check mark and saved preference
change after KWin confirms the requested state; forced KWin window rules may reject it.
The last confirmed state is shown, without continuously tracking changes made in KWin's
own window menu. Pending operations and failures have explanatory tooltips.

Other Wayland desktops and Flatpak/Snap Wayland launches currently show the option as
unavailable. The existing window-level request is unchanged on X11 and other platforms.

### Launch shortcuts and extended hardware monitoring

On native KDE, Options → Keyboard Shortcuts configures Ctrl+Shift+Esc and optional
Ctrl+Alt+Delete. KDE launches the application even when it is closed; a subsequent launch
restores the existing instance. Assignments persist in KDE across login/reboot. Conflicts are
reported in the option's tooltip without replacing another application's shortcut. On other
desktops, assign `taskmanager` in the desktop's keyboard settings.

Options → Extended hardware monitoring starts an embedded temporary helper after polkit
authorization, without terminal commands or manual installation. It exits and removes its socket
when Task Manager closes. Options → Install hardware monitoring service… instead installs and
authorizes a permanent systemd service from the GUI, for persistent access across restarts.
Disabling monitoring revokes a permanent grant or ends the temporary helper. Startup and background
sampling never ask for a password. The GUI and magpie stay unprivileged.
Available sources and installation details are in [hardware monitoring](docs/hardware-monitoring.md).

### Peripheral batteries

Performance's Batteries page combines UPower with readable batteries from
`/sys/class/power_supply`, even when UPower is running but omits a device. Sysfs-only
devices are refreshed each battery cycle, deduplicated by native path and removed when
disconnected or unreadable. Real `0%` is preserved; missing or invalid percentages are
not invented. This path needs neither root nor hidraw permissions, but requires the
kernel driver to expose a battery; it does not query arbitrary Bluetooth devices via BlueZ.

In addition,
host-side magpie reads Logitech mice paired with a Logi Bolt receiver (`046d:c548`, interface
`02`) when they support HID++ Unified Battery (`0x1004`) with an exact percentage. This covers
MX Master 3S without a running or installed Solaar. Other receiver families and proprietary
protocols are not implemented; their batteries may still be available through UPower.

The additional collector sends only getters, checks approximately every 30 seconds and uses
the existing snapshot/cache flow. A completed failed/offline read removes the mouse rather
than reporting `0%` or keeping that failed measurement indefinitely. Sleep can make a mouse
temporarily unavailable. A real zero remains `0%`; coarse levels are not converted into a
fabricated percentage. Only available charging state is shown, not estimated Wh or power.

Both GUI and magpie run as your ordinary user. HID++ getters require **read and write** access
to the receiver's host `/dev/hidraw*` endpoint to send requests. Solaar's installed udev rule
may already provide this. Check `upower --enumerate`, the receiver's sysfs interface, and
`getfacl /dev/hidrawN` (the number is not fixed) when a battery is missing. The privileged
hardware-monitoring helper is unrelated and cannot grant this access.

On a system without a suitable ACL, an administrator can optionally create
`/etc/udev/rules.d/70-taskmanager-bolt-battery.rules` on the **host**:

```udev
ACTION!="remove", SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", ATTRS{idProduct}=="c548", IMPORT{builtin}="usb_id"
ACTION!="remove", SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", ATTRS{idProduct}=="c548", ENV{ID_USB_INTERFACE_NUM}=="02", TAG+="uaccess"
```

Reload host udev rules and reconnect the receiver after installing a rule. `uaccess` grants
the active local seat user access; an SSH/headless session alone is insufficient. This ACL
permits **arbitrary raw read/write** on that receiver endpoint, including potentially changing
commands for paired devices; it is not limited to battery getters. The application does not
install/activate the rule, loosen existing policies, access `uinput`, or need `sudo` at runtime.
Do not use `chmod 666` or run the GUI as root. For AppImage/Flatpak the same host ACL applies:
collection remains in host magpie, not the sandbox. This does not repair existing packaging
limitations or guarantee that a particular Flatpak build is functional.

### GPU monitoring

Processes includes GPU, dedicated GPU memory and GPU engine by default. The header menu also
exposes total and shared GPU memory; Details offers the four GPU columns through its header menu.
Process Memory retains the existing estimated resident-memory metric. The read-only System section
shows the machine's used-memory estimate and separately reported process-memory sum, kernel allocations,
zram allocator memory and GPU RAM counters where the host kernel reports them. These rows are
non-additive: shared mappings, reclaimable file pages and GPU counters may overlap. Missing optional
counters are not treated as zero. Collection uses the host daemon's memory sample, including Flatpak;
it does not request additional privileges or evict caches.
Performance shows each adapter with selectable engine graphs, separate memory graphs,
available sensors/driver metadata, copy and graph summary (Ctrl+M or double-click).

DRM fdinfo counters are collected inside the host-side magpie backend; NVIDIA uses the installed
driver's NVML library, not `nvidia-smi`. No GPU monitoring utility or extra monitoring-library
package is required on the runtime host. Open libraries and notices are staged privately by
`cargo xtask install`; the OS runtime and matching graphics driver are still required.
Missing permissions, unsupported counters, warmup and stale samples show `—` with a reason.
Partial GPU-memory values in process views are marked `~`; tooltips describe coverage and
combined-memory allocation provenance. NVIDIA does not expose a complete per-process 3D/Compute/Copy
breakdown or portable shared-memory counter, so these are not fabricated.

Native builders must provide the actual libdrm/libdrm_amdgpu/libudev dependency closure and
matching license notices. If a distribution omits notices (for example Fedora's libdrm package),
set builder-only `MC_GPU_LICENSES` to a JSON map of SONAMEs to matching-source notice paths;
the bundle fails instead of silently omitting licenses. `MC_GPU_SYSROOT`, `MC_GPU_LIB_ROOTS`,
`MC_GPU_METADATA` and `PATCHELF` select controlled builder inputs, not runtime GPU utilities.

To install the app (binaries, daemon, translations, desktop entry, icons):

```bash
cargo xtask install --prefix /usr/local        # add `--destdir DIR` for staged installs
```

And run the app from your launcher or from the command-line:

```bash
taskmanager
```

### Building - AppImage

**Note:** Creating a fully distro-agnostic AppImage requires running the `support/create-appimage.sh` script in an
ArchLinux container after installing Task Manager into that container (`cargo xtask install --prefix /usr`).
The GitHub `Native packages` workflow builds the x86_64 AppImage from the verified Arch native stage and
publishes it with the native packages. On systems without FUSE, run it with
`APPIMAGE_EXTRACT_AND_RUN=1 ./TaskManager-<version>-x86_64.AppImage`.

### Building - Snap

The Snap package is built from the portable tree produced by `support/build-portable.sh`.

### Flatpak (x86_64)

The `flatpak` job packages the verified Debian CI input and attaches the bundle to GitHub Releases. The old opt-in GitLab source manifest under `flatpak/` is not used by GitHub Releases. The runtime branch for GitHub lives in `support/ci/flatpak-runtime.version`.

To install a downloaded bundle without installing system packages:

```bash
flatpak remote-add --user --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.freedesktop.Platform//26.08
flatpak install --user --bundle ./TaskManager-VERSION-x86_64.flatpak
flatpak run io.github.taskmanager.TaskManager
```

The UI runs inside the Flatpak. To read host processes and sensors, it starts
the bundled Magpie daemon on the host as your current user, using the
`org.freedesktop.Flatpak` D-Bus permission. **That permission permits host
commands as your user**; it is not equivalent to a fully isolated application
and does not grant root access. The daemon requires a compatible host glibc
and libgbm. Hardware still subject to the host's permissions is not elevated
by the bundle. Per-process traffic and user names are unavailable in this
preview; total network interface counters still come from the host. Extended
hardware monitoring and raw SPD reads require the native package.

This is not a Flathub listing. Do not remove the native package to test the
preview. No host helper, systemd unit or polkit rule is installed by the bundle.

## Based on Mission Center

Task Manager borrows, with thanks and under the GPL, from [Mission Center](https://missioncenter.io/)
(© 2023-2025 Mission Center Developers, GPL-3.0-or-later):

* the statistics backend **magpie** (`subprojects/magpie`, installed as `missioncenter-magpie`) and the graph data
  library (the upstream graph-widget core, now local at `crates/mc-graph-core`);
* the application logic ported from the Mission Center GTK application (data model, formatting, settings, translations
  in `po/`);
* the Mission Center GTK application as the historical source of the port. Its `src/`, `resources/` and Meson build
  have been removed from the active tree; the original sources remain in repository history.

See [provenance](docs/PROVENANCE.md) for original authors, source revisions and preserved historical notices.

The interface (`crates/mc-ui/src/win10/`) is new and was implemented clean-room from measurements
(`docs/win10-spec/`). Bugs of Task Manager are not Mission Center's; to support the backend, see the
[Mission Center project](https://gitlab.com/mission-center-devs/mission-center) and
[Weblate](https://hosted.weblate.org/engage/mission-center/) for upstream Mission Center translations.

**Task Manager translations:** direct pull requests to `po/*.po` are welcome.
English is the source language; 17 catalogs have been completed for this interface: German, French,
Spanish, Italian, Dutch, Polish, Russian, Ukrainian, Turkish, Simplified and Traditional Chinese,
Japanese, Korean, Portuguese (Portugal and Brazil), Indonesian and Vietnamese. Other existing
catalogs are retained (45 shipped in total).
The project owns its own catalogs, including UI strings not found in the
upstream Weblate. See [Contributing translations](CONTRIBUTING.md#translations) for the
workflow and validation commands.

## Contributors

Thanks to [imakiri](https://github.com/imakiri) for the process and control-group work
([#19](https://github.com/0FL01/win10-task-manager-on-linux/pull/19)), the original
system-memory and GPU-accounting work and service navigation
([#21](https://github.com/0FL01/win10-task-manager-on-linux/pull/21)), and the
service-impact confirmation proposal
([#23](https://github.com/0FL01/win10-task-manager-on-linux/pull/23)), and the
glyph-atlas proposal ([#25](https://github.com/0FL01/win10-task-manager-on-linux/pull/25)),
and shared dialog frame and UI refinements
([#26](https://github.com/0FL01/win10-task-manager-on-linux/pull/26)).
The memory and service-impact proposals were adapted and qualified as standalone ports;
the atlas is restricted to the expensive service-group gear.
See [provenance](docs/PROVENANCE.md#task-manager-contributions) for the original
commits, adaptation boundaries and restored attribution. Thanks also to all
[project contributors](https://github.com/0FL01/win10-task-manager-on-linux/graphs/contributors).

## License

This program is free software; you can redistribute it and/or modify it under the terms of the GNU General Public
License as published by the Free Software Foundation; either version 3 of the License, or (at your option) any later
version.

Please see COPYING file in the root of this repository for the complete license text. Alternatively see
[the official license](https://www.gnu.org/licenses/gpl-3.0.html) as written by the Free Software Foundation.

The bundled Open Sans font is licensed under the SIL Open Font License 1.1, see `crates/mc-ui/assets/fonts/OFL.txt`. Windows is a trademark of Microsoft Corporation; Task Manager is not
affiliated with or endorsed by Microsoft, and contains no Microsoft code, fonts or image files.

The application icon (`data/icons/hicolor/*/apps/io.github.taskmanager.TaskManager.png`) is a fan-made redraw
provided by the project owner; it is not part of the clean-room interface work.

## Code of Conduct

Task Manager follows the GNOME Code of Conduct, like Mission Center. All communications in project spaces are expected to
follow it.
