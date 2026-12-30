#!/usr/bin/env python3
"""Verify the standalone memory-telemetry release excludes the deferred swap action.

Read-only swap counters, Python, pkexec and the existing hardware helper remain
valid. A swap-in helper can be embedded in the stripped GUI ELF, so a file-list
check alone does not prove its absence. Revisit this scoped package contract
only if the separate swap-in implementation is deliberately adopted.
"""

import argparse
import os
from pathlib import Path
import re
import sys


# Distinctive signatures of the deferred GUI action and embedded Python helper,
# not generic swap telemetry, process-memory or polkit words.
MARKERS = (
    b"Return from swap to memory",
    b"taskmanager-swap-in",
    b"class PagemapScan(ctypes.Structure)",
)
SWAP_PAYLOAD = re.compile(r"task[-_.]?manager.*(?:swap[-_.]?in|swap[-_.]?helper|return[-_.]?swap)", re.IGNORECASE)
BINARY_NAMES = {"taskmanager", "missioncenter-magpie"}


def verify(binaries, inventory):
    names = {path.name for path in binaries}
    if len(binaries) != 2 or names != BINARY_NAMES:
        raise ValueError("Expected the two installed application and daemon ELF paths")
    paths = [Path(name) for name in inventory if name]
    if not BINARY_NAMES <= {path.name for path in paths}:
        raise ValueError("Incomplete package inventory: GUI or daemon missing")
    for path in paths:
        for part in path.parts:
            if SWAP_PAYLOAD.search(part):
                raise ValueError(f"Deferred swap helper/policy found in package: {path.name}")
    for binary in binaries:
        blob = binary.read_bytes()
        if not blob.startswith(b"\x7fELF"):
            raise ValueError(f"Expected a real installed ELF, not a wrapper: {binary.name}")
        for marker in MARKERS:
            if marker in blob:
                raise ValueError(f"Deferred swap action/helper embedded in {binary.name}: {marker.decode()}")


def payload_inventory(root):
    root = root.resolve(strict=True)
    if not root.is_dir():
        raise ValueError(f"Not a package directory: {root}")
    # Walk the named package only. Inspect symlink names, but never follow
    # their targets into the host filesystem or across Nix store dependencies.
    for directory, dirs, files in os.walk(root, followlinks=False):
        for name in dirs + files:
            yield str((Path(directory) / name).relative_to(root))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--root", type=Path, help="actual extracted/installed package directory")
    source.add_argument("--inventory", type=Path, help="package-manager path list; '-' reads stdin")
    parser.add_argument("binaries", nargs=2, type=Path, metavar="ELF")
    args = parser.parse_args()
    try:
        inventory = (payload_inventory(args.root) if args.root else
                     (sys.stdin if str(args.inventory) == "-" else args.inventory.read_text().splitlines()))
        verify(args.binaries, (str(name).rstrip("\r\n") for name in inventory))
    except (OSError, ValueError) as error:
        parser.exit(1, f"Standalone package verification failed: {error}\n")
    print("Verified standalone package: no deferred swap action/helper/policy")


if __name__ == "__main__":
    main()
