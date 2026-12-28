#!/usr/bin/env bash
# Verify notices in the actual distributed package, not just the build tree.
set -euo pipefail
if [[ $# != 1 ]]; then
    printf 'Usage: %s INSTALLED_NOTICE_DIR\n' "${0##*/}" >&2
    exit 2
fi
root=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
notice_dir=$1
python3 - "$root" "$notice_dir" <<'PYTHON'
from pathlib import Path
import sys

root, notices = map(Path, sys.argv[1:])
for source, name in (
    ('third_party/winit-0.30.13/LICENSE', 'Winit-Apache-2.0.txt'),
    ('third_party/winit-0.30.13/BACKPORT.md', 'Winit-BACKPORT.md'),
    ('packaging/licenses/Winit-W3C-NOTICE.txt', 'Winit-W3C-NOTICE.txt'),
):
    expected = (root / source).read_bytes()
    if not expected or (notices / name).read_bytes() != expected:
        raise SystemExit(f'Bundled Winit notice mismatch: {name}')
print('Verified bundled Winit license and provenance')
PYTHON
