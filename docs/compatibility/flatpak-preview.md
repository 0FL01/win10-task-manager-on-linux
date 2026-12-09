# Flatpak preview: release and runtime gates

`support/ci/build-flatpak.sh` takes the verified, version-stamped Debian 13
x86_64 job output. It does not install the package or copy its host-only
polkit, systemd or privileged helper files. The Flatpak uses Freedesktop
Platform 25.08 for the UI, but its bundled Magpie executable runs on the host
as the caller. It must also pass its host ABI self-test. A broad host D-Bus
permission is intentionally explicit; this is not full containment, nor a
grant of root.

The CI workflow publishes a preview artifact and checksum only. The existing
GitHub release allowlist is unchanged. Before adding the Flatpak to public
releases, validate a CI-produced bundle in a fresh user installation (without
native Task Manager), including Fedora Atomic/Kinoite, then exercise clean
upgrade and startup/shutdown. Do not equate x86_64 test coverage with ARM or
NVIDIA/AMD/Intel parity.

## Local smoke

On a disposable desktop user or in an isolated container, with the matching
Freedesktop runtime installed, run:

```sh
dbus-run-session -- python3 support/ci/test-flatpak.py path/to/TaskManager.flatpak
```

Add `--gui` if Xvfb is available. The script starts a controlled process
outside the app sandbox, checks that the packaged host daemon sees it, asserts
three complete sample sequences and bounded cleanup, and confirms that removing
the bridge permission denies the host command. It rejects a pre-existing user
installation/native daemon. Use a fresh home and a short private
`XDG_RUNTIME_DIR`; live fixtures contain names and PIDs and should stay in the
disposable environment. The optional Xvfb smoke uses a synthetic workload;
it verifies the actual frontend window, not real GPU readings.

When running Flatpak **inside** a disposable Docker container, the default
Docker namespace restrictions can make nested bubblewrap fail even when the
bundle is valid. In the NC Lab rootless Docker matrix, app tests used
`--cap-add SYS_ADMIN --security-opt seccomp=unconfined --security-opt systempaths=unconfined`.
They still ran the app as a non-root user, without host home, host PID namespace
or host D-Bus mounts. A container-local system D-Bus and a private user D-Bus
session were required for the minimal Debian and Ubuntu images. These are test runner
settings, not instructions for running the released package on a normal host.

## Validated Linux matrix (x86_64)

The same NC Lab bundle completed three cycles of five real snapshots and a
synthetic GUI smoke on Debian 13 (Flatpak 1.16.6), Ubuntu 24.04 (1.14.6),
and an Arch rolling image (1.18.6). Debian also passed a second fresh install
and a synthetic hwmon arm: the readable 42.125°C sensor and 1,170 RPM fan
arrived; the two permission-denied channels did not become zero values.
Native Fedora 45 KDE separately passed eight samples with the final source
changes, including 16 real temperature inputs and nine real fans.

These containers did not have real temperature, fan or render-node access
on NC Lab. No real GPU telemetry parity was inferred from software Xvfb or
a virtual graphics device.

The original IPC path failed when the sandbox's XDG_RUNTIME_DIR resolved to
the canonical /run/user path and the outer session used a different private
directory. The app-specific XDG_DATA_HOME is visible at the same path on
both sides. Socket names are per client and the owned socket is removed on
normal shutdown.

A Debian launch independently hit Flatpak's own
[`GL.default has invalid merge-dirs` issue](https://github.com/flatpak/flatpak/issues/6783)
before Task Manager started. The unchanged bundle passed two subsequent
fresh Debian installs. The symptom is a Flatpak/runtime dependency issue, not
handled by changing how the app opens its IPC socket. If encountered, update
Flatpak through the distro to a build carrying the upstream fix rather than
downgrading or disabling sandbox validation.

## Telemetry boundary

Host Magpie reports the process list, CPU/memory, devices, and any sensors it
can access as the user. An inaccessible or absent sensor is not zero. Never
join that host process list with the sandbox's private PID namespace: matching
numbers can name entirely different processes. Until the owner-name and
per-process TCP collectors move into the host telemetry path, those fields
are unavailable in the preview; interface counters still work. Extended
hardware authorization, SPD and privileged service installation are disabled
in the bundle.
