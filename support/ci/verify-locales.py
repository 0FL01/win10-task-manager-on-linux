#!/usr/bin/env python3
"""Compare installed Task Manager MO catalogs to an independently compiled source tree.

No package install or UI execution is performed. Normally require every LINGUAS
catalog; a locale-filtered installation may explicitly request subset mode.
"""
# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import gettext
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile


DOMAIN = "taskmanager.mo"
ROOT = Path(__file__).resolve().parents[2]


def languages(po_dir):
    ordered = []
    for line in (po_dir / "LINGUAS").read_text(encoding="utf-8").splitlines():
        ordered.extend(line.split("#", 1)[0].split())
    if not ordered or len(set(ordered)) != len(ordered):
        raise ValueError("LINGUAS is empty or contains duplicate languages")
    if any(not re.fullmatch(r"[a-zA-Z0-9_@.-]+", language)
           or language in (".", "..") for language in ordered):
        raise ValueError("LINGUAS contains an invalid locale directory")
    actual = {po.stem for po in po_dir.glob("*.po")}
    if set(ordered) != actual:
        raise ValueError(f"LINGUAS/PO mismatch: missing={sorted(set(ordered)-actual)}, "
                         f"extra={sorted(actual-set(ordered))}")
    return tuple(ordered)


def locale_files(root):
    return {path.parent.parent.name: path
            for path in root.glob(f"*/LC_MESSAGES/{DOMAIN}")}


def compiled_tree(po_dir, ordered, root, msgfmt):
    for language in ordered:
        out = root / language / "LC_MESSAGES" / DOMAIN
        out.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run([msgfmt, "--check", "-o", str(out), str(po_dir / f"{language}.po")],
                       check=True, timeout=30)


def catalog(path):
    if not path.is_file() or path.stat().st_size == 0:
        raise ValueError(f"Missing/empty catalog: {path}")
    with path.open("rb") as binary:
        return gettext.GNUTranslations(binary)


def compare_catalog(reference, installed, language):
    expected = catalog(reference)
    actual = catalog(installed)
    # GNUTranslations exposes lookup but not enumeration. Its parsed _catalog
    # maps include context plus plural indices; comparing the complete semantic
    # mapping is stronger than testing a handful of strings or comparing MO
    # bytes (hash tables, byte order, offsets, etc. can differ by compiler).
    # Empty msgid is the metadata header, checked separately below.
    expected_entries = {k: v for k, v in expected._catalog.items() if k != ""}
    actual_entries = {k: v for k, v in actual._catalog.items() if k != ""}
    if expected_entries != actual_entries:
        missing = expected_entries.keys() - actual_entries.keys()
        extra = actual_entries.keys() - expected_entries.keys()
        changed = sum(expected_entries[k] != actual_entries[k]
                      for k in expected_entries.keys() & actual_entries.keys())
        raise ValueError(f"{language}: catalog semantic mismatch "
                         f"(missing={len(missing)}, extra={len(extra)}, changed={changed})")
    for field in ("language", "content-type", "plural-forms"):
        # Whitespace only is normalized in the metadata syntax; do not treat
        # two different plural expressions as equivalent by a small sample.
        ev = re.sub(r"\s+", "", expected.info().get(field, ""))
        av = re.sub(r"\s+", "", actual.info().get(field, ""))
        if ev != av:
            raise ValueError(f"{language}: metadata mismatch: {field}")
    if expected.charset() != actual.charset():
        raise ValueError(f"{language}: charset mismatch")
    # Exercise the lookup interface as well as the complete map. Context is
    # encoded in GNU MO keys; plural rules come from the catalog header.
    singular = contextual = plural = 0
    for key, value in expected_entries.items():
        if isinstance(key, tuple):
            plural += 1
        elif "\x04" in key:
            context, msgid = key.split("\x04", 1)
            if actual.pgettext(context, msgid) != value:
                raise ValueError(f"{language}: contextual lookup mismatch")
            contextual += 1
        else:
            if actual.gettext(key) != value:
                raise ValueError(f"{language}: singular lookup mismatch")
            singular += 1
    numbers = (*range(201), 1000, 1001, 1000000, 1000001)
    if any(actual.plural(n) != expected.plural(n) for n in numbers):
        raise ValueError(f"{language}: plural rule mismatch")
    for plural_id in {key[0] for key in expected_entries if isinstance(key, tuple)}:
        second = "__taskmanager_plural_fallback__"
        if "\x04" in plural_id:
            context, msgid = plural_id.split("\x04", 1)
            lookup = lambda c, n: c.npgettext(context, msgid, second, n)
        else:
            lookup = lambda c, n: c.ngettext(plural_id, second, n)
        if any(lookup(expected, n) != lookup(actual, n) for n in numbers):
            raise ValueError(f"{language}: plural lookup mismatch")
    # An absent key must fall back, not map to an arbitrary translation.
    fallback = "__taskmanager_absent_test_key__"
    while fallback in expected_entries:
        fallback += "_"
    if actual.gettext(fallback) != fallback:
        raise ValueError(f"{language}: missing-key fallback mismatch")
    return {"singular": singular, "contextual": contextual, "plural_forms": plural}


def verify(expected_root, installed_root, ordered, subset=False, required=()):
    wanted = set(ordered)
    expected_files = locale_files(expected_root)
    actual_files = locale_files(installed_root)
    if set(expected_files) != wanted:
        raise ValueError("Independent reference tree does not match LINGUAS")
    if not actual_files:
        raise ValueError("No Task Manager MO files found")
    missing = wanted - actual_files.keys()
    unexpected = actual_files.keys() - wanted
    if unexpected or (missing and not subset):
        raise ValueError(f"Installed locale set mismatch: missing={sorted(missing)}, "
                         f"extra={sorted(unexpected)}")
    if set(required) - actual_files.keys():
        raise ValueError(f"Required locales absent: {sorted(set(required)-actual_files.keys())}")
    return {language: compare_catalog(expected_files[language], actual_files[language], language)
            for language in ordered if language in actual_files}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("locale_root", type=Path, help="installed share/locale directory")
    parser.add_argument("--po-dir", type=Path, default=ROOT / "po")
    parser.add_argument("--msgfmt", default="msgfmt", help="independent source compiler")
    parser.add_argument("--expected-root", type=Path,
                        help="independently compiled LINGUAS reference tree (instead of running msgfmt)")
    parser.add_argument("--subset", action="store_true",
                        help="explicitly allow a locale-filtered install (must require >0 locales)")
    parser.add_argument("--require", action="append", default=[], metavar="LANG",
                        help="locale that must be present in a filtered install; repeatable")
    args = parser.parse_args()
    if args.subset and not args.require:
        parser.error("--subset requires at least one --require LANG")
    try:
        ordered = languages(args.po_dir)
        if args.expected_root:
            if args.expected_root.resolve() == args.locale_root.resolve():
                raise ValueError("Reference and installed locale roots must differ")
            result = verify(args.expected_root, args.locale_root, ordered,
                            args.subset, args.require)
        else:
            with tempfile.TemporaryDirectory(prefix="tm-msgfmt-") as directory:
                expected = Path(directory)
                compiled_tree(args.po_dir, ordered, expected, args.msgfmt)
                result = verify(expected, args.locale_root, ordered, args.subset, args.require)
    except (OSError, EOFError, ValueError, UnicodeError, struct.error, subprocess.SubprocessError) as exc:
        parser.exit(1, f"Locale verification failed: {exc}\n")
    print(json.dumps({"locale_count": len(result), "expected_locale_count": len(ordered),
                      "subset": args.subset, "catalogs": result}, sort_keys=True))


if __name__ == "__main__":
    main()
