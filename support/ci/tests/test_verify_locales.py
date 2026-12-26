# Copyright 2026 Mission Center Developers
# SPDX-License-Identifier: GPL-3.0-or-later
import importlib.util
from pathlib import Path
import shutil
import struct
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "verify-locales.py"
SPEC = importlib.util.spec_from_file_location("verify_locales", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def mo(root, language, entries, *, endian="<", plural="nplurals=2; plural=(n != 1);"):
    """Build a minimal GNU MO fixture independently of the compiler."""
    target = root / language / "LC_MESSAGES" / MODULE.DOMAIN
    target.parent.mkdir(parents=True, exist_ok=True)
    header = ("Content-Type: text/plain; charset=UTF-8\n"
              f"Language: {language}\nPlural-Forms: {plural}\n")
    encoded = sorted((key.encode(), value.encode())
                     for key, value in {"": header, **entries}.items())
    n = len(encoded)
    keys = 28
    values = keys + 8*n
    offset = values + 8*n
    key_table = []
    value_table = []
    key_blob = b""
    value_blob = b""
    for key, _ in encoded:
        key_table.append((len(key), offset + len(key_blob)))
        key_blob += key + b"\0"
    offset += len(key_blob)
    for _, value in encoded:
        value_table.append((len(value), offset + len(value_blob)))
        value_blob += value + b"\0"
    target.write_bytes(struct.pack(endian+"7I", 0x950412de, 0, n, keys, values, 0, 0)
                       + b"".join(struct.pack(endian+"2I", *v)
                                  for v in key_table+value_table)
                       + key_blob + value_blob)
    return target


class VerifyLocaleTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.expected = self.root / "expected"
        self.installed = self.root / "installed"
        self.entries = {"File": "Datei", "menu\x04Open": "Öffnen",
                        "{} day\0{} days": "{} Tag\0{} Tage",
                        "menu\x04File\0Files": "Datei\0Dateien"}
        mo(self.expected, "de", self.entries)
        mo(self.expected, "en", {"File": "File"})
        mo(self.installed, "de", self.entries)
        mo(self.installed, "en", {"File": "File"})

    def test_correct_complete_catalogs(self):
        result = MODULE.verify(self.expected, self.installed, ("de", "en"))
        self.assertEqual(result["de"], {"singular": 1, "contextual": 1, "plural_forms": 4})

    def test_other_mo_byte_order_has_same_semantics(self):
        mo(self.installed, "de", self.entries, endian=">")
        self.assertIn("de", MODULE.verify(self.expected, self.installed, ("de", "en")))

    def test_missing_extra_or_corrupt_translation_rejected(self):
        variations = (
            {key: value for key, value in self.entries.items() if key != "File"},
            {**self.entries, "New": "Neu"},
            {**self.entries, "File": "Falsch"},
            {**self.entries, "{} day\0{} days": "{} Tag\0{} falsch"},
            {**self.entries, "menu\x04Open": "Falsch"},
        )
        for messages in variations:
            with self.subTest(messages=messages):
                mo(self.installed, "de", messages)
                with self.assertRaisesRegex(ValueError, "semantic mismatch"):
                    MODULE.verify(self.expected, self.installed, ("de", "en"))

    def test_wrong_plural_metadata_is_rejected(self):
        mo(self.installed, "de", self.entries, plural="nplurals=2; plural=(n > 1);")
        with self.assertRaisesRegex(ValueError, "metadata mismatch"):
            MODULE.verify(self.expected, self.installed, ("de", "en"))

    def test_corrupt_mo_is_rejected(self):
        path = self.installed / "de" / "LC_MESSAGES" / MODULE.DOMAIN
        path.write_bytes(b"not an MO")
        with self.assertRaises((OSError, EOFError, ValueError, struct.error)):
            MODULE.verify(self.expected, self.installed, ("de", "en"))

    def test_missing_and_unexpected_locale_rejected(self):
        shutil.rmtree(self.installed / "en")
        with self.assertRaisesRegex(ValueError, "locale set mismatch"):
            MODULE.verify(self.expected, self.installed, ("de", "en"))
        mo(self.installed, "fr", {})
        with self.assertRaisesRegex(ValueError, "locale set mismatch"):
            MODULE.verify(self.expected, self.installed, ("de", "en"), subset=True)

    def test_explicit_locale_filter_still_checks_required_catalogs(self):
        shutil.rmtree(self.installed / "en")
        result = MODULE.verify(self.expected, self.installed, ("de", "en"), True, ("de",))
        self.assertEqual(set(result), {"de"})
        with self.assertRaisesRegex(ValueError, "Required locales absent"):
            MODULE.verify(self.expected, self.installed, ("de", "en"), True, ("en",))

    def test_language_manifest_bijection(self):
        po = self.root / "po"
        po.mkdir()
        (po / "de.po").touch()
        (po / "en.po").touch()
        linguas = po / "LINGUAS"
        linguas.write_text("de # German\n# skipped\nen\n")
        self.assertEqual(MODULE.languages(po), ("de", "en"))
        for bad in ("de de en", "de", "de en fr", "de en .."):
            with self.subTest(linguas=bad):
                linguas.write_text(bad)
                with self.assertRaises(ValueError):
                    MODULE.languages(po)


if __name__ == "__main__":
    unittest.main()
