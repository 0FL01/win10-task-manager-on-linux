#!/usr/bin/env python3
"""Collect validated package artifacts into a flat GitHub Release payload."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil


NATIVE_SUFFIXES = (".rpm", ".deb", ".pkg.tar.zst")
EXPECTED_NATIVE_PACKAGES = 5
EXPECTED_TARGETS = 6


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--downloads", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--source-archive", type=Path, required=True)
    args = parser.parse_args()
    downloads = args.downloads.resolve()
    output = args.output.resolve()
    if output.exists():
        shutil.rmtree(output)
    output.mkdir(parents=True)

    files = [path for path in downloads.rglob("*") if path.is_file()]
    appimages = [path for path in files if path.suffix.lower() == ".appimage"]
    if len(appimages) != 1:
        raise SystemExit(f"expected exactly one AppImage, found {len(appimages)}")
    native_packages = [path for path in files if path.name.endswith(NATIVE_SUFFIXES)]
    if len(native_packages) != EXPECTED_NATIVE_PACKAGES:
        raise SystemExit(f"expected five native packages, found {len(native_packages)}")
    flatpaks = [path for path in files if path.suffix.lower() == ".flatpak"]
    flatpak_name = f"TaskManager-{args.version}-x86_64.flatpak"
    if len(flatpaks) != 1 or flatpaks[0].name != flatpak_name:
        raise SystemExit(f"expected exactly one Flatpak named {flatpak_name}, found {len(flatpaks)}")
    flatpak = flatpaks[0]
    checksums = [path for path in files if path.name.endswith(".flatpak.sha256")]
    checksum = flatpak.with_name(flatpak.name + ".sha256")
    if checksums != [checksum]:
        raise SystemExit("expected exactly one matching Flatpak SHA-256 beside the bundle")
    with flatpak.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if checksum.read_text().split() != [digest, flatpak.name]:
        raise SystemExit("Flatpak SHA-256 verification failed")
    packages = native_packages + appimages + [flatpak, checksum]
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
