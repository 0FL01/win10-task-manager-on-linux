#!/usr/bin/env bash
set -Eeuo pipefail
trap 'status=$?; printf "Native verification failed (exit %s) at line %s: %s\n" "$status" "$LINENO" "$BASH_COMMAND" >&2' ERR

usage() {
    printf 'Usage: %s DISTRO PACKAGE UPSTREAM_VERSION\n' "${0##*/}" >&2
}
if [[ $# -ne 3 ]]; then
    usage
    exit 2
fi
distro=$1
package=$(realpath "$2")
version=$3
root_dir=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)

case $distro in
    fedora45)
        # Exercise optional hardware access even when the image disables weak dependencies.
        dnf install -y "$package" polkit
        package_version=$(rpm -q --qf '%{VERSION}-%{RELEASE}' taskmanager)
        expected_version="${version}-1.fc45"
        ;;
    opensuse-tumbleweed)
        source "$(dirname -- "${BASH_SOURCE[0]}")/refresh-opensuse.sh"
        refresh_opensuse_repositories
        # Tumbleweed splits pkexec from polkit; do not rely on image recommendation policy.
        zypper --non-interactive --no-refresh install --allow-unsigned-rpm "$package" polkit pkexec
        package_version=$(rpm -q --qf '%{VERSION}-%{RELEASE}' taskmanager)
        expected_version="${version}-1.tw"
        ;;
    debian13|ubuntu26.04)
        apt-get update
        # Minimal Ubuntu images exclude translations unless explicitly included.
        # Exercise optional hardware access even when the image disables recommendations.
        DEBIAN_FRONTEND=noninteractive apt-get \
            -o 'Dpkg::Options::=--path-include=/usr/share/locale/*' install -y "$package" polkitd pkexec
        package_version=$(dpkg-query -W -f='${Version}' taskmanager)
        if [[ $distro == debian13 ]]; then
            expected_version="${version}-1+deb13"
        else
            expected_version="${version}-1+ubuntu26.04"
        fi
        ;;
    arch)
        pacman -Syu --noconfirm
        # optdepends are intentionally optional to users; exercise them in this verifier.
        pacman -S --needed --noconfirm polkit
        # Keep the image's repositories/signature policy, but extract translations.
        pacman --config <(printf '%s\n' '[options]' 'Include = /etc/pacman.conf' \
            '[options]' 'NoExtract = !usr/share/locale/*') -U --noconfirm "$package"
        package_version=$(pacman -Q taskmanager | awk '{print $2}')
        expected_version="${version}-1"
        ;;
    *) usage; exit 2 ;;
esac
if [[ $package_version != "$expected_version" ]]; then
    printf 'Installed package version %s differs from expected %s\n' "$package_version" "$expected_version" >&2
    exit 1
fi

test -x /usr/bin/taskmanager
test -x /usr/bin/missioncenter-magpie
test -x /usr/bin/python3
test -x /usr/bin/pkexec
test -x /usr/bin/pkaction
test -x /usr/libexec/taskmanager-hardware
test -s /usr/lib/systemd/system/taskmanager-hardware.service
test -s /usr/lib/systemd/system/taskmanager-hardware.socket
test -s /usr/share/polkit-1/actions/io.github.taskmanager.hardware.policy
grep -Fq 'ExecStart=/usr/libexec/taskmanager-hardware serve' \
    /usr/lib/systemd/system/taskmanager-hardware.service
grep -Fq '>/usr/libexec/taskmanager-hardware</annotate>' \
    /usr/share/polkit-1/actions/io.github.taskmanager.hardware.policy
if [[ $distro == opensuse-tumbleweed ]]; then
    # Python alone does not prove the split pkexec prerequisite was installed.
    rpm -q pkexec >/dev/null
fi
test -s /usr/share/missioncenter/hw.db
test -s /usr/share/applications/io.github.taskmanager.TaskManager.desktop
grep -Fq "<release version=\"$version\"" \
    /usr/share/metainfo/io.github.taskmanager.TaskManager.metainfo.xml
test -d /usr/share/locale
translations=(/usr/share/locale/*/LC_MESSAGES/taskmanager.mo)
test -f "${translations[0]}"
test -d /usr/share/licenses/taskmanager || test -d /usr/share/doc/taskmanager

# Check the app's dlopen dependencies before installing extra smoke-test libraries.
for soname in libX11.so.6 libXcursor.so.1 libX11-xcb.so.1 libXi.so.6 libxcb.so.1 libXrandr.so.2 \
    libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libwayland-egl.so.1 \
    libGL.so.1 libEGL.so.1 libvulkan.so.1; do
    # With pipefail, grep -q may stop early and turn ldconfig's SIGPIPE into a false miss.
    if ! ldconfig -p | grep -F "$soname" >/dev/null; then
        printf 'Missing runtime dlopen dependency: %s\n' "$soname" >&2
        exit 1
    fi
done

case $distro in
    fedora45)
        dnf install -y binutils dbus-x11 gettext python3 xorg-x11-server-Xvfb xorg-x11-xauth mesa-dri-drivers mesa-vulkan-drivers
        ;;
    opensuse-tumbleweed)
        zypper --non-interactive --no-refresh install binutils dbus-1-daemon gawk gettext-tools python3 xorg-x11-server xvfb-run xauth Mesa-dri libvulkan_lvp
        ;;
    arch)
        pacman -S --needed --noconfirm binutils dbus gettext python xorg-server-xvfb xorg-xauth mesa vulkan-swrast
        ;;
    debian13|ubuntu26.04)
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            binutils dbus-x11 gettext libgl1-mesa-dri mesa-vulkan-drivers python3 xauth xvfb
        ;;
esac

# The verifier's distro gettext compiles a fresh source reference; never
# use another package's catalogs as the oracle. All LINGUAS are required.
# Query the actual installed package, not the rest of the system inventory.
case $distro in
    fedora45|opensuse-tumbleweed) inventory=$(rpm -ql taskmanager) ;;
    debian13|ubuntu26.04) inventory=$(dpkg-query -L taskmanager) ;;
    arch) inventory=$(pacman -Qlq taskmanager) ;;
esac
printf '%s\n' "$inventory" | python3 "$root_dir/support/ci/verify-no-swap-helper.py" \
    --inventory - /usr/bin/taskmanager /usr/bin/missioncenter-magpie
python3 "$root_dir/support/ci/verify-locales.py" /usr/share/locale
bash "$root_dir/support/ci/verify-winit-notices.sh" /usr/share/licenses/taskmanager

python3 /workspace/support/bundle-gpu-libs.py \
    --verify --dest /usr/lib/taskmanager/gpu --binary /usr/bin/missioncenter-magpie
/usr/bin/missioncenter-magpie --test

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/config" "$tmp/cache" "$tmp/data"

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
    local -a args=(--renderer "$renderer" --no-config --bench-seconds 8 --stats-file "$tmp/$label.stats")
    if [[ $mode == synthetic ]]; then
        args+=(--synthetic 300)
    fi
    if ! timeout --signal=TERM --kill-after=5s 45s \
        xvfb-run -a -s '-screen 0 1280x1024x24' dbus-run-session -- env \
            HOME="$tmp" XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache" \
            XDG_DATA_HOME="$tmp/data" MC_MAGPIE_HW_DB=/usr/share/missioncenter/hw.db \
            LIBGL_ALWAYS_SOFTWARE=1 RUST_LOG=trace RUST_LOG_STYLE=never \
            /usr/bin/taskmanager "${args[@]}" >"$tmp/$label.log" 2>&1; then
        printf 'GUI smoke failed: %s\n' "$label" >&2
        cat "$tmp/$label.log" >&2
        return 1
    fi
    check_stats "$tmp/$label.stats" || {
        printf 'GUI stats are missing or incomplete: %s\n' "$label" >&2
        cat "$tmp/$label.log" >&2
        return 1
    }
    # Release packages must keep debug/trace compiled out even with a hostile
    # runtime filter. Applied live readings above prove the normal IPC path;
    # do not depend on the old DEBUG PERF markers to verify production builds.
    if grep -Eq ' (DEBUG|TRACE) |ui profile (10s|final)|daemon profile (10s|final)' "$tmp/$label.log"; then
        printf 'Diagnostic/debug logging leaked into production package: %s\n' "$label" >&2
        cat "$tmp/$label.log" >&2
        return 1
    fi
    if [[ $mode == real ]]; then
        if grep -Eq 'Error while decoding response|Failed to send request:|Failed to read response:' "$tmp/$label.log"; then
            printf 'Installed app/daemon IPC error in %s\n' "$label" >&2
            cat "$tmp/$label.log" >&2
            return 1
        fi
    fi
}

run_gui glow synthetic
run_gui wgpu synthetic
run_gui glow real
printf 'Verified installed %s package %s (private ABI, synthetic renderers, real IPC)\n' \
    "$distro" "$package_version"
