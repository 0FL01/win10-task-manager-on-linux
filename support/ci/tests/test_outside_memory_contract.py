from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from outside_memory_contract import verify_outside_memory


def snapshot(*, app_data=True, total=1000, gpu=None, pool=2, zram=0):
    result = {"includes_app_data": app_data,
              "mem_info": {"mem_total": total, "gpu_active": gpu,
                           "gpu_reclaim": pool, "zram_mem_used_verified": zram}}
    result["outside_memory"] = ({"gpu": gpu, "gpu_pool": pool, "zram": zram}
                                if app_data and total > 0 else None)
    return result


class OutsideMemoryContractTests(unittest.TestCase):
    def test_known_zero_and_unknown_are_distinct(self):
        full = snapshot()
        verify_outside_memory(full, settled=True)
        full["outside_memory"]["gpu"] = 0
        with self.assertRaisesRegex(ValueError, "differ"):
            verify_outside_memory(full)

    def test_startup_or_reduced_is_valid_only_without_outside_memory(self):
        for reading in (snapshot(total=0), snapshot(app_data=False)):
            with self.subTest(reading=reading):
                verify_outside_memory(reading)
                with self.assertRaisesRegex(ValueError, "settled"):
                    verify_outside_memory(reading, settled=True)
                reading["outside_memory"] = {"gpu": None, "gpu_pool": 2, "zram": 0}
                with self.assertRaisesRegex(ValueError, "must not publish"):
                    verify_outside_memory(reading)

    def test_malformed_or_missing_fields_rejected(self):
        for bad in (-1, False, "1"):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "Invalid optional"):
                verify_outside_memory(snapshot(gpu=bad))
        reading = snapshot()
        reading["outside_memory"]["zram"] = False
        with self.assertRaisesRegex(ValueError, "differ"):
            verify_outside_memory(reading)
        del reading["mem_info"]["gpu_active"]
        with self.assertRaises(KeyError):
            verify_outside_memory(reading)
