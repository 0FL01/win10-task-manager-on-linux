#!/usr/bin/env python3
"""Collect validated package artifacts into a flat GitHub Release payload."""

import argparse
import json
from pathlib import Path
import shutil


PACKAGE_SUFFIXES = (".rpm", ".deb", ".pkg.tar.zst", ".AppImage")
EXPECTED_PACKAGES = 6
EXPECTED_TARGETS = 6


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--downloads", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source-archive", type=Path, required=True)
    args = parser.parse_args()
    downloads = args.downloads.resolve()
    output = args.output.resolve()
    if output.exists():
        shutil.rmtree(output)
    output.mkdir(parents=True)

    packages = [path for path in downloads.rglob("*") if path.is_file() and path.name.endswith(PACKAGE_SUFFIXES)]
    if len(packages) != EXPECTED_PACKAGES:
        raise SystemExit(
            f"expected five native packages and one AppImage, found {len(packages)} total"
        )
    package_names = set()
    for package in sorted(packages):
        if package.name in package_names:
            raise SystemExit(f"duplicate package asset name: {package.name}")
        package_names.add(package.name)
        shutil.copy2(package, output / package.name)

    builds = []
    for manifest_path in sorted(downloads.rglob("build-manifest.json")):
        manifest = json.loads(manifest_path.read_text())
        builds.append(manifest)
    if len(builds) != EXPECTED_TARGETS:
        raise SystemExit(f"expected six build manifests, found {len(builds)}")
    targets = set()
    for build in builds:
        target = build.get("target") or build.get("distro")
        if not target:
            raise SystemExit(f"build manifest has no target: {build}")
        targets.add(target)
    if len(targets) != EXPECTED_TARGETS:
        raise SystemExit(f"expected six distinct build targets, found {sorted(targets)}")

    shutil.copy2(args.source_archive, output / args.source_archive.name)
    print(f"collected {len(packages)} packages into {output}")


if __name__ == "__main__":
    main()
