#!/usr/bin/env bash
# Package the verified Debian CI payload; never install it on the runner.
set -euo pipefail

if [[ $# != 4 ]]; then
    echo "Usage: $0 DEBIAN_ARTIFACT_DIR VERSION SOURCE_SHA OUTPUT_DIR" >&2
    exit 2
fi
inputs=$(realpath "$1")
version=$2
commit=$3
output=$(realpath -m "$4")
app=io.github.taskmanager.TaskManager
root_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
sdk=org.freedesktop.Sdk
runtime=org.freedesktop.Platform
runtime_version=$(<"$(dirname -- "${BASH_SOURCE[0]}")/flatpak-runtime.version")
[[ $runtime_version =~ ^[0-9]{2}\.[0-9]{2}$ ]]
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && $commit =~ ^[0-9a-f]{40}$ ]]
shopt -s nullglob
debs=("$inputs"/*.deb)
if [[ ${#debs[@]} != 1 ]]; then
    echo "Expected exactly one verified Debian package" >&2
    exit 1
fi
deb=${debs[0]}
python3 - "$inputs/build-manifest.json" "$version" "$commit" <<'PY'
import json
import sys
from pathlib import Path
build = json.loads(Path(sys.argv[1]).read_text())
for key, expected in {"distro": "debian13", "version": sys.argv[2], "commit": sys.argv[3]}.items():
    if build.get(key) != expected:
        raise SystemExit(f"Debian artifact provenance mismatch: {key}")
PY
# Current Debian CI uses xz for both members; fail closed if that format changes.
control=$(ar p "$deb" control.tar.xz | tar -xJOf - ./control)
grep -qx 'Package: taskmanager' <<<"$control"
grep -qx 'Architecture: amd64' <<<"$control"
grep -Fxq "Version: ${version}-1+deb13" <<<"$control"
# RandR registration is a dlopen in the local Winit backport; the installed
# Platform must supply the actual library (not only the build SDK).
platform_location=$(flatpak info --show-location --arch=x86_64 "$runtime//$runtime_version")
xrandr=$(find "$platform_location/files" -name 'libXrandr.so.2*' -type f -print -quit)
test -n "$xrandr"
readelf -d "$xrandr" | grep -F '(SONAME)' | grep -F '[libXrandr.so.2]' >/dev/null
readelf --dyn-syms -W "$xrandr" | grep -E 'GLOBAL +DEFAULT +[0-9]+ +XRRQueryExtension(@|$)' >/dev/null
mkdir -p "$output"
bundle="$output/TaskManager-${version}-x86_64.flatpak"
test ! -e "$bundle"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/deb"
ar p "$deb" data.tar.xz | tar -xJf - -C "$tmp/deb"
src="$tmp/deb/usr"
flatpak build-init --arch=x86_64 "$tmp/build" "$app" "$sdk//$runtime_version" "$runtime//$runtime_version" stable
root="$tmp/build/files"
install -Dm755 "$src/bin/taskmanager" "$root/bin/taskmanager"
install -Dm755 "$src/bin/missioncenter-magpie" "$root/bin/missioncenter-magpie"
mkdir -p "$root/lib/taskmanager" "$root/share"
cp -a "$src/lib/taskmanager/gpu" "$root/lib/taskmanager/"
for d in applications icons locale metainfo missioncenter doc licenses; do
    cp -a "$src/share/$d" "$root/share/"
done
# This is an unfiltered app payload: every LINGUAS catalog must survive copying.
python3 "$root_dir/support/ci/verify-locales.py" "$root/share/locale"
bash "$root_dir/support/ci/verify-winit-notices.sh" "$root/share/licenses/taskmanager"
python3 "$root_dir/support/ci/verify-no-swap-helper.py" --root "$root" \
    "$root/bin/taskmanager" "$root/bin/missioncenter-magpie"
# No pkexec helper, systemd unit or polkit policy from the native package is exported.
# The Wayland/X11 UI uses /dev/dri. Host Magpie uses the explicitly advertised D-Bus bridge.
flatpak build-finish --command=taskmanager --device=dri --share=ipc \
    --socket=wayland --socket=fallback-x11 --talk-name=org.freedesktop.Flatpak \
    --env=MC_LOCALEDIR=/app/share/locale "$tmp/build"
test -s "$root/share/missioncenter/hw.db"
test -s "$root/share/metainfo/$app.metainfo.xml"
test -z "$(find "$root" -name 'taskmanager-hardware*' -o -name '*.policy')"
readelf -d "$root/bin/missioncenter-magpie" | grep -F '[$ORIGIN/../lib/taskmanager/gpu]'
flatpak build-export --arch=x86_64 "$tmp/repo" "$tmp/build" stable
flatpak build-bundle --arch=x86_64 --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
    "$tmp/repo" "$bundle" "$app" stable
test -s "$bundle"
# Import the actual finished bundle, not the builder/export staging tree.
# A fresh OSTree repository has no pre-existing objects or refs with which to
# accidentally satisfy a stale/partial artifact. Verify the exported payload,
# including the ELF binaries that could contain an embedded deferred helper.
ostree --repo="$tmp/bundle-repo" init --mode=archive
flatpak build-import-bundle "$tmp/bundle-repo" "$bundle"
ostree --repo="$tmp/bundle-repo" checkout --user-mode --subpath=/files \
    "app/$app/x86_64/stable" "$tmp/exported-files"
python3 "$root_dir/support/ci/verify-locales.py" "$tmp/exported-files/share/locale"
bash "$root_dir/support/ci/verify-winit-notices.sh" "$tmp/exported-files/share/licenses/taskmanager"
python3 "$root_dir/support/ci/verify-no-swap-helper.py" --root "$tmp/exported-files" \
    "$tmp/exported-files/bin/taskmanager" "$tmp/exported-files/bin/missioncenter-magpie"
