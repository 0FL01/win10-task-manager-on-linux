#!/usr/bin/env python3
"""Alternating, matched steady-state baseline/candidate measurements using xtask bench-idle.

Use the SAME rebuilt xtask executable for both immutable UI/daemon pairs.
No workload changes, package installation, cache dropping, or machine tuning.
Requires the private-session prerequisites documented in perf/README.md.
"""
# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import hashlib
import json
import math
import os
import platform
from pathlib import Path
import statistics
import subprocess
import sys


SCENARIOS = ("performance/cpu", "apps, 1000 synthetic processes",
             "performance/cooling, synthetic, static fans")
VARIANTS = ("egui-wgpu", "egui-glow")
METRICS = ("UI CPU %", "daemon CPU %", "GPU mem MiB", "frames/reading",
           "UI pass p50 ms", "UI pass p95 ms")
MEMORY = ("UI final RSS / PSS", "UI maximum observed RSS / PSS",
          "daemon final RSS / PSS", "daemon maximum observed RSS / PSS")


def sha256(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def number(text):
    if text in ("n/a", "NaN"):
        return None
    n = float(text)
    if not math.isfinite(n) or n < 0:
        raise ValueError(f"Invalid numerical benchmark value {text!r}")
    return n


def parse_report(text, scenario):
    """Parse only the official xtask summary rows; fail on incomplete repeats."""
    rows = {}
    memory_rows = {}
    fields = None
    for line in text.splitlines():
        if not line.startswith("|"):
            fields = None
            continue
        cells = [x.strip() for x in line.strip("|").split("|")]
        if cells[:2] == ["scenario", "variant"]:
            fields = cells
            continue
        if not fields or all(set(c) <= {"-", ":"} for c in cells):
            continue
        if cells[0] != scenario:
            continue
        if len(cells) != len(fields):
            raise ValueError("Malformed benchmark row")
        row = dict(zip(fields, cells))
        variant = row["variant"]
        if "valid" in fields:
            if variant in rows or row["valid"] != "1/1":
                raise ValueError(f"Duplicate or invalid measurement: {scenario}/{variant}")
            missing_metrics = set(METRICS) - row.keys()
            if missing_metrics:
                raise ValueError(f"Missing summary metrics: {sorted(missing_metrics)}")
            rows[variant] = {metric: number(row[metric]) for metric in METRICS}
        elif MEMORY[0] in fields:
            if variant in memory_rows or set(MEMORY) - row.keys():
                raise ValueError(f"Duplicate or invalid memory row: {scenario}/{variant}")
            parsed = {}
            for metric in MEMORY:
                m = row[metric].split(" / ")
                if len(m) != 2:
                    raise ValueError(f"Invalid RSS/PSS pair: {row[metric]}")
                label = metric.removesuffix("RSS / PSS")
                for name, value in zip(("RSS MiB", "PSS MiB"), m):
                    parsed[label + name] = number(value)
            memory_rows[variant] = parsed
    if set(rows) != set(VARIANTS) or set(memory_rows) != set(VARIANTS):
        raise ValueError(f"Expected both renderers and their memory rows for {scenario}")
    for variant, row in rows.items():
        row.update(memory_rows[variant])
        mandatory = ["UI CPU %", "frames/reading", "UI pass p50 ms", "UI pass p95 ms",
                     "UI final RSS MiB", "UI final PSS MiB",
                     "UI maximum observed RSS MiB", "UI maximum observed PSS MiB"]
        if scenario == "performance/cpu":
            mandatory += ["daemon CPU %", "daemon final RSS MiB", "daemon final PSS MiB",
                          "daemon maximum observed RSS MiB", "daemon maximum observed PSS MiB"]
        if any(row[key] is None for key in mandatory):
            raise ValueError(f"Unexercised required metric: {scenario}/{variant}")
        if row["frames/reading"] <= 0 or row["UI pass p95 ms"] < row["UI pass p50 ms"]:
            raise ValueError(f"Invalid frame/timing statistics: {scenario}/{variant}")
    return rows


def summary(samples):
    result = []
    grouped = {}
    for sample in samples:
        key = (sample["locale"], sample["scenario"], sample["variant"])
        grouped.setdefault(key, {}).setdefault(sample["build"], []).append(sample["metrics"])
    for key, builds in sorted(grouped.items()):
        before = builds.get("baseline", [])
        after = builds.get("candidate", [])
        if not before or len(before) != len(after):
            raise ValueError(f"Unbalanced measurements: {key}")
        for metric in before[0]:
            a = [r[metric] for r in before]
            b = [r[metric] for r in after]
            ma = statistics.median(a) if all(x is not None for x in a) else None
            mb = statistics.median(b) if all(x is not None for x in b) else None
            result.append({"locale": key[0], "scenario": key[1], "variant": key[2],
                           "metric": metric, "n_per_build": len(a),
                           "baseline_median": ma, "candidate_median": mb,
                           "baseline_range": [min(a), max(a)] if ma is not None else None,
                           "candidate_range": [min(b), max(b)] if mb is not None else None,
                           "delta_percent": ((mb-ma)/ma*100 if ma and mb is not None else None)})
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xtask", type=Path, required=True, help="shared built xtask executable")
    parser.add_argument("--baseline", type=Path, required=True, help="immutable UI with sibling daemon")
    parser.add_argument("--candidate", type=Path, required=True, help="immutable UI with sibling daemon")
    parser.add_argument("--locale-root", type=Path, required=True, help="same MO tree for both builds")
    parser.add_argument("--hwdb", type=Path, help="same hardware DB for both builds; defaults to identical sibling bundle DBs")
    parser.add_argument("--locale", action="append", default=[], help="test locale; repeatable (default C.UTF-8,de_DE.UTF-8)")
    parser.add_argument("--scenario", action="append", choices=SCENARIOS,
                        help="repeatable (default first two scenarios)")
    parser.add_argument("--blocks", type=int, default=2, help="ABBA blocks, two samples/build/block")
    parser.add_argument("--warmup", type=int, default=8)
    parser.add_argument("--seconds", type=int, default=40)
    parser.add_argument("--out", type=Path, required=True, help="new directory, reports retained")
    args = parser.parse_args()
    if args.blocks < 1 or args.warmup < 1 or args.seconds < 10:
        parser.error("blocks >=1, warmup >=1, seconds >=10 required")
    if args.out.exists():
        parser.error("--out must not exist")
    args.out = args.out.resolve()
    runs = {label: path.resolve() for label, path in
            (("baseline", args.baseline), ("candidate", args.candidate))}
    if runs["baseline"] == runs["candidate"]:
        parser.error("provide separate immutable baseline and candidate binaries")
    args.xtask = args.xtask.resolve()
    args.locale_root = args.locale_root.resolve()
    binaries = {}
    for label, ui in runs.items():
        daemon = ui.parent / "missioncenter-magpie"
        if not ui.is_file() or not daemon.is_file():
            parser.error(f"{label} needs UI and matching sibling daemon")
        binaries[label] = {"ui_path": str(ui), "ui_sha256": sha256(ui),
                           "daemon_path": str(daemon), "daemon_sha256": sha256(daemon)}
    fixtures = {str(f.relative_to(args.locale_root)): sha256(f)
                for f in sorted(args.locale_root.glob("*/LC_MESSAGES/taskmanager.mo"))}
    if not fixtures:
        parser.error("locale-root has no Task Manager catalogs")
    if args.hwdb:
        hwdb = args.hwdb.resolve()
    else:
        dbs = {label: ui.parent.parent / "share/missioncenter/hw.db" for label, ui in runs.items()}
        if not all(p.is_file() for p in dbs.values()) or sha256(dbs["baseline"]) != sha256(dbs["candidate"]):
            parser.error("Provide --hwdb for a single identical hardware database")
        hwdb = dbs["baseline"]
    db_digest = sha256(hwdb)
    args.out.mkdir(parents=True)
    locales = args.locale or ("C.UTF-8", "de_DE.UTF-8")
    scenarios = args.scenario or SCENARIOS[:2]
    manifest = {"binaries": binaries, "xtask_sha256": sha256(args.xtask),
                "locale_fixture": fixtures, "locale_root": str(args.locale_root),
                "hwdb": str(hwdb), "hwdb_sha256": db_digest,
                "warmup": args.warmup, "seconds": args.seconds, "blocks": args.blocks,
                "locales": locales, "scenarios": scenarios, "order": "ABBA",
                "environment": "fixed LC_ALL, LC_MESSAGES, LANG; LANGUAGE removed; existing private bench-idle",
                "scope": "steady-state only; no language switches during measurements",
                "host": {"system": platform.system(), "kernel": platform.release(),
                         "architecture": platform.machine(), "logical_cpus": os.cpu_count()},
                "gpu_environment": {key: os.environ[key] for key in
                                    ("LIBGL_ALWAYS_SOFTWARE", "VK_DRIVER_FILES", "VK_ICD_FILENAMES",
                                     "WGPU_BACKEND", "DRI_PRIME") if key in os.environ}}
    (args.out / "manifest.json").write_text(json.dumps(manifest, indent=2)+"\n")
    samples = []
    for locale_index, locale in enumerate(locales):
        env = os.environ.copy()
        env.pop("LANGUAGE", None)
        env.update(LANG=locale, LC_ALL=locale, LC_MESSAGES=locale, RUST_LOG="warn",
                   MC_LOCALEDIR=str(args.locale_root), MC_MAGPIE_HW_DB=str(hwdb))
        for scenario_index, scenario in enumerate(scenarios):
            order = ("baseline", "candidate", "candidate", "baseline")
            for block in range(args.blocks):
                for slot, label in enumerate(order):
                    ui = runs[label]
                    if (sha256(ui) != binaries[label]["ui_sha256"]
                            or sha256(ui.parent / "missioncenter-magpie") != binaries[label]["daemon_sha256"]):
                        raise RuntimeError(f"Executable changed during experiment: {label}")
                    actual = {str(f.relative_to(args.locale_root)): sha256(f)
                              for f in args.locale_root.glob("*/LC_MESSAGES/taskmanager.mo")}
                    if actual != fixtures or sha256(hwdb) != db_digest:
                        raise RuntimeError("Locale/hardware database fixture changed during experiment")
                    basename = f"l{locale_index}-s{scenario_index}-b{block}-r{slot}-{label}"
                    report = args.out / (basename + ".md")
                    print(f"{basename}: {locale} | {scenario}", flush=True)
                    cmd = [str(args.xtask), "bench-idle", "--egui", str(ui),
                           "--warmup", str(args.warmup), "--seconds", str(args.seconds),
                           "--repeats", "1", "--only", scenario, "--out", str(report)]
                    with (args.out / (basename + ".log")).open("w") as log:
                        subprocess.run(cmd, env=env, stdout=log, stderr=subprocess.STDOUT,
                                       check=True)
                    data = parse_report(report.read_text(), scenario)
                    for variant, metrics in data.items():
                        sample = {"locale": locale, "scenario": scenario, "variant": variant,
                                  "block": block, "slot": slot, "build": label, "metrics": metrics}
                        samples.append(sample)
                        with (args.out / "samples.jsonl").open("a") as out:
                            out.write(json.dumps(sample)+"\n")
    (args.out / "summary.json").write_text(json.dumps(summary(samples), indent=2)+"\n")
    print(f"Completed matched measurements: {len(samples)} rows", flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        print(f"Benchmark failed; partial reports retained: {exc}", file=sys.stderr)
        sys.exit(1)
