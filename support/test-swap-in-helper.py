#!/usr/bin/env python3
# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
"""Runs the swap-in helper without root on a process of our own that is pushed to swap first.

The parts that need real swap are skipped where a control group cannot be reclaimed (CI)."""
import importlib.machinery
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

HELPER = Path(__file__).with_name("taskmanager-swap-in")
LOADER = importlib.machinery.SourceFileLoader("swap_in", str(HELPER))
SPEC = importlib.util.spec_from_loader("swap_in", LOADER)
swap_in = importlib.util.module_from_spec(SPEC)
sys.dont_write_bytecode = True
LOADER.exec_module(swap_in)

SIZE_MB = 200
SHARED_MB = 20
VICTIM = f"""
import ctypes, mmap, os, time
ctypes.CDLL(None).prctl(0x59616d61, ctypes.c_ulong(-1), 0, 0, 0)  # PR_SET_PTRACER, ANY
data = bytearray(os.urandom({SIZE_MB} << 20))
reserve = mmap.mmap(-1, 4 << 30, flags=mmap.MAP_PRIVATE | mmap.MAP_NORESERVE)
shared = mmap.mmap(-1, {SHARED_MB} << 20)
shared.write(os.urandom({SHARED_MB} << 20))
print(os.getpid(), flush=True)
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
        self.assertEqual(list(swap_in.swapped_mappings(smaps)), [(0x9f00, 0xaf00, 0x1000, True)])

    def test_input_end_stops_the_helper(self):
        self.assertEqual(Helper().close(), 0)

    def test_processes_without_swap_or_gone_finish_at_once(self):
        helper = Helper()
        # PID 1 with a foreign start time is a reused PID
        self.assertEqual(helper.load((1, 1 << 60)), ["finished", "completed", "0", "0"])
        self.assertEqual(helper.load(), ["finished", "completed", "0", "0"])
        helper.close()


class GpuOwners(unittest.TestCase):
    FDINFO = ("pos:\t0\ndrm-driver:\tamdgpu\ndrm-pdev:\t0000:03:00.0\ndrm-client-id:\t%d\n"
              "drm-resident-vram:\t9 KiB\ndrm-resident-gtt:\t%d KiB\ndrm-memory-gtt:\t1 KiB\n")

    def test_resident_system_memory_is_read(self):
        self.assertEqual(swap_in.drm_client(self.FDINFO % (5, 3)), (("0000:03:00.0", "5"), 3072))
        self.assertIsNone(swap_in.drm_client("pos:\t0\n"))

    def test_no_more_than_the_allocated_is_resident(self):
        fdinfo = self.FDINFO % (5, 300) + "drm-total-vram:\t60 KiB\ndrm-total-gtt:\t40 KiB\n"
        self.assertEqual(swap_in.drm_client(fdinfo)[1], 100 << 10)

    def test_a_client_open_several_times_counts_once(self):
        with tempfile.TemporaryDirectory() as proc:
            for pid, client in ((20, 5), (3, 5), (4, 6)):
                for name in ("fd", "fdinfo"):
                    os.makedirs(f"{proc}/{pid}/{name}")
                for fd in (1, 2):
                    os.symlink("/dev/dri/renderD128", f"{proc}/{pid}/fd/{fd}")
                    with open(f"{proc}/{pid}/fdinfo/{fd}", "w") as file:
                        file.write(self.FDINFO % (client, client))
            with unittest.mock.patch.object(swap_in, "start_ticks", return_value=7):
                self.assertEqual(list(swap_in.gpu_owners(proc)), [(3, 7, 5120), (4, 7, 6144)])


class GpuPool(unittest.TestCase):
    def test_the_pool_is_read_and_released(self):
        with tempfile.TemporaryDirectory() as directory:
            meminfo, drop_caches = f"{directory}/meminfo", f"{directory}/drop_caches"
            with open(meminfo, "w") as file:
                file.write("GPUActive:   5 kB\nGPUReclaim:   7 kB\n")
            self.assertEqual(swap_in.gpu_pool(meminfo), 7 << 10)
            with (unittest.mock.patch.object(swap_in, "send") as send,
                  unittest.mock.patch.object(swap_in, "gpu_pool", side_effect=[9, 1])):
                swap_in.release_gpu_pool(drop_caches)
            send.assert_called_once_with("finished completed 9 1")
            with open(drop_caches) as file:
                self.assertEqual(file.read(), "2")


class RealSwap(unittest.TestCase):
    def setUp(self):
        try:
            self.victim = subprocess.Popen(
                ["systemd-run", "--user", "--scope", "-q", sys.executable, "-c", VICTIM],
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        except FileNotFoundError:
            self.skipTest("no systemd")
        self.addCleanup(self.stop)
        line = self.victim.stdout.readline()
        if not line:
            self.skipTest("no user control group")
        self.pid = int(line)
        try:
            with open(next(swap_in.cgroup_dirs(self.pid)) + "/memory.reclaim", "w") as file:
                file.write(f"{SIZE_MB + SHARED_MB}M")
        except OSError:
            pass  # Less was reclaimed than asked for
        self.before = swap_in.swapped(self.pid)
        if self.before < SIZE_MB // 2 << 20:
            self.skipTest("the test process could not be swapped out")
        self.target = (self.pid, swap_in.start_ticks(self.pid))

    def stop(self):
        self.victim.kill()
        self.victim.wait()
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

    def test_an_unreadable_mapping_does_not_hide_the_others(self):
        # Without root the file behind a shared mapping cannot be opened
        mappings = list(swap_in.swapped_mappings(swap_in.read(f"/proc/{self.pid}/smaps")))
        shared = [index for index, mapping in enumerate(mappings) if mapping[3]]
        if not shared or os.geteuid() == 0:
            self.skipTest("the shared memory was not swapped out, or is readable")
        self.assertLess(shared[0], len(mappings) - 1, "private mappings follow the shared one")
        job = swap_in.SwapIn([self.target], 0)
        self.addCleanup(job.close)
        self.assertIsInstance(job.error, PermissionError)
        self.assertGreater(job.total, SIZE_MB // 2 << 20)

    def test_a_reused_pid_is_left_alone(self):
        helper = Helper()
        helper.load((self.pid, self.target[1] + 1))
        helper.close()
        self.assert_still_swapped(swap_in.swapped(self.pid))


if __name__ == "__main__":
    unittest.main()
