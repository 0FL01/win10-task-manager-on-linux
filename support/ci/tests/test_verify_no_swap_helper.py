import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "verify-no-swap-helper.py"
spec = importlib.util.spec_from_file_location("no_swap_helper", SCRIPT)
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


class StandalonePackageTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.binaries = [self.bin / name for name in ("taskmanager", "missioncenter-magpie")]
        for binary in self.binaries:
            binary.write_bytes(b"\x7fELF:VmSwap\0/usr/bin/pkexec\0/usr/bin/python3\0taskmanager-hardware")

    def verify(self):
        checker.verify(self.binaries, checker.payload_inventory(self.root))

    def test_existing_read_only_swap_and_hardware_access_are_allowed(self):
        (self.bin / "taskmanager-hardware").touch()
        (self.root / "io.github.taskmanager.hardware.policy").touch()
        self.verify()

    def test_each_embedded_signature_is_rejected_in_either_elf(self):
        for binary in self.binaries:
            original = binary.read_bytes()
            for marker in checker.MARKERS:
                with self.subTest(binary=binary.name, marker=marker):
                    binary.write_bytes(original + marker)
                    with self.assertRaisesRegex(ValueError, "embedded"):
                        self.verify()
            binary.write_bytes(original)

    def test_helper_executable_or_policy_or_symlink_are_rejected(self):
        for name in ("taskmanager-swap-in", "io.github.taskmanager.swap_in.policy", "taskmanager-swap-helper.service"):
            with self.subTest(name=name):
                path = self.root / name
                path.symlink_to(self.bin / "taskmanager")
                with self.assertRaisesRegex(ValueError, "helper/policy"):
                    self.verify()
                path.unlink()

    def test_wrappers_and_incomplete_inventories_rejected(self):
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            checker.verify(self.binaries, ["/usr/bin/taskmanager"])
        self.binaries[0].write_text("#!/bin/sh\nexec /nix/store/taskmanager-wrapped")
        with self.assertRaisesRegex(ValueError, "not a wrapper"):
            self.verify()

    def test_stdin_package_inventory_checks_installed_binary(self):
        args = [sys.executable, str(SCRIPT), "--inventory", "-", *map(str, self.binaries)]
        paths = "/usr/bin/taskmanager\n/usr/bin/missioncenter-magpie\n"
        ok = subprocess.run(args, input=paths, capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stderr)
        bad = subprocess.run(args, input=paths + "/usr/libexec/taskmanager-swap-in\n", capture_output=True, text=True)
        self.assertEqual(bad.returncode, 1, bad.stderr)
        self.assertIn("helper/policy", bad.stderr)


if __name__ == "__main__":
    unittest.main()
