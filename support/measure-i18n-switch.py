#!/usr/bin/env python3
"""Measure a real language-menu click through first matching localized X11 frame.

The outer command creates a new HOME/XDG boundary, private session bus and Xvfb.
Only synthetic data is shown. A JSON plan names window-relative click locations,
independently chosen static label ROIs, and cold-start locale references. Do not
reuse these timings as steady-state benchmark measurements.
"""
# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import tomllib


def validate_steps(steps):
    for step in steps:
        if not isinstance(step, dict) or len(step) != 1:
            raise ValueError("A preparation step needs one click, key or type action")
        if "click" in step:
            if len(step["click"]) != 2 or not all(isinstance(n, int) and n >= 0 for n in step["click"]):
                raise ValueError("Invalid preparation click")
        elif "key" in step:
            if step["key"] not in ("ctrl+a", "BackSpace", "Escape", "Home", "End"):
                raise ValueError("Unsupported preparation key")
        elif "type" in step:
            if not isinstance(step["type"], str) or not re.fullmatch(r"[a-zA-Z0-9_ -]{1,60}", step["type"]):
                raise ValueError("Preparation text must be a short ASCII language search")
        else:
            raise ValueError("Unknown preparation action")


def validate_plan(plan, reference_only=False):
    if not isinstance(plan.get("locales"), dict) or len(plan["locales"]) < 2:
        raise ValueError("Provide at least two locale labels and locale environments")
    if any(not re.fullmatch(r"[a-zA-Z0-9_.-]+", label) for label in plan["locales"]):
        raise ValueError("Invalid locale label")
    if any(not isinstance(value, dict) or not value.get("lang")
           for value in plan["locales"].values()):
        raise ValueError("Each locale needs lang; optional prepare_clicks")
    if any(arg != "--memory-preview" for arg in plan.get("app_args", [])):
        raise ValueError("Only --memory-preview may supplement the fixed synthetic app arguments")
    for value in plan["locales"].values():
        validate_steps(value.get("prepare_steps", []))
    source = plan.get("start")
    if source not in plan["locales"]:
        raise ValueError("Specify a known starting locale")
    rois = plan.get("rois", [])
    if not reference_only and (len(rois) < 2 or not all(
            len(box) == 4 and all(isinstance(n, int) and n >= 0 for n in box)
            and box[2] > box[0] and box[3] > box[1] for box in rois)):
        raise ValueError("Need at least two valid, independent label ROIs")
    validate_steps(plan.get("close_steps", []))
    transitions = plan.get("transitions", [])
    if reference_only:
        return
    if not transitions:
        raise ValueError("Specify at least one transition")
    for item in transitions:
        if item.get("from") != source or item.get("to") not in plan["locales"]:
            raise ValueError("Transitions must form a continuous sequence of known locales")
        if item["to"] == source:
            raise ValueError("Transition must actually change language")
        validate_steps(item.get("prepare_steps", []))
        clicks = item.get("clicks", [])
        if not clicks or not all(len(pair) == 2 and
                                 all(isinstance(n, int) and n >= 0 for n in pair)
                                 for pair in clicks):
            raise ValueError("Each transition needs window-relative clicks")
        source = item["to"]
    if source != plan["start"]:
        raise ValueError("Transition sequence must return to the start for repeated runs")


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def command(*args, capture=False, timeout=5):
    result = subprocess.run(args, check=True, timeout=timeout, text=True,
                            capture_output=capture)
    return result.stdout if capture else result


def window_geometry(window):
    data = command("xdotool", "getwindowgeometry", "--shell", window, capture=True)
    parsed = {k: int(v) for line in data.splitlines() if "=" in line
              for k, v in [line.split("=", 1)] if k in ("X", "Y", "WIDTH", "HEIGHT")}
    if set(parsed) != {"X", "Y", "WIDTH", "HEIGHT"}:
        raise RuntimeError("Cannot determine X11 window geometry")
    return parsed


def grab_box(geometry):
    from PIL import ImageGrab
    x, y = geometry["X"], geometry["Y"]
    image = ImageGrab.grab(bbox=(x, y, x+geometry["WIDTH"], y+geometry["HEIGHT"]),
                           xdisplay=os.environ["DISPLAY"])
    return image.convert("RGB")


def grab_window(window):
    return grab_box(window_geometry(window))


def region_signatures(image, rois):
    result = []
    for left, top, right, bottom in rois:
        if right > image.width or bottom > image.height:
            raise ValueError("ROI is outside the actual application window")
        data = image.crop((left, top, right, bottom)).tobytes()
        result.append(hashlib.sha256(data).hexdigest())
    return tuple(result)


def assert_independent_references(references):
    for before, source in references.items():
        for after, target in references.items():
            if before != after:
                # A stale/mixed frame must not pass merely because a single
                # label stayed unchanged. Select at least two regions that
                # genuinely distinguish each compared language.
                if sum(a != b for a, b in zip(source, target)) < 2:
                    raise ValueError(f"{before}/{after}: fewer than two changed label regions")


def click(window, pair):
    geometry = window_geometry(window)
    x, y = pair
    if x >= geometry["WIDTH"] or y >= geometry["HEIGHT"]:
        raise ValueError("Click is outside the window")
    command("xdotool", "mousemove", "--sync", "--window", window, str(x), str(y), "click", "1")


def prepare_steps(window, steps):
    for step in steps:
        if "click" in step:
            click(window, step["click"])
        elif "key" in step:
            command("xdotool", "key", "--clearmodifiers", step["key"])
        else:
            command("xdotool", "type", "--clearmodifiers", "--", step["type"])
        time.sleep(0.35)


def config_home(tag):
    return Path(os.environ["XDG_CONFIG_HOME"]) / tag


def await_config(tag, language, timeout=5):
    target = config_home(tag) / "taskmanager/config.toml"
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        try:
            if tomllib.loads(target.read_text()).get("language") == language:
                return
        except (OSError, ValueError):
            pass
        time.sleep(0.05)
    raise RuntimeError(f"Private saved config did not converge to {language!r}")


def find_window(process, pattern, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if process.poll() is not None:
            raise RuntimeError(f"UI exited before the window appeared ({process.returncode})")
        result = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", pattern],
                                capture_output=True, text=True, timeout=5)
        ids = result.stdout.split() if result.returncode == 0 else []
        if len(ids) == 1:
            return ids[0]
        if len(ids) > 1:
            raise RuntimeError(f"More than one matching application window: {ids}")
        time.sleep(0.1)
    raise RuntimeError("UI window did not appear")


def wait_stable(window, rois, timeout=12):
    until = time.monotonic()+timeout
    previous = None
    identical = 0
    while time.monotonic() < until:
        image = grab_window(window)
        signatures = region_signatures(image, rois)
        if signatures == previous:
            identical += 1
        else:
            identical = 0
        if identical >= 3:
            return image, signatures
        previous = signatures
        time.sleep(0.15)
    raise RuntimeError("Reference label ROIs did not become stable")


def proc_memory(pid, executable):
    fields = {}
    try:
        if Path(f"/proc/{pid}/exe").resolve(strict=True) != executable.resolve(strict=True):
            return {}  # wrapper PSS is not UI PSS
        for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            m = re.fullmatch(r"(Rss|Pss):\s+(\d+) kB", line)
            if m:
                fields[m[1]+"_KiB"] = int(m[2])
    except OSError:
        pass
    return fields


def close_owned(process, window):
    # Ask the app through its normal CSD window close/keyboard route. Xvfb
    # without a window manager may not deliver a close message; use bounded
    # process-group shutdown and do not claim a normal exit if that happens.
    if process.poll() is None and window is not None:
        try:
            subprocess.run(["xdotool", "windowclose", window], check=False, timeout=5,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            process.wait(3)
        except (OSError, subprocess.TimeoutExpired):
            pass
    code = process.poll()
    if code is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(4)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(4)
    return code


def launch(args, plan, locale, tag, reuse_config=None):
    value = plan["locales"][locale]
    env = os.environ.copy()
    env.update(LANG=value["lang"], LC_ALL=value["lang"], LC_MESSAGES=value["lang"],
               MC_LOCALEDIR=str(args.locale_root), RUST_LOG="warn",
               LIBGL_ALWAYS_SOFTWARE="1", WGPU_BACKEND="vulkan")
    env.pop("LANGUAGE", None)
    if value.get("language"):
        env["LANGUAGE"] = value["language"]
    argv = [str(args.app), "--synthetic", str(args.processes),
            "--renderer", args.renderer, "--stats-file", str(args.out / f"{tag}.stats")]
    if args.persist:
        private_config = config_home(reuse_config or tag)
        private_config.mkdir(exist_ok=True)
        env["XDG_CONFIG_HOME"] = str(private_config)
    else:
        argv.append("--no-config")
    if plan.get("app_args"):
        argv.extend(plan["app_args"])
    with (args.out / f"{tag}.log").open("w") as log:
        process = subprocess.Popen(argv, env=env, stdout=log, stderr=subprocess.STDOUT,
                                   start_new_session=True)
    window = None
    try:
        window = find_window(process, plan.get("window_pattern", "^Task Manager$"))
        # Wait for the first paint, not merely _NET_WM_NAME.
        time.sleep(1.0)
        for pair in value.get("prepare_clicks", []):
            click(window, pair)
            time.sleep(0.4)
        prepare_steps(window, value.get("prepare_steps", []))
        return process, window
    except BaseException:
        close_owned(process, window)
        raise


def inner(args, plan):
    # This path is entered only by the outer runner with a newly isolated
    # Xvfb DISPLAY and D-Bus address, never against someone else's desktop.
    rois = plan.get("rois", [])
    references = {}
    for locale in plan["locales"]:
        process, window = launch(args, plan, locale, f"reference-{locale}")
        try:
            if args.reference_only:
                time.sleep(1.0)
                image = grab_window(window)
                image.save(args.out / f"reference-{locale}.png")
            else:
                image, signatures = wait_stable(window, rois)
                image.save(args.out / f"reference-{locale}.png")
                references[locale] = signatures
        finally:
            close_owned(process, window)
    if args.reference_only:
        return
    assert_independent_references(references)
    (args.out / "reference-signatures.json").write_text(json.dumps(references, indent=2)+"\n")
    process, window = launch(args, plan, plan["start"], "switch")
    measurements = []
    try:
        _, initial = wait_stable(window, rois)
        if initial != references[plan["start"]]:
            raise RuntimeError("Starting UI does not match independently captured reference")
        begin_memory = proc_memory(process.pid, args.app)
        for repeat in range(args.repeats):
            for transition in plan["transitions"]:
                source, target = transition["from"], transition["to"]
                if region_signatures(grab_window(window), rois) != references[source]:
                    raise RuntimeError(f"Before transition, source view did not match {source}")
                prepare_steps(window, transition.get("prepare_steps", []))
                for pair in transition["clicks"][:-1]:
                    click(window, pair)
                    time.sleep(0.35)
                # The last click is the actual locale selection/apply action;
                # record before input dispatch, then bound visible completion by
                # the last nonmatching and first fully matching screenshot.
                geometry = window_geometry(window)
                x, y = transition["clicks"][-1]
                if x >= geometry["WIDTH"] or y >= geometry["HEIGHT"]:
                    raise ValueError("Final click is outside the window")
                command("xdotool", "mousemove", "--sync", "--window", window, str(x), str(y))
                t0 = time.monotonic_ns()
                # Avoid xdotool's default 100 ms delay, which can hide the
                # transition latency in the input-injection overhead itself.
                command("xdotool", "click", "--delay", "0", "1")
                dispatched = time.monotonic_ns()
                last_nonmatching = None
                until = t0 + int(args.timeout * 1e9)
                first = None
                while time.monotonic_ns() < until:
                    if process.poll() is not None:
                        raise RuntimeError("UI exited during language switch")
                    image = grab_box(geometry)
                    stamp = time.monotonic_ns()
                    signatures = region_signatures(image, rois)
                    if signatures == references[target]:
                        first = stamp
                        break
                    last_nonmatching = stamp
                    time.sleep(0.005)
                if first is None:
                    grab_window(window).save(args.out / f"failed-{repeat}-{source}-{target}.png")
                    raise RuntimeError(f"Timed out on {source} -> {target}; not a verified localized frame")
                image.save(args.out / f"switch-{repeat}-{source}-{target}.png")
                # Require that the first observed matching frame remains
                # matching (late/reverted locale requests must fail the trial).
                time.sleep(0.3)
                if window_geometry(window) != geometry:
                    raise RuntimeError("Window geometry changed during locale selection")
                if region_signatures(grab_box(geometry), rois) != references[target]:
                    raise RuntimeError(f"Localized frame reverted: {target}")
                if args.persist:
                    await_config("switch", plan["locales"][target]["config_id"])
                row = {"repeat": repeat, "from": source, "to": target,
                       "submit_to_input_return_ms": (dispatched-t0)/1e6,
                       "submit_to_last_nonmatching_ms": ((last_nonmatching-t0)/1e6
                                                          if last_nonmatching else None),
                       "submit_to_first_matching_ms": (first-t0)/1e6,
                       "memory": proc_memory(process.pid, args.app)}
                measurements.append(row)
                with (args.out / "switches.jsonl").open("a") as out:
                    out.write(json.dumps(row)+"\n")
        summaries = {}
        for source in plan["locales"]:
            for target in plan["locales"]:
                values = [r["submit_to_first_matching_ms"] for r in measurements
                          if r["from"] == source and r["to"] == target]
                if values:
                    summaries[f"{source}->{target}"] = {"n": len(values),
                        "median_ms": statistics.median(values), "range_ms": [min(values), max(values)]}
        final_memory = proc_memory(process.pid, args.app)
        stats = None
        if plan.get("close_steps"):
            prepare_steps(window, plan["close_steps"])
            if process.wait(timeout=10) != 0:
                raise RuntimeError("UI did not close normally")
            text = (args.out / "switch.stats").read_text()
            stats = {k: int(v) for line in text.splitlines() if "=" in line
                     for k, v in [line.split("=", 1)] if k in ("frames", "passes", "readings_applied")}
            if set(stats) != {"frames", "passes", "readings_applied"} or stats["frames"] <= 0:
                raise RuntimeError("Missing or invalid real UI run statistics")
        (args.out / "switch-summary.json").write_text(json.dumps({
            "transitions": summaries, "initial_memory": begin_memory, "final_memory": final_memory,
            "normal_exit_stats": stats,
            "measurement": "X11 screenshot-observed completion, includes input dispatch and polling delay; not scanout",
            "scope": "all preselected static label ROIs match independent cold-start target",
        }, indent=2)+"\n")
    finally:
        close_owned(process, window)
    if args.persist:
        # Keep the actual saved config, but deliberately change environment
        # locale so system-default fallback would produce a different frame.
        other = next(key for key in plan["locales"] if key != plan["start"])
        process, window = launch(args, plan, other, "restart", reuse_config="switch")
        try:
            _, current = wait_stable(window, rois)
            if current != references[plan["start"]]:
                raise RuntimeError("Explicit selected language did not survive process restart")
            (args.out / "persisted-restart.json").write_text(json.dumps({
                "environment_locale": plan["locales"][other]["lang"],
                "saved_locale": plan["locales"][plan["start"]]["config_id"],
                "matching_reference": plan["start"],
            })+"\n")
        finally:
            close_owned(process, window)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--locale-root", type=Path, required=True)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--renderer", choices=("glow", "wgpu"), default="glow")
    parser.add_argument("--processes", type=int, default=300)
    parser.add_argument("--repeats", type=int, default=10)
    parser.add_argument("--timeout", type=float, default=8)
    parser.add_argument("--persist", action="store_true",
                        help="verify writes only to disposable config and restart with a different locale")
    parser.add_argument("--reference-only", action="store_true",
                        help="capture synthetic cold locale windows for independent ROI/coordinate selection")
    parser.add_argument("--inner", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    args.app, args.locale_root, args.out, args.plan = (
        value.resolve() for value in (args.app, args.locale_root, args.out, args.plan))
    if args.repeats < 1 or args.processes < 1 or args.timeout < 1:
        parser.error("positive repeat/process counts and timeout >=1 required")
    plan = json.loads(args.plan.read_text())
    validate_plan(plan, args.reference_only)
    if args.persist:
        if args.reference_only or plan.get("app_args") or any(
                not value.get("config_id") or value["config_id"] == "system"
                for value in plan["locales"].values()):
            parser.error("--persist needs explicit config_id for each locale, no app_args/reference-only")
        if any(value.get("prepare_clicks") != plan["locales"][plan["start"]].get("prepare_clicks")
               or value.get("prepare_steps", []) != plan["locales"][plan["start"]].get("prepare_steps", [])
               for value in plan["locales"].values()):
            parser.error("--persist restart needs language-independent preparation coordinates")
    if args.inner:
        if os.environ.get("TM_PRIVATE_X11") != "1" or not os.environ.get("DISPLAY"):
            parser.error("inner mode requires the isolated runner")
        def interrupt(_signum, _frame):
            raise KeyboardInterrupt
        signal.signal(signal.SIGTERM, interrupt)
        inner(args, plan)
        return
    if args.out.exists():
        parser.error("--out must be a new directory")
    for program in ("xdotool", "xvfb-run", "Xvfb", "dbus-run-session", "xauth"):
        if not shutil.which(program):
            parser.error(f"Required program not available: {program}")
    from PIL import features
    if not features.check_feature("xcb"):
        parser.error("Pillow ImageGrab requires XCB support")
    if not args.app.is_file():
        parser.error("UI executable not found")
    if not list(args.locale_root.glob("*/LC_MESSAGES/taskmanager.mo")):
        parser.error("No Task Manager translation data")
    args.out.mkdir(parents=True)
    manifest = {"app_sha256": digest(args.app), "renderer": args.renderer, "plan": plan,
                "catalog_hashes": {str(p.relative_to(args.locale_root)): digest(p)
                                   for p in sorted(args.locale_root.glob("*/LC_MESSAGES/taskmanager.mo"))}}
    (args.out / "manifest.json").write_text(json.dumps(manifest, indent=2)+"\n")
    with tempfile.TemporaryDirectory(prefix="tm-i18n-x11-") as tmp:
        private = Path(tmp)
        env = os.environ.copy()
        for key in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS",
                    "DBUS_SESSION_BUS_PID", "DBUS_STARTER_ADDRESS", "DBUS_STARTER_BUS_TYPE",
                    "WAYLAND_SOCKET", "XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP",
                    "SESSION_MANAGER", "QT_QPA_PLATFORM", "MC_DEBUG_MAGPIE_PROCESS_SOCK",
                    "MC_MAGPIE_CONFIG_DIR"):
            env.pop(key, None)
        for key, name in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                          ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"),
                          ("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "runtime")):
            path = private / name
            path.mkdir(mode=0o700)
            env[key] = str(path)
        # Match the existing private bench-idle convention for system data.
        env.update(XDG_CONFIG_DIRS="/etc/xdg", XDG_DATA_DIRS="/usr/local/share:/usr/share",
                   TM_PRIVATE_X11="1")
        argv = [sys.executable, str(Path(__file__).resolve()), "--app", str(args.app),
                "--locale-root", str(args.locale_root), "--plan", str(args.plan),
                "--out", str(args.out), "--renderer", args.renderer,
                "--processes", str(args.processes), "--repeats", str(args.repeats),
                "--timeout", str(args.timeout), "--inner"]
        if args.reference_only:
            argv.append("--reference-only")
        if args.persist:
            argv.append("--persist")
        # Private bus before compositor, then UI. No session or display from
        # the caller's desktop is passed to the test.
        subprocess.run(["dbus-run-session", "--", "xvfb-run", "-a", "-s",
                        "-screen 0 1280x800x24 -noreset -nolisten tcp", *argv],
                       env=env, check=True)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as error:
        print(f"Language-switch measurement failed: {error}", file=sys.stderr)
        sys.exit(1)
