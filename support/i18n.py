#!/usr/bin/env python3
"""Regenerate and validate Task Manager's project-owned gettext catalogs.

The maintenance tools are pinned by the existing Nix flake. Packages still
compile ordinary .po files with their distro gettext; no build-time Python
dependency is introduced.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

try:
    import polib
except ImportError:
    raise SystemExit("Install polib or use: nix develop .#i18n")

ROOT = Path(__file__).resolve().parents[1]
APP_ID = "io.github.taskmanager.TaskManager"
GETTEXT_VERSION = "1.0"
SOURCE_DIRS = ("crates/mc-core/src", "crates/mc-ui/src", "apps/taskmanager/src")
KEYWORDS = ("n_", "i18n", "i18n_f", "ni18n_f:1,2", "pi18n:1c,2")
LOCALE = re.compile(r"[a-z]{2,3}(?:_[A-Z]{2})?")
CREATION_DATE = re.compile(r'^"POT-Creation-Date:.*\\n"$', re.MULTILINE)


class ValidationError(ValueError):
    pass


def invoke(*args, cwd=None, env=None):
    subprocess.run(args, cwd=cwd, env=env, check=True)


def tool_environment():
    env = dict(os.environ, LC_ALL="C.UTF-8", TZ="UTC")
    for tool in ("xgettext", "msgmerge", "msgfmt"):
        version = subprocess.check_output([tool, "--version"], text=True, env=env).splitlines()[0]
        if version != f"{tool} (GNU gettext-tools) {GETTEXT_VERSION}":
            raise ValidationError(
                f"Expected GNU {tool} {GETTEXT_VERSION}, found {version}; use nix develop .#i18n"
            )

    # Host AppStream installations can provide different ITS selectors for
    # developer/release prose. Use only GNU gettext's versioned rules, not a
    # mixture of host-installed AppStream files.
    gettext_bin = Path(shutil.which("xgettext")).resolve()
    share = gettext_bin.parent.parent / "share"
    candidates = [share / f"gettext-{GETTEXT_VERSION}"]
    candidates += [
        Path(part) for part in env.get("GETTEXTDATADIRS", "").split(os.pathsep) if part
    ]
    for candidate in candidates:
        if all((candidate / "its" / name).is_file()
               for name in ("metainfo.its", "metainfo.loc")):
            env["GETTEXTDATADIRS"] = str(candidate)
            break
    else:
        raise ValidationError(
            "Cannot find GNU gettext 1.0 metainfo ITS rules; use nix develop .#i18n"
        )
    return env


def rust_sources(root):
    paths = []
    for directory in SOURCE_DIRS:
        path = root / directory
        if not path.is_dir():
            raise ValidationError(f"Missing extraction source directory: {directory}")
        paths.extend(sorted(p.relative_to(root).as_posix() for p in path.rglob("*.rs")))
    if not paths:
        raise ValidationError("No Rust sources found for POT extraction")
    return paths


def extract(root, output, env):
    invoke(
        "xgettext", "--from-code=UTF-8", "--add-comments", "--package-name=taskmanager",
        "--no-git", "-o", str(output), "--language=Rust",
        *(f"--keyword={key}" for key in KEYWORDS), *rust_sources(root),
        cwd=root, env=env,
    )
    invoke(
        "xgettext", "--join-existing", "--from-code=UTF-8", "--package-name=taskmanager",
        "--no-git", "-o", str(output),
        f"data/{APP_ID}.desktop.in", f"data/{APP_ID}.metainfo.xml.in",
        cwd=root, env=env,
    )


def parse(path):
    # Fail on invalid UTF-8 rather than letting a declared legacy encoding
    # silently change the catalog. GNU msgfmt checks the syntax and header.
    path.read_text(encoding="utf-8")
    return polib.pofile(str(path), encoding="utf-8", check_for_duplicates=True)


def identity(entry):
    return entry.msgctxt, entry.msgid


def active_entries(catalog, path):
    entries = {}
    for entry in catalog:
        if entry.obsolete:
            continue
        key = identity(entry)
        if key in entries:
            raise ValidationError(f"{path}: duplicate active key {key!r}")
        entries[key] = entry
    return entries


def format_flags(entry):
    return frozenset(flag for flag in entry.flags if flag.endswith("-format"))


def contract(catalog, path):
    return {
        key: (entry.msgid_plural, format_flags(entry))
        for key, entry in active_entries(catalog, path).items()
    }


def describe_diff(actual, expected):
    missing = expected.keys() - actual.keys()
    extra = actual.keys() - expected.keys()
    changed = {key for key in expected.keys() & actual.keys() if expected[key] != actual[key]}
    fmt = lambda keys: ", ".join(repr(key) for key in sorted(keys, key=repr)[:3])
    return f"missing={len(missing)} [{fmt(missing)}], extra={len(extra)} [{fmt(extra)}], changed={len(changed)} [{fmt(changed)}]"


def languages(po):
    result = []
    for line in (po / "LINGUAS").read_text(encoding="utf-8").splitlines():
        for lang in line.partition("#")[0].split():
            if not LOCALE.fullmatch(lang) or lang == "en":
                raise ValidationError(f"Invalid catalog identifier in LINGUAS: {lang!r}")
            if lang in result:
                raise ValidationError(f"Duplicate catalog identifier in LINGUAS: {lang}")
            result.append(lang)
    if not result:
        raise ValidationError("LINGUAS is empty")
    expected = {f"{lang}.po" for lang in result}
    found = {path.name for path in po.glob("*.po") if path.is_file()}
    if expected != found:
        raise ValidationError(
            f"LINGUAS / .po mismatch: missing={sorted(expected - found)}, "
            f"unlisted={sorted(found - expected)}"
        )
    return result


def translations(entry):
    if entry.msgid_plural:
        return entry.msgstr_plural.values()
    return (entry.msgstr,)


def validate_placeholders(entry, path):
    if "rust-format" not in entry.flags:
        return
    # i18n_f/ni18n_f implement only literal {} replacement, not Rust's
    # numbered/named/escaped formatting. GNU msgfmt permits e.g. {0}; reject
    # that because it would be shown literally or cut the text at runtime.
    for source in (entry.msgid, entry.msgid_plural):
        if any(brace in source.replace("{}", "") for brace in "{}"):
            raise ValidationError(f"{path}: unsupported source format {source!r}")
    if "fuzzy" in entry.flags:
        return  # fuzzy entries are retained for review, never exported
    for value in translations(entry):
        if any(brace in value.replace("{}", "") for brace in "{}"):
            raise ValidationError(
                f"{path}: unsupported format in {entry.msgid!r}: {value!r} (use literal {{}})"
            )
    # GNU msgfmt checks arity, including grammatically valid plural forms
    # which omit an explicit number (Arabic dual, etc.).


def validate_catalog(path, lang, expected, env):
    catalog = parse(path)
    if catalog.metadata.get("Language") != lang:
        raise ValidationError(f"{path}: Language header must equal {lang!r}")
    active = active_entries(catalog, path)
    actual = contract(catalog, path)
    if actual != expected:
        raise ValidationError(
            f"{path}: active keys/plurals/format flags diverged from POT: {describe_diff(actual, expected)}"
        )
    for entry in active.values():
        validate_placeholders(entry, path)
    invoke("msgfmt", "--check", "--check-format", "-o", os.devnull, str(path), env=env)
    return catalog


def verify_preservation(before, after, path):
    """No silent change to exact-key translations or meaningful obsolete history."""
    old = active_entries(before, path)
    new = active_entries(after, path)
    for key in old.keys() & new.keys():
        a, b = old[key], new[key]
        if a.msgid_plural == b.msgid_plural and (
            a.msgstr, a.msgstr_plural, "fuzzy" in a.flags, a.tcomment
        ) != (b.msgstr, b.msgstr_plural, "fuzzy" in b.flags, b.tcomment):
            raise ValidationError(f"{path}: msgmerge changed existing translation {key!r}; review manually")
    # GNU can omit untranslated obsolete entries; preserve every historical
    # nonempty translation (including fuzzy) even after a source key is removed.
    def history(catalog):
        return {
            (identity(entry), entry.msgid_plural, entry.msgstr,
             tuple(sorted(entry.msgstr_plural.items())), "fuzzy" in entry.flags, entry.tcomment)
            for entry in catalog if any(translations(entry)) or entry.tcomment
        }
    if history(before) - history(after):
        raise ValidationError(f"{path}: msgmerge lost historical translated entries")
    for key, value in before.metadata.items():
        if key != "POT-Creation-Date" and after.metadata.get(key) != value:
            raise ValidationError(f"{path}: msgmerge changed translator metadata {key!r}")
    if before.header != after.header:
        raise ValidationError(f"{path}: msgmerge changed translator attribution/comments")


def make_pot(root, path, env):
    extract(root, path, env)
    existing = root / "po/taskmanager.pot"
    # Preserve the last meaningful template date on repeated generation. File
    # references may move even when the translation contract is unchanged.
    if existing.is_file() and contract(parse(existing), existing) == contract(parse(path), path):
        match = CREATION_DATE.search(existing.read_text(encoding="utf-8"))
        if match:
            text = path.read_text(encoding="utf-8")
            path.write_text(CREATION_DATE.sub(lambda _: match.group(), text, count=1), encoding="utf-8")


def check(root, env):
    po = root / "po"
    pot = po / "taskmanager.pot"
    langs = languages(po)
    with tempfile.TemporaryDirectory(prefix="taskmanager-i18n-check-") as temporary:
        generated = Path(temporary) / "taskmanager.pot"
        extract(root, generated, env)
        actual = contract(parse(pot), pot)
        expected = contract(parse(generated), generated)
        if actual != expected:
            raise ValidationError(
                f"Stale POT (ignore timestamps/references): {describe_diff(actual, expected)}; "
                "run python3 support/i18n.py sync"
            )
        for lang in langs:
            validate_catalog(po / f"{lang}.po", lang, expected, env)
    print(f"Validated {len(langs)} catalogs against {len(expected)} active source keys.")


def regenerate(root, env, merge):
    po = root / "po"
    # Stage on the same filesystem so replacements are atomic per file; do
    # not touch any tracked files until every catalog has passed validation.
    with tempfile.TemporaryDirectory(prefix=".i18n-stage-", dir=po) as temporary:
        stage = Path(temporary)
        pot = stage / "taskmanager.pot"
        make_pot(root, pot, env)
        expected = contract(parse(pot), pot)
        outputs = [pot]
        if merge:
            for lang in languages(po):
                previous = po / f"{lang}.po"
                candidate = stage / previous.name
                # Check source syntax too. Otherwise a malformed translator
                # edit could be silently normalized by msgmerge.
                invoke("msgfmt", "--check", "--check-format", "-o", os.devnull, str(previous), env=env)
                invoke(
                    "msgmerge", "--quiet", "--no-fuzzy-matching", "--previous",
                    "-o", str(candidate), str(previous), str(pot), env=env,
                )
                catalog = validate_catalog(candidate, lang, expected, env)
                verify_preservation(parse(previous), catalog, previous)
                outputs.append(candidate)
        changed = 0
        for candidate in outputs:
            target = po / candidate.name
            if not target.is_file() or candidate.read_bytes() != target.read_bytes():
                os.replace(candidate, target)
                changed += 1
        print(f"Refreshed {changed} file(s), {len(expected)} active source keys.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("pot", "sync", "check"))
    args = parser.parse_args()
    try:
        env = tool_environment()
        if args.command == "check":
            check(ROOT, env)
        else:
            regenerate(ROOT, env, merge=args.command == "sync")
    except (OSError, UnicodeError, ValueError, subprocess.CalledProcessError) as error:
        print(f"i18n: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
