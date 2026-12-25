#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Exercise the compiled Magpie build.rs against controlled negative inputs.
# Run after Cargo has compiled the build script, inside its normal build environment.
set -euo pipefail

if [[ $# != 3 ]]; then
    echo "Usage: $0 BUILD_SCRIPT PLATFORM_LINUX_DIR VERIFIED_NVTOP_ARCHIVE" >&2
    exit 2
fi
build_script=$(realpath "$1")
manifest_dir=$(realpath "$2")
archive=$(realpath "$3")
test -x "$build_script"
test -s "$archive"
test -f "$manifest_dir/3rdparty/nvtop/nvtop.json"

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

# Always remove ambient packager inputs. Run only negative cases: they must
# terminate before C compilation or pkg-config, not pass due to missing tools.
expect_failure() {
    local label=$1 expected=$2 out=$3 source=$4
    shift 4
    mkdir -p "$out"
    if env -u MC_NVTOP_ARCHIVE -u MC_NVTOP_SOURCE_DIR \
        CARGO_MANIFEST_DIR="$source" OUT_DIR="$out" \
        "$@" "$build_script" >"$work/$label.log" 2>&1; then
        echo "FAIL: $label unexpectedly succeeded" >&2
        exit 1
    fi
    if ! grep -Fq "$expected" "$work/$label.log"; then
        echo "FAIL: $label did not fail for the expected reason: $expected" >&2
        tail -n 40 "$work/$label.log" >&2
        exit 1
    fi
    printf 'PASS: %s\n' "$label"
}

# An existing cache and extraction must never override an explicitly supplied
# missing archive. Also verifies that stale extracted directories are not hits.
readarray -t cache_names < <(python3 - "$manifest_dir/3rdparty/nvtop/nvtop.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    m = json.load(f)
print(m["source-url"].rsplit("/", 1)[1])
print(m["directory"])
PY
)
mkdir -p "$work/cache/out/archive-cache" "$work/cache/out/native/${cache_names[1]}"
cp -- "$archive" "$work/cache/out/archive-cache/${cache_names[0]}"
expect_failure missing_archive 'No such file or directory' "$work/cache/out" "$manifest_dir" \
    "MC_NVTOP_ARCHIVE=$work/not-present.tar.gz"

printf 'not a valid NVTOP archive\n' > "$work/corrupt.tar.gz"
expect_failure corrupt_archive 'Checksum validation failed!' "$work/corrupt/out" "$manifest_dir" \
    "MC_NVTOP_ARCHIVE=$work/corrupt.tar.gz"

mkdir -p "$work/incomplete"
expect_failure conflicting_inputs 'MC_NVTOP_ARCHIVE and MC_NVTOP_SOURCE_DIR are mutually exclusive' \
    "$work/conflict/out" "$manifest_dir" "MC_NVTOP_ARCHIVE=$archive" "MC_NVTOP_SOURCE_DIR=$work/incomplete"
expect_failure incomplete_source 'Missing NVTOP source file src/get_process_info_linux.c' \
    "$work/incomplete-source/out" "$manifest_dir" "MC_NVTOP_SOURCE_DIR=$work/incomplete"

# Deliberately break a manifest-listed patch in a separate fixture. A correct
# build script must propagate its nonzero exit, never report successful prep.
mkdir -p "$work/broken/3rdparty"
cp -r -- "$manifest_dir/3rdparty/nvtop" "$work/broken/3rdparty/"
chmod -R u+w "$work/broken/3rdparty/nvtop"
first_patch=$(python3 - "$work/broken/3rdparty/nvtop/nvtop.json" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    print(json.load(f)["patches"][0])
PY
)
printf 'not a patch\n' > "$work/broken/3rdparty/nvtop/$first_patch"
expect_failure malformed_patch "Failed to apply NVTOP patch $first_patch" \
    "$work/broken/out" "$work/broken" "MC_NVTOP_ARCHIVE=$archive"

# Previous failed partial extraction in the same OUT_DIR may not bypass a
# subsequent bad authoritative archive. This is the regression old cache logic
# would miss after ignoring patch errors.
expect_failure failed_retry_rechecks_archive 'Checksum validation failed!' \
    "$work/broken/out" "$manifest_dir" "MC_NVTOP_ARCHIVE=$work/corrupt.tar.gz"

echo 'All six NVTOP input-contract negative cases rejected as expected.'
