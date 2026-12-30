#!/usr/bin/env bash
set -Eeuo pipefail
trap 'status=$?; printf "AppImage verification failed (exit %s) at line %s: %s\n" "$status" "$LINENO" "$BASH_COMMAND" >&2' ERR

usage() {
    printf 'Usage: %s APPIMAGE VERSION\n' "${0##*/}" >&2
}
if [[ $# -ne 2 ]]; then
    usage
    exit 2
fi

appimage=$(realpath "$1")
version=$2
expected="TaskManager-${version}-x86_64.AppImage"
root_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)

if [[ ${appimage##*/} != "$expected" ]]; then
    printf 'AppImage name %s differs from expected %s\n' "${appimage##*/}" "$expected" >&2
    exit 1
fi
test -x "$appimage"
test -s "$appimage"

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/config" "$tmp/cache" "$tmp/data" "$tmp/home"

# The runner has no GPU. Prefer the host's software Vulkan ICD in the smoke
# test; quick-sharun bundles hardware ICDs but deliberately leaves lavapipe to
# the host to avoid pulling LLVM into the AppImage.
for host_lvp in \
    /usr/share/vulkan/icd.d/lvp_icd.x86_64.json \
    /usr/share/vulkan/icd.d/lvp_icd.json; do
    if [[ -f $host_lvp ]]; then
        export VK_DRIVER_FILES=$host_lvp
        export VK_ICD_FILENAMES=$host_lvp
        break
    fi
done

(
    cd "$tmp"
    "$appimage" --appimage-extract >/dev/null
)
# Dwarfs uruntime extracts into AppDir and creates squashfs-root as a
# compatibility symlink; traditional SquashFS creates a directory directly.
# Canonicalize only the extraction root, and reject paths outside our temp dir.
extracted=$(realpath -e "$tmp/squashfs-root")
case "$extracted" in
    "$(realpath -e "$tmp")"/*) ;;
    *) printf 'AppImage extraction escaped its temporary directory\n' >&2; exit 1 ;;
esac
test -x "$extracted/AppRun"
test -e "$extracted/.DirIcon"

shopt -s nullglob
desktops=("$extracted"/*.desktop)
if [[ ${#desktops[@]} -ne 1 ]]; then
    printf 'Expected one desktop entry in AppImage, found %s\n' "${#desktops[@]}" >&2
    exit 1
fi
grep -Fq 'Exec=taskmanager' "${desktops[0]}"
grep -Fq 'Icon=io.github.taskmanager.TaskManager' "${desktops[0]}"

test -x "$extracted/shared/bin/taskmanager"
test -x "$extracted/shared/bin/missioncenter-magpie"
python3 "$root_dir/support/ci/verify-no-swap-helper.py" --root "$extracted" \
    "$extracted/shared/bin/taskmanager" "$extracted/shared/bin/missioncenter-magpie"
# Check the actual dlopen SONAME in sharun's library path, not an arbitrary
# matching filename elsewhere in the tree or a symlink to a host library.
bundled_library() {
    local library
    library=$(realpath -e "$extracted/lib/$1") || return 1
    case "$library" in
        "$extracted"/lib/*) ;;
        *) printf 'Bundled library resolves outside AppImage/lib: %s\n' "$1" >&2; return 1 ;;
    esac
    test -f "$library" && test -s "$library" || return 1
    printf '%s\n' "$library"
}
xrandr=$(bundled_library libXrandr.so.2)
readelf -d "$xrandr" | grep -F '(SONAME)' | grep -F '[libXrandr.so.2]' >/dev/null
readelf --dyn-syms -W "$xrandr" | grep -E 'GLOBAL +DEFAULT +[0-9]+ +XRRQueryExtension(@|$)' >/dev/null
# Check the transitive ELF closure using the bundled loader and library path.
# No host cache or host library may make a broken RandR bundle appear valid.
loader=$(bundled_library ld-linux-x86-64.so.2)
closure=$("$loader" --inhibit-cache --library-path "$extracted/lib" --list "$xrandr")
while IFS= read -r line; do
    case "$line" in
        *' => '*)
            dependency=${line#* => }
            dependency=${dependency% (*}
            case "$(realpath -e "$dependency")" in
                "$extracted"/lib/*) ;;
                *) printf 'RandR dependency outside AppImage/lib: %s\n' "$dependency" >&2; exit 1 ;;
            esac
            ;;
    esac
done <<< "$closure"
test -s "$extracted/share/licenses/libxrandr/COPYING"
test -s "$extracted/share/missioncenter/hw.db"
test -s "$extracted/share/metainfo/io.github.taskmanager.TaskManager.metainfo.xml"
grep -Fq "version=\"$version\"" \
    "$extracted/share/metainfo/io.github.taskmanager.TaskManager.metainfo.xml"

# Inspect the actual extracted bundle, not the native stage or host catalogs.
python3 "$root_dir/support/ci/verify-locales.py" "$extracted/share/locale"
bash "$root_dir/support/ci/verify-winit-notices.sh" "$extracted/share/licenses/taskmanager"

python3 "$root_dir/support/bundle-gpu-libs.py" \
    --verify --dest "$extracted/lib/taskmanager/gpu" \
    --binary "$extracted/shared/bin/missioncenter-magpie"

# The real-binary glibc comes from the AppImage runtime, not the host. Run the
# installed UI through AppRun so the daemon and renderers are exercised in the
# same environment users get.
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
    if ! timeout --signal=TERM --kill-after=5s 60s \
        xvfb-run -a -s '-screen 0 1280x1024x24' dbus-run-session -- env \
            HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache" \
            XDG_DATA_HOME="$tmp/data" APPIMAGE_EXTRACT_AND_RUN=1 \
            SHARUN_ALLOW_SYS_VKICD=1 WGPU_BACKEND=vulkan \
            LIBGL_ALWAYS_SOFTWARE=1 RUST_LOG=trace RUST_LOG_STYLE=never \
            "$appimage" "${args[@]}" >"$tmp/$label.log" 2>&1; then
        printf 'AppImage GUI smoke failed: %s\n' "$label" >&2
        cat "$tmp/$label.log" >&2
        return 1
    fi
    check_stats "$tmp/$label.stats" || {
        printf 'AppImage GUI stats are missing or incomplete: %s\n' "$label" >&2
        cat "$tmp/$label.log" >&2
        return 1
    }
    if grep -Eq ' (DEBUG|TRACE) |ui profile (10s|final)|daemon profile (10s|final)' "$tmp/$label.log"; then
        printf 'Diagnostic/debug logging leaked into the AppImage: %s\n' "$label" >&2
        cat "$tmp/$label.log" >&2
        return 1
    fi
    if [[ $mode == real ]]; then
        if grep -Eq 'Error while decoding response|Failed to send request:|Failed to read response:' "$tmp/$label.log"; then
            printf 'AppImage app/daemon IPC error in %s\n' "$label" >&2
            cat "$tmp/$label.log" >&2
            return 1
        fi
    fi
}

run_gui glow synthetic
run_gui wgpu synthetic
run_gui glow real
printf 'Verified AppImage %s (private ABI, synthetic renderers, real IPC)\n' "${appimage##*/}"
