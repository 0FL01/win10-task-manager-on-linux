# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import importlib.util
from pathlib import Path
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / "compare-i18n-idle.py"
SPEC = importlib.util.spec_from_file_location("compare_i18n_idle", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


REPORT = """| scenario | variant | valid | UI CPU % | daemon CPU % | GPU mem MiB | frames/reading | UI pass p50 ms | UI pass p95 ms |
|---|---|---|---|---|---|---|---|---|
| performance/cpu | egui-wgpu | 1/1 | 2.01 | 30.23 | n/a | 1.01 | 2.00 | 3.00 |
| performance/cpu | egui-glow | 1/1 | 2.00 | 31.00 | n/a | 1.00 | 1.00 | 2.00 |

| scenario | variant | UI final RSS / PSS | UI maximum observed RSS / PSS | daemon final RSS / PSS | daemon maximum observed RSS / PSS |
|---|---|---|---|---|---|
| performance/cpu | egui-wgpu | 100 / 80 | 120 / 89 | 40 / 30 | 41 / 31 |
| performance/cpu | egui-glow | 90 / 70 | 91 / 72 | 42 / 32 | 44 / 35 |

### Individual memory observations
| scenario | variant | run | seconds | UI RSS MiB | UI PSS MiB | daemon RSS MiB | daemon PSS MiB |
|---|---|---|---|---|---|---|---|
| performance/cpu | egui-wgpu | 1 | 0.000 | 100 | 80 | 40 | 30 |
"""


class ComparisonTests(unittest.TestCase):
    def test_strict_report_parse(self):
        rows = MODULE.parse_report(REPORT, "performance/cpu")
        self.assertEqual(rows["egui-wgpu"]["UI CPU %"], 2.01)
        self.assertEqual(rows["egui-glow"]["UI pass p50 ms"], 1.)
        self.assertEqual(rows["egui-glow"]["UI maximum observed PSS MiB"], 72.)
        self.assertIsNone(rows["egui-wgpu"]["GPU mem MiB"])

    def test_failed_or_missing_live_measurements(self):
        for report in (REPORT.replace("1/1", "0/1"),
                       REPORT.replace("30.23", "n/a"),
                       REPORT.replace("120 / 89", "120 / n/a"),
                       REPORT.replace("1.01", "0"),
                       REPORT.replace("1.00 | 2.00 |", "4.00 | 2.00 |")):
            with self.subTest(report=report):
                with self.assertRaises(ValueError):
                    MODULE.parse_report(report, "performance/cpu")

    def test_summary_does_not_invent_zero_baseline_or_missing_data(self):
        common = {"locale": "C", "scenario": "performance/cpu", "variant": "egui-glow"}
        samples = [
            {**common, "build": "baseline", "metrics": {"peak": None, "cpu": 0.0}},
            {**common, "build": "candidate", "metrics": {"peak": 2.0, "cpu": 1.0}},
        ]
        rows = {r["metric"]: r for r in MODULE.summary(samples)}
        self.assertIsNone(rows["peak"]["baseline_median"])
        self.assertIsNone(rows["peak"]["delta_percent"])
        self.assertEqual(rows["cpu"]["baseline_median"], 0.0)
        self.assertIsNone(rows["cpu"]["delta_percent"])
        with self.assertRaises(ValueError):
            MODULE.summary(samples[:1])


if __name__ == "__main__":
    unittest.main()
