import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]


class CollectReleaseTests(unittest.TestCase):
    def test_publishes_native_packages_appimage_and_project_sources(self):
        packages = {
            "fedora45": ".rpm",
            "opensuse-tumbleweed": ".rpm",
            "arch": ".pkg.tar.zst",
            "debian13": ".deb",
            "ubuntu26.04": ".deb",
        }
        appimage = "TaskManager-1.2.7-x86_64.AppImage"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            downloads = root / "downloads"
            output = root / "release"
            source = root / "taskmanager-1.2.7-source.tar.gz"
            source.write_bytes(b"stamped project sources")
            for distro, suffix in packages.items():
                directory = downloads / f"native-{distro}" / "ci-packages"
                directory.mkdir(parents=True)
                (directory / f"taskmanager-{distro}{suffix}").write_bytes(distro.encode())
                (directory / "build-manifest.json").write_text(json.dumps({"distro": distro}))
                (directory / "BUILD-MANIFEST.json").write_text("{}")
                (directory / "SHA256SUMS").write_text("internal checksum")
                if suffix == ".rpm":
                    (directory / f"libdrm-2.4.134-{distro}.tar.xz").write_bytes(b"libdrm sources")
                    (directory / f"libdrm-2.4.134-{distro}.tar.xz.sig").write_bytes(b"signature")

            appimage_directory = downloads / "appimage"
            appimage_directory.mkdir(parents=True)
            (appimage_directory / appimage).write_bytes(b"portable appimage")
            (appimage_directory / "build-manifest.json").write_text(
                json.dumps({"target": "appimage"})
            )

            flatpak_dir = downloads / "taskmanager-flatpak"
            flatpak_dir.mkdir()
            flatpak_name = "TaskManager-1.2.7-x86_64.flatpak"
            flatpak = flatpak_dir / flatpak_name
            flatpak.write_bytes(b"flatpak payload")

            command = [
                sys.executable,
                str(ROOT / "support/ci/collect-release.py"),
                "--downloads",
                str(downloads),
                "--output",
                str(output),
                "--version",
                "1.2.7",
                "--source-archive",
                str(source),
            ]
            subprocess.run(
                command,
                check=True,
                capture_output=True,
                text=True,
            )

            self.assertEqual(
                {path.name for path in output.iterdir()},
                {f"taskmanager-{distro}{suffix}" for distro, suffix in packages.items()}
                | {appimage, source.name, flatpak_name},
            )
            self.assertEqual((output / appimage).read_bytes(), b"portable appimage")
            self.assertEqual((output / source.name).read_bytes(), source.read_bytes())

            # Old sidecars, if present in downloaded artifacts, are not published.
            checksum = flatpak.with_name(flatpak.name + ".sha256")
            checksum.write_text("obsolete checksum")
            subprocess.run(command, check=True, capture_output=True, text=True)
            self.assertFalse((output / checksum.name).exists())

            flatpak.write_bytes(b"")
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Flatpak bundle is empty", result.stderr)
            flatpak.write_bytes(b"flatpak payload")

            # Keep the overall package count at six: the old check let a second
            # AppImage stand in for a missing native package.
            (downloads / "native-arch/ci-packages/taskmanager-arch.pkg.tar.zst").unlink()
            (appimage_directory / "TaskManager-extra-x86_64.AppImage").write_bytes(b"duplicate")
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("expected exactly one AppImage, found 2", result.stderr)


if __name__ == "__main__":
    unittest.main()
