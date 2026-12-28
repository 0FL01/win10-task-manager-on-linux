#!/bin/sh

set -eux

export SRC_PATH=${SRC_PATH:-"/hostfs"}

unset DISPLAY
unset WAYLAND_DISPLAY

ARCH="$(uname -m)"
# Keep the packaging tools at a reviewed, immutable revision. The tool itself
# verifies the checksums of the binaries it downloads.
SHARUN_REV=${SHARUN_REV:-"28139f2e61103d1336ac7db60c44f65adcc55a5b"}
SHARUN="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$SHARUN_REV/useful-tools/quick-sharun.sh"
EXTRA_PACKAGES="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$SHARUN_REV/useful-tools/get-debloated-pkgs.sh"

pacman -Syu --noconfirm base-devel zsync wget python patchelf libxkbcommon libxrandr wayland libglvnd vulkan-icd-loader mesa

wget "$SHARUN" -O ./quick-sharun
chmod +x ./quick-sharun

wget "$EXTRA_PACKAGES" -O ./get-debloated-pkgs
chmod +x ./get-debloated-pkgs

export VERSION=${VERSION:-$(grep -oP 'version = \K.*' "$SRC_PATH/Cargo.toml" | head -n1 | tr -d '"')}
export ICON=/usr/share/icons/hicolor/256x256/apps/io.github.taskmanager.TaskManager.png
export DESKTOP=/usr/share/applications/io.github.taskmanager.TaskManager.desktop
export OUTPATH=${OUTPATH:-"$SRC_PATH/"}
export OUTNAME=TaskManager-"$VERSION"-"$ARCH".AppImage
mkdir -p "$OUTPATH"

./get-debloated-pkgs --add-common --prefer-nano

# The egui front-end loads Wayland/X11, xkbcommon and the GPU drivers at run time (dlopen);
# ask quick-sharun to bundle the OpenGL and Vulkan stacks.
export DEPLOY_OPENGL=1
export DEPLOY_VULKAN=1

export APPDIR=${APPDIR:-"$PWD/AppDir"}
GPU_LIBS=/usr/lib/taskmanager/gpu
python3 "$SRC_PATH/support/bundle-gpu-libs.py" --verify --dest "$GPU_LIBS" \
    --binary /usr/bin/missioncenter-magpie
# Explicit library arguments include the dlopened AMD ABI and its full closure.
# Passing the directory also carries license notices and the source manifest.
# Winit dynamically loads libXrandr to register RandR events. It will not
# appear in ldd, and the stage is not installed through the package manager.
test -s /usr/lib/libXrandr.so.2
./quick-sharun /usr/bin/taskmanager /usr/bin/missioncenter-magpie /usr/lib/libXrandr.so.2 "$GPU_LIBS"/*.so.* "$GPU_LIBS"
# sharun relocates the real binaries into shared/bin (shared/lib -> ../lib).
# Reapply private RUNPATHs and verify build IDs, ABI and notices after relocation.
python3 "$SRC_PATH/support/bundle-gpu-libs.py" --relocate-manifest "$GPU_LIBS/manifest.json" \
    --dest "$APPDIR/lib/taskmanager/gpu" \
    --binary "$APPDIR/shared/bin/missioncenter-magpie"
"$APPDIR/bin/missioncenter-magpie" --test

# quick-sharun patches /usr/share paths to the AppDir mapping, but the hardware
# database and AppStream metadata are not guaranteed to be discovered from the
# binary strings. Keep them explicitly so host-side magpie can resolve hardware.
mkdir -p "$APPDIR/share/missioncenter" "$APPDIR/share/metainfo"
install -m644 /usr/share/missioncenter/hw.db "$APPDIR/share/missioncenter/hw.db"
install -m644 /usr/share/metainfo/io.github.taskmanager.TaskManager.metainfo.xml \
    "$APPDIR/share/metainfo/io.github.taskmanager.TaskManager.metainfo.xml"
# quick-sharun's locale deployment relies on an unpatched /usr/share string and
# does not reliably find pure-Rust .mo catalogs. Copy this app's catalogs only.
for mo in /usr/share/locale/*/LC_MESSAGES/taskmanager.mo; do
    [ -f "$mo" ] || continue
    rel=${mo#/usr/share/locale/}
    install -Dm644 "$mo" "$APPDIR/share/locale/$rel"
done
# Ship the license and modification provenance of the statically linked Winit fork.
for notice in Winit-Apache-2.0.txt Winit-BACKPORT.md Winit-W3C-NOTICE.txt; do
    install -Dm644 "/usr/share/licenses/taskmanager/$notice" \
        "$APPDIR/share/licenses/taskmanager/$notice"
done
# libXrandr is now explicitly bundled, so retain its distribution notice too.
install -Dm644 /usr/share/licenses/libxrandr/COPYING \
    "$APPDIR/share/licenses/libxrandr/COPYING"
# Use sharun's runtime directory rather than the build-time paths patched into
# the binaries. This works for both mounted and extracted AppImages.
printf '%s\n' 'MC_LOCALEDIR=${SHARUN_DIR}/share/locale' \
    'MC_MAGPIE_HW_DB=${SHARUN_DIR}/share/missioncenter/hw.db' >> "$APPDIR/.env"

./quick-sharun --make-appimage
