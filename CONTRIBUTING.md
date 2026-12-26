# Contributing translations

Task Manager accepts direct translation pull requests. The local gettext
catalogs in [po/](po/) are authoritative for this project. They include
translations inherited from Mission Center under the GPL, with the original
translator notices and upstream attribution retained. New Task Manager strings
are maintained here rather than submitted to Mission Center's Weblate. We do
not replace these files wholesale with an upstream export.

## Translate an existing language

1. Edit the corresponding `po/<locale>.po` file. Change `msgstr` (or
   `msgstr[n]` for plurals) and translator notes, not `msgid`, `msgctxt`,
   `msgid_plural`, source references or source format flags.
2. Keep the `Language`, encoding and `Plural-Forms` headers appropriate for
   the locale, and retain prior translator credits. Clear a `fuzzy` flag only
   after reviewing that translation. Empty and fuzzy entries are allowed:
   they fall back to source text; there is no coverage threshold for a PR.
3. For entries marked `rust-format`, the application supports literal `{}`
   placeholders only, not `{0}`, named or escaped braces. Preserve the
   argument order. Some languages have plural forms that do not require an
   explicitly rendered number; gettext validates those grammatically valid
   forms. Please do not translate units, identifiers or product names in a
   way that changes their meaning.
4. Validate before submitting the PO-only PR. The existing pinned Nix flake
   provides GNU gettext 1.0 (including Rust extraction) and Python polib:

       nix develop --no-update-lock-file .#i18n --command python3 support/i18n.py check

   Without Nix, use GNU gettext 1.0 and Python 3 with polib. Versions before 0.24 may compile the catalogs but cannot extract Rust
   strings or validate the rust-format contract; use the pinned version for
   maintenance. The check is read-only and also verifies LINGUAS.

## Add a language

Use an ISO language identifier such as `fr` or a language/region identifier
such as `pt_BR`. The English source is built in; no `en.po` is necessary.
Start from the current template:

    nix develop .#i18n
    msginit --no-translator --locale=xx -i po/taskmanager.pot -o po/xx.po

Replace `xx` with the actual locale, add it exactly once to `po/LINGUAS`,
and fill in the correct language/plural headers and translator attribution.
Run the check and exercise the real app before sending a PR.

## For developers and maintainers

Mark new user-facing source strings using the existing `mc_core::i18n` helpers.
Reuse an existing `msgid` when its meaning is identical, and use context/plural
helpers when appropriate. Keep the gettext domain `taskmanager` unchanged.

When source keys change, regenerate the template and synchronize all catalogs
in one deliberate commit:

    nix develop --no-update-lock-file .#i18n --command python3 support/i18n.py sync

The command extracts Rust, desktop and metainfo messages, then runs
`msgmerge --no-fuzzy-matching --previous` into temporary files. It checks all
catalogs before replacing any tracked file. It does not machine-translate
new entries, change an existing exact-key translation or silently discard
nonempty historical translations. Removed source entries can remain obsolete
for historical reference. Retain all translator attribution. Review the
diff, then run the nonmutating check above.

For compatibility, `cargo xtask pot` still regenerates the template only
(the same extractor). Use `sync` for normal source changes. The POT
freshness gate compares active identities, plural forms and format flags,
not generated timestamps or source line numbers. Extraction intentionally uses
GNU gettext's generic AppStream ITS rules; localized name, summary and
description remain supported, but nested developer credits and the
release changelog are not translation keys here.

Native builds continue to compile PO files through `cargo xtask mo` and
`cargo xtask install`; Flatpak, AppImage and Nix share the same catalog files.
The maintenance tools are only required for contributors and CI, not for
installing Task Manager.
