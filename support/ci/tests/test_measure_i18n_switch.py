# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import importlib.util
from pathlib import Path
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / "measure-i18n-switch.py"
SPEC = importlib.util.spec_from_file_location("measure_i18n_switch", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class PlanTests(unittest.TestCase):
    def plan(self):
        return {"locales": {"en": {"lang": "C"}, "de": {"lang": "de_DE.UTF-8"}},
                "start": "en", "rois": [[0, 0, 20, 20], [30, 30, 40, 40]],
                "transitions": [{"from": "en", "to": "de", "clicks": [[1, 2]]},
                                {"from": "de", "to": "en", "clicks": [[2, 1]]}]}

    def test_valid_plan(self):
        MODULE.validate_plan(self.plan())

    def test_invalid_or_noncyclic_plans(self):
        for changed in (
                {"rois": [[0, 0, 20, 20]]}, {"rois": [[0, 0, 20, 20], [1, 1, 0, 0]]},
                {"transitions": [{"from": "en", "to": "de", "clicks": [[1, 2]]}]},
                {"transitions": [{"from": "en", "to": "en", "clicks": [[1, 2]]}]},
                {"transitions": [{"from": "de", "to": "en", "clicks": [[1, 2]]}]}):
            with self.subTest(changed=changed):
                with self.assertRaises(ValueError):
                    MODULE.validate_plan({**self.plan(), **changed})

    def test_cold_reference_must_distinguish_more_than_one_label(self):
        MODULE.assert_independent_references({"en": ("a", "b"), "de": ("c", "d")})
        with self.assertRaises(ValueError):
            MODULE.assert_independent_references({"en": ("a", "b"), "de": ("c", "b")})


if __name__ == "__main__":
    unittest.main()
