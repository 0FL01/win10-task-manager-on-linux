#!/usr/bin/env python3
# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
"""Owned process page-in test; MADV_PAGEOUT targets only the fixture mapping.

The real swap cases skip when the kernel cannot page out the fixture (e.g. CI without swap)."""
import importlib.machinery
import importlib.util
import os
from pathlib import Path
import subprocess
import select
import time
import sys
import unittest
from unittest.mock import patch, MagicMock
import threading

HELPER = Path(__file__).with_name("taskmanager-swap-in")
LOADER = importlib.machinery.SourceFileLoader("swap_in", str(HELPER))
SPEC = importlib.util.spec_from_loader("swap_in", LOADER)
swap_in = importlib.util.module_from_spec(SPEC)
sys.dont_write_bytecode = True
LOADER.exec_module(swap_in)

SIZE_MB = 96
SHARED_MB = 20
VICTIM = f"""
import ctypes, mmap, os, time
lib = ctypes.CDLL(None, use_errno=True)
lib.prctl(0x59616d61, ctypes.c_ulong(-1), 0, 0, 0)  # PR_SET_PTRACER on this fixture
data = mmap.mmap(-1, {SIZE_MB} << 20, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
data[::4096] = b"x" * (len(data) // 4096)
# Keep a large untouched virtual range without reserving physical/commit memory.
# PROT_NONE works on Linux Python 3.12 too, where MAP_NORESERVE is not exported.
reserve = mmap.mmap(-1, 4 << 30, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS, prot=0)
shared = mmap.mmap(-1, {SHARED_MB} << 20)
shared.write(b"x" * ({SHARED_MB} << 20))
addr = ctypes.addressof(ctypes.c_char.from_buffer(data))
rc = lib.madvise(ctypes.c_void_p(addr), ctypes.c_size_t(len(data)), 21)  # MADV_PAGEOUT
print(os.getpid(), rc, flush=True)
time.sleep(120)
"""


class Helper:
    def __init__(self, reserve=0):
        self.process = subprocess.Popen([sys.executable, "-I", HELPER, str(reserve)], text=True,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        assert self.process.stdout.readline() == "ready\n"

    def load(self, *targets):
        targets = " ".join(f"{pid}:{ticks}" for pid, ticks in targets)
        self.process.stdin.write(f"load {targets}\n")
        self.process.stdin.flush()
        for line in self.process.stdout:
            if not line.startswith("progress "):
                return line.split()
        raise AssertionError("the helper ended")

    def close(self):
        self.process.stdin.close()
        code = self.process.wait(5)
        self.process.stdout.close()
        return code


class Parsing(unittest.TestCase):
    def test_only_mappings_with_swap_are_taken(self):
        smaps = (b"7f00-8f00 rw-p 00000000 00:00 0 \nSize: 4 kB\nSwap:      0 kB\nSwapPss: 0 kB\n"
                 b"9f00-af00 rw-s 00001000 00:01 5 /memfd:x\xff (deleted)\n"
                 b"Swap:     12 kB\nSwapPss: 12 kB\n")
        self.assertEqual(list(swap_in.swapped_mappings(smaps)), [])
        private = smaps.replace(b"rw-s", b"rw-p")
        self.assertEqual(list(swap_in.swapped_mappings(private)), [(0x9f00, 0xaf00, 0x1000, False)])

    def test_input_end_stops_the_helper(self):
        self.assertEqual(Helper().close(), 0)

    def test_gpu_operations_are_not_authorized_by_swap_helper(self):
        # The swap helper accepts one bounded load only; no global reclaim or
        # privileged fdinfo inventory, even if a caller sends such commands.
        for command in ("owners", "release-gpu-pool"):
            helper = Helper()
            try:
                helper.process.stdin.write(command + "\n")
                helper.process.stdin.flush()
                self.assertTrue(select.select([helper.process.stdout], [], [], 5)[0])
                self.assertTrue(helper.process.stdout.readline().startswith("failed "))
                self.assertNotEqual(helper.process.wait(5), 0)
            finally:
                helper.close()

    def test_processes_without_swap_or_gone_finish_at_once(self):
        helper = Helper()
        # PID 1 with a foreign start time is a reused PID
        self.assertEqual(helper.load((1, 1 << 60))[0], "failed")
        helper.close()
        helper = Helper()
        self.assertEqual(helper.load()[0], "failed")
        helper.close()


    def test_targets_are_bounded_and_unique(self):
        for line in ("load", "load 1:10", "load 2:0", "load 2:10 2:10",
                     "load -2:10", "load 2:10:20",
                     "load " + " ".join(f"{pid}:1" for pid in range(2, 260))):
            with self.assertRaises(ValueError, msg=line[:64]):
                swap_in.target_list(line)
        self.assertEqual(swap_in.target_list("load 10:20"), [(10, 20)])

    def test_wrong_owner_and_protected_pid(self):
        self.assertFalse(swap_in.uid_matches(b"Uid:  1000 0 0 1000\n", 1000))
        self.assertTrue(swap_in.uid_matches(b"Uid:  1000 1000 1000 1000\n", 1000))
        with self.assertRaises(ValueError):
            swap_in.Target(1, 1, os.getuid())
        with self.assertRaises(PermissionError):
            swap_in.Target(os.getpid(), swap_in.start_ticks(os.getpid()), os.getuid() + 1)

    def test_pre_cancel_never_reads_or_plans(self):
        job = swap_in.SwapIn.__new__(swap_in.SwapIn)
        cancel = threading.Event()
        cancel.set()
        with patch.object(job, "fits", create=True) as fits:
            self.assertEqual(job.run(cancel), "cancelled")
            fits.assert_not_called()

    def test_budget_not_reclaimable_cache(self):
        values = {"memory.high": b"100", "memory.max": b"150", "memory.current": b"95"}
        with patch.object(swap_in, "read", side_effect=lambda path: values[path.rsplit("/", 1)[-1]]):
            self.assertEqual(swap_in.cgroup_room("/synthetic"), 5)
        with patch.object(swap_in, "read", side_effect=PermissionError):
            with self.assertRaises(PermissionError):
                swap_in.cgroup_room("/synthetic")

    def test_group_parent_and_root_are_checked(self):
        self.assertEqual(list(swap_in.group_dirs(b"0::/a/b\n")), [
            swap_in.CGROUP_ROOT + "/a/b", swap_in.CGROUP_ROOT + "/a", swap_in.CGROUP_ROOT])
        for record in (b"0::/a/../b\n", b"0::/../b\n", b"1:memory:/x\n"):
            with self.assertRaises(OSError):
                list(swap_in.group_dirs(record))

    def test_failed_or_short_read_does_not_advance(self):
        # All OS reads are mocked: no process memory opened.
        job = swap_in.SwapIn.__new__(swap_in.SwapIn)
        target = MagicMock()
        target.open.side_effect = [100, 101]
        job.targets = [target]
        job.before = [4096]
        job.total = 4096
        job.done = 0
        job.fits = lambda: True
        job.permits = lambda _target, _length: True
        with patch.object(swap_in, "send"), patch.object(swap_in, "read", return_value=b""), \
             patch.object(swap_in, "swapped_mappings", return_value=[(0, 4096, 0, False)]), \
             patch.object(swap_in, "swapped_ranges", return_value=[(0, 4096)]), \
             patch.object(swap_in.os, "close"), patch.object(swap_in.os, "preadv", return_value=0):
            with self.assertRaises(OSError):
                job.run(threading.Event())
        self.assertEqual(job.done, 0)

    def test_group_budget_rejects_insufficient_room(self):
        job = swap_in.SwapIn.__new__(swap_in.SwapIn)
        job.reserve = 0
        target = MagicMock()
        target.directories.return_value = ["/group"]
        job.targets = [target]
        job.before = [4096]
        job.total = 4096
        with patch.object(swap_in, "available", return_value=4095):
            self.assertFalse(job.fits())
        with patch.object(swap_in, "available", return_value=8192), \
             patch.object(swap_in, "cgroup_room", return_value=4095):
            self.assertFalse(job.fits())


class RealSwap(unittest.TestCase):
    def setUp(self):
        if os.geteuid() == 0:
            self.skipTest("run the unprivileged integration as an ordinary user")
        self.victim = subprocess.Popen([sys.executable, "-c", VICTIM],
                                           stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.stop)
        self.assertTrue(select.select([self.victim.stdout], [], [], 10)[0], "fixture startup timed out")
        line = self.victim.stdout.readline()
        self.assertTrue(line, "fixture did not start")
        self.pid, rc = map(int, line.split())
        self.assertEqual(self.pid, self.victim.pid)
        if rc != 0:
            self.skipTest("MADV_PAGEOUT is unavailable")
        for _ in range(50):
            self.before = swap_in.swapped(self.pid)
            if self.before >= SIZE_MB // 2 << 20:
                break
            time.sleep(.1)
        if self.before < SIZE_MB // 2 << 20:
            self.skipTest("the owned fixture could not be swapped out")
        self.target = (self.pid, swap_in.start_ticks(self.pid))

    def stop(self):
        if self.victim.poll() is None:
            self.victim.terminate()
        self.victim.wait(timeout=5)
        self.victim.stdout.close()

    def assert_still_swapped(self, amount):
        # The process itself may touch a few pages meanwhile
        self.assertAlmostEqual(amount, self.before, delta=1 << 20)

    def test_swapped_memory_returns_and_reserved_space_stays_untouched(self):
        helper = Helper()
        outcome, before, after = helper.load(self.target)[1:]
        helper.close()
        self.assertEqual(outcome, "completed")
        self.assert_still_swapped(int(before))
        self.assertLess(int(after), 2 << 20)
        resident = swap_in.kb_field(swap_in.read(f"/proc/{self.pid}/status"), b"VmRSS")
        self.assertLess(resident, 2 * SIZE_MB << 20)

    def test_nothing_is_read_without_free_memory(self):
        helper = Helper(reserve=1 << 50)
        outcome, _, after = helper.load(self.target)[1:]
        helper.close()
        self.assertEqual(outcome, "low-memory")
        self.assert_still_swapped(int(after))

    def test_shared_ranges_are_not_read(self):
        mappings = list(swap_in.swapped_mappings(swap_in.read(f"/proc/{self.pid}/smaps")))
        self.assertTrue(all(not mapping[3] for mapping in mappings))
        self.assertTrue(mappings)

    def test_a_reused_pid_is_left_alone(self):
        helper = Helper()
        self.assertEqual(helper.load((self.pid, self.target[1] + 1))[0], "failed")
        helper.close()
        self.assert_still_swapped(swap_in.swapped(self.pid))


if __name__ == "__main__":
    unittest.main()
