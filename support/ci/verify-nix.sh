#!/usr/bin/env bash
# Test a package installed through the Nix profile, not a Cargo build tree.
# Run under the flake's smoke shell for Xvfb/D-Bus and Mesa software drivers:
# nix develop .#smoke --command bash support/ci/verify-nix.sh PROFILE
set -Eeuo pipefail
trap 'status=$?; printf "Nix verification failed (exit %s) at line %s: %s\n" "$status" "$LINENO" "$BASH_COMMAND" >&2' ERR

if [[ $# -ne 1 ]]; then
    printf 'Usage: %s NIX_PROFILE_OR_PACKAGE_OUTPUT\n' "${0##*/}" >&2
    exit 2
fi
prefix=$(realpath "$1")
root_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
app="$prefix/bin/taskmanager"
daemon="$prefix/bin/missioncenter-magpie"
test -x "$app"
test -x "$daemon"
# --test performs its private ABI symbol checks only when the executable has
# the real installed daemon name. A renamed wrapper would silently skip them.
test "$(basename "$(realpath "$daemon")")" = missioncenter-magpie
readelf -h "$daemon" >/dev/null
# The profile may contain symlinks to several packages. Inspect the actual
# Task Manager store output, not unrelated profile dependencies.
package_root=$(dirname "$(dirname "$(realpath "$app")")")
python3 "$root_dir/support/ci/verify-no-swap-helper.py" --root "$package_root" "$app" "$daemon"
for soname in libdrm.so.2 libdrm_amdgpu.so.1 libudev.so.1; do
    library="$prefix/lib/taskmanager/gpu/$soname"
    test -s "$library"
    case "$(realpath "$library")" in
        /nix/store/*) ;;
        *) printf 'GPU ABI library is outside Nix store: %s\n' "$soname" >&2; exit 1 ;;
    esac
    readelf -d "$library" | grep -F '(SONAME)' | grep -F "[$soname]" >/dev/null
done
test -s "$prefix/share/missioncenter/hw.db"
test -s "$prefix/share/applications/io.github.taskmanager.TaskManager.desktop"
test -s "$prefix/share/metainfo/io.github.taskmanager.TaskManager.metainfo.xml"
test -s "$prefix/share/icons/hicolor/64x64/apps/io.github.taskmanager.TaskManager.png"
test -s "$prefix/share/locale/ru/LC_MESSAGES/taskmanager.mo"
test -s "$prefix/share/licenses/taskmanager/COPYING"
bash "$root_dir/support/ci/verify-winit-notices.sh" "$prefix/share/licenses/taskmanager"
grep -Fx 'Exec=taskmanager' "$prefix/share/applications/io.github.taskmanager.TaskManager.desktop"
desktop-file-validate "$prefix/share/applications/io.github.taskmanager.TaskManager.desktop"
# Verify every installed profile catalog against a fresh source compile.
python3 "$root_dir/support/ci/verify-locales.py" "$prefix/share/locale"
python3 - "$prefix/share" <<'PY'
import gettext
import pathlib
import sqlite3
import sys
import xml.etree.ElementTree as ET

share = pathlib.Path(sys.argv[1])
with sqlite3.connect((share / "missioncenter/hw.db").as_uri() + "?mode=ro", uri=True) as db:
    if db.execute("PRAGMA integrity_check").fetchone() != ("ok",):
        raise SystemExit("Packaged hardware database failed SQLite integrity check")
    # Current PCI/USB source tables contain model records, not product records.
    # The products table must exist but is legitimately empty.
    db.execute("SELECT count(*) FROM products").fetchone()
    for table in ("models", "key_len"):
        if db.execute(f"SELECT count(*) FROM {table}").fetchone()[0] == 0:
            raise SystemExit(f"Empty hardware database table {table}")
with (share / "locale/ru/LC_MESSAGES/taskmanager.mo").open("rb") as mo:
    gettext.GNUTranslations(mo)
if ET.parse(share / "metainfo/io.github.taskmanager.TaskManager.metainfo.xml").findtext("id") != "io.github.taskmanager.TaskManager":
    raise SystemExit("Wrong AppStream ID")
with (share / "icons/hicolor/64x64/apps/io.github.taskmanager.TaskManager.png").open("rb") as png:
    if png.read(8) != b"\x89PNG\r\n\x1a\n":
        raise SystemExit("Invalid packaged PNG icon")
print("Hardware DB, gettext catalog, AppStream ID and icon verified")
PY

tmp=$(realpath "$(mktemp -d)")
fixture_pid=
dbus_config=$(dirname "$(realpath "$(command -v dbus-daemon)")")/../share/dbus-1/session.conf
test -s "$dbus_config"
cleanup() {
    if [[ -n $fixture_pid ]]; then
        kill "$fixture_pid" 2>/dev/null || true
        wait "$fixture_pid" 2>/dev/null || true
    fi
    rm -rf -- "$tmp"
}
trap cleanup EXIT
chmod 700 "$tmp"

# Per invocation, provide a new home, runtime directory and owner-created session
# bus. Never connect to the developer's desktop bus or pass a host GPU loader
# override. Only the pinned smoke shell's software-driver paths are inherited.
isolated() {
    local label=$1
    shift
    local root="$tmp/$label"
    local -a driver_env=()
    local name
    mkdir -p "$root/home" "$root/config" "$root/cache" "$root/data" "$root/state" "$root/runtime"
    chmod 700 "$root/runtime"
    for name in LIBGL_DRIVERS_PATH VK_DRIVER_FILES VK_ICD_FILENAMES __EGL_VENDOR_LIBRARY_FILENAMES; do
        if [[ -v "$name" ]]; then
            driver_env+=("$name=${!name}")
        fi
    done
    env -i PATH="$PATH" HOME="$root/home" XDG_CONFIG_HOME="$root/config" \
        XDG_CACHE_HOME="$root/cache" XDG_DATA_HOME="$root/data" XDG_STATE_HOME="$root/state" \
        XDG_RUNTIME_DIR="$root/runtime" XDG_DATA_DIRS="$root/host-profile:$prefix/share:/usr/local/share:/usr/share" \
        LANG=C.UTF-8 LC_ALL=C.UTF-8 LIBGL_ALWAYS_SOFTWARE=1 RUST_LOG=trace RUST_LOG_STYLE=never \
        "${driver_env[@]}" "$@"
}

# The installed daemon must be usable without relying on /usr or Cargo's env.
isolated daemon-test timeout --signal=TERM --kill-after=5s 45s "$daemon" --test

# --dump-readings can write an incomplete set and exit 0. Require all real
# snapshots and evidence of the current smoke shell PID, not only exit success.
# Snapshots contain live process data; keep private and remove via EXIT trap.
# Use a private native dbus-daemon as an unambiguous desktop/process fixture.
# Shells and coreutils (including sleep) are deliberately excluded by
# app-rummage's command-line program table, so they cannot serve this test.
# This extra bus never receives a client and is killed after the capture.
# Its desktop entry is outside the package's share tree to test discovery of
# an additional host profile, not just Task Manager's own launcher.
mkdir -p "$tmp/smoke-desktop-app" "$tmp/fixture-home" "$tmp/fixture-runtime"
chmod 700 "$tmp/fixture-runtime"
fixture_app="$tmp/smoke-desktop-app/dbus-daemon"
fixture_id=io.github.taskmanager.NixSmoke
cp "$(command -v dbus-daemon)" "$fixture_app"
chmod +x "$fixture_app"
mkdir -p "$tmp/ipc/host-profile/applications"
printf '[Desktop Entry]\nType=Application\nName=Task Manager Nix smoke fixture\nExec="%s" --nofork\n' \
    "$fixture_app" > "$tmp/ipc/host-profile/applications/$fixture_id.desktop"
env -i HOME="$tmp/fixture-home" XDG_RUNTIME_DIR="$tmp/fixture-runtime" \
    "$fixture_app" --nofork --config-file="$dbus_config" \
    --address="unix:path=$tmp/fixture-runtime/fixture-bus" > "$tmp/fixture.log" 2>&1 &
fixture_pid=$!
for _ in {1..50}; do
    [[ -S "$tmp/fixture-runtime/fixture-bus" ]] && break
    kill -0 "$fixture_pid"
    sleep 0.1
done
test -S "$tmp/fixture-runtime/fixture-bus"
kill -0 "$fixture_pid"
test "$(realpath "/proc/$fixture_pid/exe")" = "$fixture_app"
if ! isolated ipc timeout --signal=TERM --kill-after=5s 65s \
    dbus-run-session --config-file="$dbus_config" -- "$app" --dump-readings 4 "$tmp/readings" >"$tmp/ipc.log" 2>&1; then
    printf 'Live IPC capture exited unsuccessfully\n' >&2
    exit 1
fi
python3 - "$tmp/readings" "$$" "$fixture_id" "$fixture_pid" <<'PY'
import json
import pathlib
import sys

directory = pathlib.Path(sys.argv[1])
pid = sys.argv[2]
app_id, app_pid = sys.argv[3], int(sys.argv[4])
files = sorted(directory.glob("readings-*.json"))
if len(files) != 4:
    raise SystemExit(f"Expected 4 real IPC snapshots, received {len(files)}")
observed = 0
observed_app = 0
for file in files:
    reading = json.loads(file.read_text())
    if not reading.get("cpu", {}).get("core_usage_percent"):
        raise SystemExit("Missing per-core CPU data in IPC snapshot")
    if not reading.get("mem_info", {}).get("mem_total", 0) > 0:
        raise SystemExit("Missing live memory total in IPC snapshot")
    memory = reading["mem_info"]
    expected = {"gpu": memory["gpu_active"], "gpu_pool": memory["gpu_reclaim"],
                "zram": memory["zram_mem_used_verified"]}
    if reading["outside_memory"] != expected:
        raise SystemExit("Native outside-memory counters differ from the host IPC reply")
    if any(value is not None and (type(value) is not int or value < 0)
           for value in expected.values()):
        raise SystemExit("Invalid native optional outside-memory counter")
    processes = reading.get("running_processes")
    if not isinstance(processes, dict):
        raise SystemExit("Missing process map in IPC snapshot")
    observed += int(pid in processes)
    if app_pid in reading.get("running_apps", {}).get(app_id, {}).get("pids", []):
        observed_app += 1
if observed == 0:
    raise SystemExit("Live process map did not include the smoke process")
if observed_app == 0:
    raise SystemExit("App discovery did not match the host-profile fixture PID")
print(f"Real IPC: 4 snapshots, current process observed in {observed}, desktop fixture in {observed_app}")
PY
kill "$fixture_pid" 2>/dev/null || true
wait "$fixture_pid" 2>/dev/null || true
fixture_pid=

check_stats() {
    local file=$1
    test -s "$file"
    awk -F= '
        $1 == "frames" && $2 > 0 { frames = 1 }
        $1 == "passes" && $2 > 0 { passes = 1 }
        $1 == "readings_applied" && $2 > 0 { readings = 1 }
        END { exit !(frames && passes && readings) }
    ' "$file"
}

run_gui() {
    local renderer=$1
    local mode=$2
    local label="$renderer-$mode"
    local -a gui_env=()
    # Non-NixOS headless tests do not have NixOS' /run/opengl-driver/lib.
    # Use the pinned test Mesa vendor library only for this GUI invocation,
    # not globally, not for Magpie's standalone ABI/IPC checks.
    if [[ -n ${TM_NIX_SMOKE_MESA_LIB:-} ]]; then
        test -f "$TM_NIX_SMOKE_MESA_LIB/libGLX_mesa.so.0"
        gui_env=(env "LD_LIBRARY_PATH=$TM_NIX_SMOKE_MESA_LIB")
    fi
    local -a args=(--renderer "$renderer" --no-config --bench-seconds 8 --stats-file "$tmp/$label.stats")
    if [[ $mode == synthetic ]]; then
        args+=(--synthetic 300)
    fi
    # Own the session bus before starting the private virtual display.
    if ! isolated "$label" timeout --signal=TERM --kill-after=5s 65s \
        dbus-run-session --config-file="$dbus_config" -- xvfb-run -a -s '-screen 0 1280x1024x24' \
        "${gui_env[@]}" "$app" "${args[@]}" >"$tmp/$label.log" 2>&1; then
        printf 'GUI smoke failed: %s\n' "$label" >&2
        if [[ $mode == synthetic ]]; then cat "$tmp/$label.log" >&2; fi
        return 1
    fi
    if ! check_stats "$tmp/$label.stats"; then
        printf 'GUI stats missing/incomplete: %s\n' "$label" >&2
        if [[ $mode == synthetic ]]; then cat "$tmp/$label.log" >&2; fi
        return 1
    fi
    if grep -Eq ' (DEBUG|TRACE) |ui profile (10s|final)|daemon profile (10s|final)' "$tmp/$label.log"; then
        printf 'Diagnostic/debug logging leaked into production package: %s\n' "$label" >&2
        return 1
    fi
    if [[ $mode == real ]] &&
        grep -Eq 'Error while decoding response|Failed to send request:|Failed to read response:' "$tmp/$label.log"; then
        printf 'Installed app/daemon IPC error in %s\n' "$label" >&2
        return 1
    fi
    printf 'GUI %s: ' "$label"
    tr '\n' ' ' < "$tmp/$label.stats"
    printf '\n'
}

run_gui glow synthetic
run_gui wgpu synthetic
run_gui glow real
run_gui wgpu real
printf 'Verified Nix installed assets, daemon self-test, real IPC and both software renderers\n'
