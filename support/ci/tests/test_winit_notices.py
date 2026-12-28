import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[3]
WINIT = ROOT / 'third_party/winit-0.30.13'
SOURCES = {
    'Winit-Apache-2.0.txt': WINIT / 'LICENSE',
    'Winit-BACKPORT.md': WINIT / 'BACKPORT.md',
    'Winit-W3C-NOTICE.txt': ROOT / 'packaging/licenses/Winit-W3C-NOTICE.txt',
}


class WinitNoticesTests(unittest.TestCase):
    def test_upstream_license_and_keyboard_notice(self):
        self.assertEqual(hashlib.sha256(SOURCES['Winit-Apache-2.0.txt'].read_bytes()).hexdigest(),
                         '6dc0e068dcf3a5bc8e054205b85b7720e1d49265bbc64bf515d2cf79197df69a')
        source = (WINIT / 'src/keyboard.rs').read_text(encoding='utf-8')
        start = source.index('// This file contains a substantial portion')
        end = source.index('// --------- END OF W3C SHORT NOTICE', start)
        end = source.index('\n', end) + 1
        expected = 'Verbatim notice from winit 0.30.13 src/keyboard.rs (upstream, unchanged):\n\n' + source[start:end]
        self.assertEqual(SOURCES['Winit-W3C-NOTICE.txt'].read_text(encoding='utf-8'), expected)

    def test_installed_notices_must_match_source_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            notices = Path(directory)
            command = ['bash', str(ROOT / 'support/ci/verify-winit-notices.sh'), str(notices)]
            for name, source in SOURCES.items():
                shutil.copyfile(source, notices / name)
            self.assertEqual(subprocess.run(command, capture_output=True).returncode, 0)
            for name, source in SOURCES.items():
                with self.subTest(notice=name):
                    (notices / name).write_bytes(b'truncated notice')
                    self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
                    (notices / name).unlink()
                    self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
                    shutil.copyfile(source, notices / name)

    def test_locked_crate_and_flatpak_registry_closure(self):
        packages = tomllib.loads((ROOT / 'Cargo.lock').read_text())['package']
        manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text())
        winit = [package for package in packages if package['name'] == 'winit']
        self.assertEqual(len(winit), 1)
        self.assertEqual(winit[0]['version'], '0.30.13')
        self.assertNotIn('source', winit[0])
        self.assertNotIn('checksum', winit[0])
        self.assertEqual(manifest['patch']['crates-io']['winit']['path'], 'third_party/winit-0.30.13')
        entries = json.loads((ROOT / 'flatpak/cargo-sources.json').read_text())
        archives = {entry['dest']: entry['sha256'] for entry in entries
                    if entry.get('type') == 'archive' and entry.get('dest', '').startswith('cargo/vendor/')}
        checksums = {entry['dest']: json.loads(entry['contents'])['package'] for entry in entries
                     if entry.get('type') == 'inline' and entry.get('dest-filename') == '.cargo-checksum.json'
                     and entry.get('dest', '').startswith('cargo/vendor/')}
        self.assertNotIn('cargo/vendor/winit-0.30.13', archives)
        self.assertNotIn('cargo/vendor/winit-0.30.13', checksums)
        for package in packages:
            if package.get('source', '').startswith('registry+'):
                destination = f"cargo/vendor/{package['name']}-{package['version']}"
                self.assertEqual(archives.get(destination), package['checksum'], destination)
                self.assertEqual(checksums.get(destination), package['checksum'], destination)

    def test_native_randr_runtime_dependency_is_not_left_to_ldd(self):
        deb = (ROOT / 'packaging/deb/control.in').read_text()
        arch = (ROOT / 'packaging/arch/PKGBUILD.in').read_text()
        rpm = (ROOT / 'packaging/rpm/taskmanager.spec').read_text()
        self.assertIn('libxrandr2,', deb)
        self.assertIn("'libxrandr'", arch.split('depends=', 1)[1].split('optdepends=', 1)[0])
        self.assertIn('Requires:       libXrandr2\n', rpm)
        self.assertIn('Requires:       libXrandr\n', rpm)
        nix = (ROOT / 'packaging/nix/package.nix').read_text()
        self.assertIn('libxrandr', nix.split('guiRunpath =', 1)[1].split(';', 1)[0])

    def test_arch_builder_installs_randr_before_makepkg_dependency_check(self):
        # makepkg runs as a non-root user without --syncdeps: each explicit
        # runtime dependency must be present in the toolchain before packaging.
        setup = (ROOT / 'support/ci/setup-native.sh').read_text()
        arch_setup = setup.split('    arch)\n', 1)[1].split('        ;;', 1)[0]
        install = arch_setup.split('pacman -S --needed --noconfirm', 1)[1]
        self.assertIn('libxrandr', install.split())
        dockerfile = (ROOT / 'support/ci/Dockerfile').read_text()
        self.assertIn('COPY support/ci/setup-native.sh /usr/local/bin/setup-native', dockerfile)
        self.assertIn('/usr/local/bin/setup-native "${NATIVE_DISTRO}"', dockerfile)
        workflow = (ROOT / '.github/workflows/native-release.yml').read_text()
        self.assertIn('--file support/ci/Dockerfile .', workflow)
        self.assertIn('--build-arg "NATIVE_DISTRO=$DISTRO"', workflow)

    def test_appimage_randr_resolves_extraction_root_and_runtime_soname(self):
        script = (ROOT / 'support/ci/verify-appimage.sh').read_text()
        extraction = script[script.index('extracted=$(realpath'):script.index('test -x "$extracted/AppRun"')]
        library = script[script.index('bundled_library() {'):script.index('readelf -d "$xrandr"')]
        for mode, expected in (
            ('squashfs', True), ('dwarfs', True), ('outside-root', False),
            ('dangling-soname', False), ('outside-soname', False), ('missing-soname', False),
        ):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                temporary = root / 'extract'
                temporary.mkdir()
                compatibility = temporary / 'squashfs-root'
                extracted = (compatibility if mode == 'squashfs' else
                             root / 'outside' if mode == 'outside-root' else temporary / 'AppDir')
                libraries = extracted / 'lib'
                libraries.mkdir(parents=True)
                if mode != 'squashfs':
                    compatibility.symlink_to(extracted, target_is_directory=True)
                # A fixture file is sufficient for the real path check; the
                # subsequent production readelf/loader checks require actual ELF.
                actual = libraries / 'libXrandr.so.2.2.0'
                actual.write_bytes(b'fixture')
                soname = libraries / 'libXrandr.so.2'
                if mode == 'outside-soname':
                    outside = root / 'outside-randr.so.2'
                    outside.write_bytes(b'fixture')
                    soname.symlink_to(outside)
                elif mode == 'dangling-soname':
                    soname.symlink_to('absent.so.2')
                elif mode != 'missing-soname':
                    soname.symlink_to(actual.name)
                result = subprocess.run(
                    ['bash', '-c', 'set -euo pipefail\ntmp=$1\n' + extraction + library +
                     'printf "%s\\n" "$xrandr"\n', 'verify-randr-path', str(temporary)],
                    capture_output=True, text=True,
                )
                self.assertEqual(result.returncode == 0, expected, result.stderr)
                if expected:
                    self.assertEqual(result.stdout.strip(), str(actual.resolve()))
