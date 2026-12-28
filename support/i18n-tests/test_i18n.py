import gettext
import importlib.util
from pathlib import Path
import tempfile
import subprocess
import unittest

import polib

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("i18n", ROOT / "support/i18n.py")
i18n = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(i18n)


def metadata(lang="de"):
    return {
        "Project-Id-Version": "taskmanager",
        "Report-Msgid-Bugs-To": "",
        "POT-Creation-Date": "2026-01-01 00:00+0000",
        "PO-Revision-Date": "2026-01-02 00:00+0000",
        "Last-Translator": "Test Translator <translator@example.invalid>",
        "Language-Team": "Test localization team",
        "Language": lang,
        "MIME-Version": "1.0",
        "Content-Type": "text/plain; charset=UTF-8",
        "Content-Transfer-Encoding": "8bit",
        "Plural-Forms": "nplurals=2; plural=(n != 1);",
    }


def snapshot(po):
    return {path.name: path.read_bytes() for path in po.iterdir() if path.is_file()}


class CatalogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.env = i18n.tool_environment()

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        for directory in i18n.SOURCE_DIRS:
            (self.root / directory).mkdir(parents=True)
        self.source = self.root / i18n.SOURCE_DIRS[0] / "lib.rs"
        self.source.write_text(
            'fn labels() { i18n("Stable"); i18n("Old");\n'
            ' i18n_f("About {}", &["x"]); ni18n_f("{} year", "{} years", 2, &["2"]);\n'
            ' pi18n("GPU engine", "Copy"); }\n', encoding="utf-8"
        )
        data = self.root / "data"
        data.mkdir()
        (data / f"{i18n.APP_ID}.desktop.in").write_text(
            "[Desktop Entry]\nType=Application\nName=Task Manager\n", encoding="utf-8"
        )
        (data / f"{i18n.APP_ID}.metainfo.xml.in").write_text(
            '<component><id>io.github.taskmanager.TaskManager</id>'
            '<name>Task Manager</name><summary>Test summary</summary></component>',
            encoding="utf-8"
        )
        self.po = self.root / "po"
        self.po.mkdir()
        (self.po / "LINGUAS").write_text("de # test comment\n", encoding="utf-8")
        i18n.regenerate(self.root, self.env, merge=False)
        self.pot = self.po / "taskmanager.pot"
        self.catalog = self.po / "de.po"
        catalog = polib.POFile()
        catalog.metadata = metadata()
        catalog.header = "Copyright Test Translators"
        for e in i18n.parse(self.pot):
            catalog.append(e)
        catalog.find("Stable").msgstr = "Stabil"
        catalog.find("Old").msgstr = "Alt"
        catalog.find("Old").tcomment = "Historical translator note"
        catalog.find("Copy", msgctxt="GPU engine").msgstr = "Kopie"
        catalog.find("About {}").msgstr = "Über {}"
        catalog.find("{} year").msgstr_plural = {0: "{} Jahr", 1: "{} Jahre"}
        catalog.save(str(self.catalog))

    def edit(self, transform):
        catalog = i18n.parse(self.catalog)
        transform(catalog)
        catalog.save(str(self.catalog))

    def assert_rejected_readonly(self):
        before = snapshot(self.po)
        with self.assertRaises((ValueError, subprocess.CalledProcessError)):
            i18n.check(self.root, self.env)
        self.assertEqual(before, snapshot(self.po))

    def test_check_readonly_context_plural_and_format_extraction(self):
        self.assertIsNotNone(i18n.parse(self.pot).find("Copy", msgctxt="GPU engine"))
        self.assertEqual(i18n.parse(self.pot).find("{} year").msgid_plural, "{} years")
        self.assertIn("rust-format", i18n.parse(self.pot).find("About {}").flags)
        before = snapshot(self.po)
        i18n.check(self.root, self.env)
        self.assertEqual(before, snapshot(self.po))
        # Line references, comments and POT timestamp are not the semantic key.
        self.source.write_text("\n// harmless reference drift\n" + self.source.read_text())
        i18n.check(self.root, self.env)
        self.assertEqual(before, snapshot(self.po))

    def test_stale_source_and_sync_preserves_exact_and_obsolete_translation(self):
        self.edit(lambda c: c.find("About {}").flags.append("fuzzy"))
        self.source.write_text(self.source.read_text().replace('i18n("Old")', 'i18n("New")'))
        self.assert_rejected_readonly()
        i18n.regenerate(self.root, self.env, merge=True)
        i18n.check(self.root, self.env)
        actual = i18n.parse(self.catalog)
        self.assertEqual(actual.find("Stable").msgstr, "Stabil")
        self.assertEqual(actual.find("About {}").msgstr, "Über {}")
        self.assertIn("fuzzy", actual.find("About {}").flags)
        self.assertEqual(actual.find("New").msgstr, "")
        self.assertEqual(
            [(e.msgid, e.msgstr, e.tcomment) for e in actual.obsolete_entries()],
            [("Old", "Alt", "Historical translator note")],
        )
        self.assertEqual(actual.metadata["Last-Translator"], metadata()["Last-Translator"])
        self.assertEqual(actual.header, "Copyright Test Translators")
        before = snapshot(self.po)
        i18n.regenerate(self.root, self.env, merge=True)
        self.assertEqual(before, snapshot(self.po))

    def test_missing_and_extra_catalog_keys(self):
        original = self.catalog.read_bytes()
        self.edit(lambda c: c.remove(c.find("Stable")))
        self.assert_rejected_readonly()
        self.catalog.write_bytes(original)
        self.edit(lambda c: c.append(polib.POEntry(msgid="Unused", msgstr="Unbenutzt")))
        self.assert_rejected_readonly()

    def test_context_plural_and_format_flag_changes(self):
        original = self.catalog.read_bytes()
        for transform in (
            lambda c: setattr(c.find("Copy", msgctxt="GPU engine"), "msgctxt", "other"),
            lambda c: setattr(c.find("{} year"), "msgid_plural", "{} years changed"),
            lambda c: setattr(c.find("About {}"), "flags", []),
        ):
            self.catalog.write_bytes(original)
            self.edit(transform)
            self.assert_rejected_readonly()

    def test_duplicate_key_and_wrong_language(self):
        original = self.catalog.read_bytes()
        self.edit(lambda c: c.metadata.update(Language="fr"))
        self.assert_rejected_readonly()
        self.catalog.write_bytes(original)
        self.catalog.write_bytes(original + b'\nmsgid "Stable"\nmsgstr "Doppel"\n')
        self.assert_rejected_readonly()

    def test_bad_placeholders_numbered_named_escaped_missing_extra(self):
        original = self.catalog.read_bytes()
        for bad in ["Über {0}", "Über {name}", "Über {{}}", "Über", "Über {} {}"]:
            with self.subTest(bad=bad):
                self.catalog.write_bytes(original)
                self.edit(lambda c: setattr(c.find("About {}"), "msgstr", bad))
                self.assert_rejected_readonly()

    def test_failed_merge_leaves_every_catalog_unchanged(self):
        original = self.catalog.read_bytes()
        self.source.write_text(self.source.read_text().replace('i18n("Old")', 'i18n("New")'))
        for malformed in ("Über {} {}", "Über {0}"):
            self.catalog.write_bytes(original)
            self.edit(lambda c: setattr(c.find("About {}"), "msgstr", malformed))
            before = snapshot(self.po)
            with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                i18n.regenerate(self.root, self.env, merge=True)
            self.assertEqual(before, snapshot(self.po))

    def test_arabic_implicit_numbers_and_bad_plural_index(self):
        source = polib.POFile()
        source.metadata = metadata("ar")
        source.metadata["Plural-Forms"] = (
            "nplurals=6; plural=n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : "
            "n%100>=3 && n%100<=10 ? 3 : n%100>=11 ? 4 : 5;"
        )
        e = polib.POEntry(
            msgid="{} year", msgid_plural="{} years", flags=["rust-format"],
            msgstr_plural={0: "لا سنة", 1: "سنة", 2: "سنتان", 3: "{} سنين",
                           4: "{} سنة", 5: "{} سنة"},
        )
        source.append(e)
        path = self.po / "ar.po"
        source.save(str(path))
        expected = i18n.contract(source, path)
        i18n.validate_catalog(path, "ar", expected, self.env)
        e.msgstr_plural[3] = "سنين"
        source.save(str(path))
        with self.assertRaises(subprocess.CalledProcessError):
            i18n.validate_catalog(path, "ar", expected, self.env)

    def test_linguas_missing_duplicate_unlisted_and_traversal(self):
        for bad in ["", "de de\n", "de ../ru\n", "de ru.UTF-8\n", "de pt_br\n", "de ru\n"]:
            with self.subTest(bad=bad):
                (self.po / "LINGUAS").write_text(bad)
                self.assert_rejected_readonly()
        (self.po / "LINGUAS").write_text("de\n")
        (self.po / "ru.po").write_text("not a catalog")
        self.assert_rejected_readonly()


class PerformanceTranslationTests(unittest.TestCase):
    def test_frequency_transfer_and_rotational_speed_have_separate_messages(self):
        # Extract the real sources, not a synthetic PO, to catch accidental
        # reuse of the historical fan-only msgid by the CPU or memory panels.
        env = i18n.tool_environment()
        with tempfile.TemporaryDirectory() as temporary:
            pot = Path(temporary) / "taskmanager.pot"
            i18n.extract(ROOT, pot, env)
            catalog = i18n.parse(pot)
        expected = {
            "Maximum speed:": {"fan.rs"},
            "Maximum frequency:": {"cpu.rs"},
            "Peak transfer rate:": {"memory.rs", "mem_slots.rs"},
        }
        for key, filenames in expected.items():
            entry = catalog.find(key)
            self.assertIsNotNone(entry, key)
            self.assertEqual({Path(path).name for path, _ in entry.occurrences}, filenames)

    def test_previously_complete_locales_compile_new_performance_labels(self):
        # A specific regression test for these introduced keys, not a
        # general coverage requirement for partial/contributor locales.
        languages = "de ru fr es it pt pt_BR nl pl uk tr zh zh_TW ja ko id vi".split()
        keys = (
            "Maximum speed:", "Maximum frequency:", "Peak transfer rate:",
            "Current speed:", "{} Mbps", "Channel:", "PHY RX:", "PHY TX:",
        )
        env = i18n.tool_environment()
        with tempfile.TemporaryDirectory() as temporary:
            mo = Path(temporary) / "taskmanager.mo"
            for language in languages:
                with self.subTest(language=language):
                    path = ROOT / "po" / f"{language}.po"
                    po = i18n.parse(path)
                    subprocess.run(
                        ["msgfmt", "--check", "--check-format", "-o", str(mo), str(path)],
                        check=True,
                        env=env,
                    )
                    with mo.open("rb") as stream:
                        catalog = gettext.GNUTranslations(stream)
                    for key in keys:
                        entry = po.find(key)
                        self.assertTrue(entry.translated(), (language, key))
                        self.assertEqual(catalog.gettext(key), entry.msgstr)
                    # These have different dimensions and must not silently
                    # share a rotational-speed translation.
                    self.assertEqual(len({catalog.gettext(key) for key in keys[:3]}), 3)
                    self.assertEqual(catalog.gettext("{} Mbps").count("{}"), 1)
                    self.assertNotEqual(catalog.gettext("PHY RX:"), catalog.gettext("PHY TX:"))


if __name__ == "__main__":
    unittest.main()
