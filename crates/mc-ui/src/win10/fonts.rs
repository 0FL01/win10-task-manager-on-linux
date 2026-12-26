/* crates/mc-ui/src/win10/fonts.rs
 *
 * Copyright 2026 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Fonts of the Win10-style interface: the bundled Open Sans variable font (SIL OFL 1.1,
//! `assets/fonts/OFL.txt`), at its original width. The system sans-serif and egui's bundled
//! fonts follow as fallbacks for glyphs Open Sans does not cover. A selected locale can add
//! one script-aware fallback face (including a face in an installed TTC/OTC collection).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use egui::epaint::text::{FontTweak, VariationCoords};
use egui::{FontData, FontDefinitions, FontFamily};

const OPEN_SANS: &[u8] = include_bytes!("../../assets/fonts/OpenSans-Variable.ttf");

/// Named font families besides `Proportional` (= Regular) and `Monospace`.
pub const LIGHT: &str = "light";
pub const SEMILIGHT: &str = "semilight";
pub const SEMIBOLD: &str = "semibold";

pub fn family(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

/// Font files resolved off the UI thread; definitions can be prepared there too.
#[derive(Debug, Clone, Default)]
pub struct Fonts {
    /// System sans-serif and monospace, used as fallbacks only.
    pub system_sans: Option<PathBuf>,
    pub system_mono: Option<PathBuf>,
    locale_script: Option<LocaleScript>,
    locale_fallback: Option<FontSource>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FontSource {
    path: PathBuf,
    index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocaleScript {
    ChineseSimplified,
    ChineseTraditional,
    Japanese,
    Korean,
    Arabic,
    Devanagari,
}

impl LocaleScript {
    fn from_locale(locale: &str) -> Option<Self> {
        let locale = locale.split(['.', '@']).next()?.to_ascii_lowercase();
        let mut parts = locale.split(['_', '-']);
        match parts.next()? {
            "zh" => {
                if parts.any(|part| matches!(part, "tw" | "hk" | "mo" | "hant")) {
                    Some(Self::ChineseTraditional)
                } else {
                    Some(Self::ChineseSimplified)
                }
            }
            "ja" => Some(Self::Japanese),
            "ko" => Some(Self::Korean),
            "ar" => Some(Self::Arabic),
            "hi" => Some(Self::Devanagari),
            _ => None,
        }
    }

    fn fontconfig_lang(self) -> &'static str {
        match self {
            Self::ChineseSimplified => "zh-cn",
            Self::ChineseTraditional => "zh-tw",
            Self::Japanese => "ja",
            Self::Korean => "ko",
            Self::Arabic => "ar",
            Self::Devanagari => "hi",
        }
    }

    /// Cache at most one discovery (including a negative result) per supported script.
    /// This also bounds the process-lifetime font mappings when the user switches languages.
    fn discover(self) -> Option<FontSource> {
        static CACHE: [OnceLock<Option<FontSource>>; 6] = [const { OnceLock::new() }; 6];
        CACHE[self as usize]
            .get_or_init(|| {
                let lang = self.fontconfig_lang();
                let mut source = fc_match_language(lang)?;
                source.path = std::fs::canonicalize(&source.path).ok()?;
                let mut file = std::fs::File::open(&source.path).ok()?;
                if !valid_face_header(&mut file, source.index) {
                    return None;
                }
                // Validate that the selected face can be mapped outside frame processing.
                // Do not heap-copy a large collection if mapping fails.
                read_static(&source.path, false)?;
                Some(source)
            })
            .clone()
    }
}

fn fc_match(pattern: &str) -> Option<PathBuf> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(text.trim());
    // Keep the existing default font choices unchanged. The locale-specific path below
    // can use collections, with the correct face index for the requested language.
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    (path.exists() && (ext == "ttf" || ext == "otf")).then_some(path)
}

fn parse_language_match(text: &str, lang: &str) -> Option<FontSource> {
    let mut lines = text.lines();
    let path = PathBuf::from(lines.next()?);
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc") {
        return None;
    }
    // Fontconfig packs a variable font named-instance number in the high bits of FC_INDEX.
    // FontData.index is the SFNT collection face, not the named instance.
    let index = lines.next()?.parse::<u32>().ok()? & 0xFFFF;
    let languages = lines.next()?;
    // fc-match may return an unrelated default font if there is no installed match.
    // In particular, do not claim a CJK fallback when DejaVu Sans is returned.
    if !languages
        .split('|')
        .any(|entry| entry.eq_ignore_ascii_case(lang))
    {
        return None;
    }
    Some(FontSource { path, index })
}

fn fc_match_language(lang: &str) -> Option<FontSource> {
    let output = std::process::Command::new("fc-match")
        .args([
            "-f",
            r"%{file}\n%{index}\n%{lang}\n",
            &format!("sans-serif:style=Regular:lang={lang}"),
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_language_match(std::str::from_utf8(&output.stdout).ok()?, lang)
}

/// Quick sanity check of the collection index/header. Fontconfig has already inspected the
/// font; rejecting bad indices here avoids epaint's hard failure on an invalid FontData.index.
fn valid_face_header(mut file: impl Read + Seek, index: u32) -> bool {
    fn check(file: &mut (impl Read + Seek), index: u32) -> std::io::Result<bool> {
        fn sfnt_tag(tag: [u8; 4]) -> bool {
            matches!(&tag, b"OTTO" | b"true" | b"typ1" | b"\x00\x01\x00\x00")
        }
        let len = file.seek(SeekFrom::End(0))?;
        file.seek(SeekFrom::Start(0))?;
        let mut tag = [0; 4];
        file.read_exact(&mut tag)?;
        if &tag == b"ttcf" {
            file.seek(SeekFrom::Start(8))?;
            let mut field = [0; 4];
            file.read_exact(&mut field)?;
            let faces = u32::from_be_bytes(field);
            let table_end = 12_u64 + u64::from(faces) * 4;
            if index >= faces || table_end > len {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(12 + u64::from(index) * 4))?;
            file.read_exact(&mut field)?;
            let offset = u64::from(u32::from_be_bytes(field));
            if offset < table_end || offset + 12 > len {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut tag)?;
            Ok(sfnt_tag(tag))
        } else {
            Ok(index == 0 && len >= 12 && sfnt_tag(tag))
        }
    }
    check(&mut file, index).unwrap_or(false)
}

/// Maps an installed font once per process as a borrowed slice. Epaint copies owned font data
/// when building faces, so this avoids an additional heap copy of large collections. Repeated
/// language switches use the same canonical filename mapping even for different TTC faces.
/// Base sans/mono plus six fixed locale slots are bounded; the hard cap also protects against
/// repeated discoveries of changed font paths during the process lifetime.
fn read_static(path: &Path, allow_heap_copy: bool) -> Option<&'static [u8]> {
    const MAX_FILES: usize = 10;
    static FILES: Mutex<Vec<(PathBuf, &'static [u8])>> = Mutex::new(Vec::new());
    let path = std::fs::canonicalize(path).ok()?;
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, bytes)) = files.iter().find(|(p, _)| p == &path) {
        return Some(bytes);
    }
    if files.len() >= MAX_FILES {
        return None;
    }
    let file = std::fs::File::open(&path).ok()?;
    // SAFETY: font files are replaced, not rewritten in place, by package managers (as
    // fontconfig and FreeType also assume when they map them); the mapping lives until exit.
    let bytes: &'static [u8] = match unsafe { memmap2::Mmap::map(&file) } {
        Ok(map) => &Box::leak(Box::new(map))[..],
        Err(_) if allow_heap_copy => Box::leak(std::fs::read(&path).ok()?.into_boxed_slice()),
        Err(_) => return None,
    };
    files.push((path, bytes));
    Some(bytes)
}

impl Fonts {
    pub fn discover() -> Self {
        // Fixed-size parallel discovery before any rendering. Locale-specific discoveries
        // are performed separately by the locale preparation worker.
        std::thread::scope(|scope| {
            let sans = scope.spawn(|| fc_match("sans-serif:style=Regular"));
            let mono = scope.spawn(|| fc_match("monospace:style=Regular"));
            Self {
                system_sans: sans.join().unwrap_or_default(),
                system_mono: mono.join().unwrap_or_default(),
                ..Self::default()
            }
        })
    }

    /// Prepare a fallback for the effective catalog locale. Call from a startup or locale
    /// preparation worker, never from App::ui/logic. Other scripts retain the normal EN
    /// font chain and Open Sans remains the primary face for every UI weight.
    pub fn for_locale(&self, locale: &str) -> Self {
        let mut fonts = self.clone();
        fonts.locale_script = LocaleScript::from_locale(locale);
        fonts.locale_fallback = fonts.locale_script.and_then(LocaleScript::discover);
        fonts
    }

    /// Whether the locale switch can retain the current font definitions/atlas. Compare
    /// actual selected face identity, not language labels: EN/DE/FR, or two locales with
    /// the identical fallback, should not trigger another font upload.
    pub fn same_script(&self, other: &Self) -> bool {
        self.system_sans == other.system_sans
            && self.system_mono == other.system_mono
            && self.locale_fallback == other.locale_fallback
    }

    /// Does fontconfig provide the requested special-script fallback? This is not a
    /// complete text-shaping qualification; use actual UI glyph/shape tests too.
    pub fn has_locale_font(&self, locale: &str) -> bool {
        LocaleScript::from_locale(locale).is_none_or(|script| {
            self.locale_script == Some(script) && self.locale_fallback.is_some()
        })
    }

    pub fn definitions(&self) -> FontDefinitions {
        let mut fonts = FontDefinitions::default();
        let egui_proportional = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();

        fn insert(fonts: &mut FontDefinitions, name: &str, data: FontData) -> String {
            fonts.font_data.insert(name.to_owned(), Arc::new(data));
            name.to_owned()
        }

        let locale_name = self.locale_fallback.as_ref().and_then(|source| {
            let bytes = read_static(&source.path, false)?;
            let mut data = FontData::from_static(bytes);
            data.index = source.index;
            Some(insert(&mut fonts, "locale-sans", data))
        });
        let mut fallback = vec![];
        // Prioritize the requested script face over a generic system fallback for missing
        // glyphs (especially Han variants), but always leave Open Sans primary.
        fallback.extend(locale_name.iter().cloned());
        if let Some(bytes) = self
            .system_sans
            .as_deref()
            .and_then(|path| read_static(path, true))
        {
            fallback.push(insert(
                &mut fonts,
                "system-sans",
                FontData::from_static(bytes),
            ));
        }
        fallback.extend(egui_proportional);

        // Weight axis values of Regular, Light, Semilight and Semibold; the width axis stays at
        // its default 100.
        let weights = [400., 300., 350., 600.];
        let names = ["regular", LIGHT, SEMILIGHT, SEMIBOLD];
        let mut chains = vec![];
        for (name, weight) in names.iter().zip(weights) {
            let mut chain = vec![insert(
                &mut fonts,
                &format!("open-sans-{name}"),
                FontData::from_static(OPEN_SANS).tweak(FontTweak {
                    coords: VariationCoords::new([("wght", weight)]),
                    ..Default::default()
                }),
            )];
            chain.extend(fallback.iter().cloned());
            chains.push(chain);
        }

        let mut chains = chains.into_iter();
        fonts
            .families
            .insert(FontFamily::Proportional, chains.next().unwrap_or_default());
        for name in [LIGHT, SEMILIGHT, SEMIBOLD] {
            fonts
                .families
                .insert(family(name), chains.next().unwrap_or_default());
        }

        if let Some(bytes) = self
            .system_mono
            .as_deref()
            .and_then(|path| read_static(path, true))
        {
            let name = insert(&mut fonts, "system-mono", FontData::from_static(bytes));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, name);
        }
        if let Some(name) = locale_name {
            let mono = fonts.families.entry(FontFamily::Monospace).or_default();
            // Keep the monospaced primary face(s) ahead of the locale fallback.
            let position =
                (1 + usize::from(mono.first().is_some_and(|s| s == "system-mono"))).min(mono.len());
            mono.insert(position, name);
        }
        fonts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_script_from_effective_locale() {
        use LocaleScript::*;
        for (locale, expected) in [
            ("zh", Some(ChineseSimplified)),
            ("zh_CN.UTF-8", Some(ChineseSimplified)),
            ("zh-Hans-SG", Some(ChineseSimplified)),
            ("zh_TW", Some(ChineseTraditional)),
            ("zh-Hant-HK", Some(ChineseTraditional)),
            ("zh_MO", Some(ChineseTraditional)),
            ("ja_JP", Some(Japanese)),
            ("ko", Some(Korean)),
            ("ar", Some(Arabic)),
            ("hi_IN", Some(Devanagari)),
            ("de_DE", None),
            ("ru_RU", None),
            ("en", None),
            ("C", None),
        ] {
            assert_eq!(LocaleScript::from_locale(locale), expected, "{locale}");
        }
    }

    #[test]
    fn fontconfig_match_requires_language_coverage_and_preserves_face_index() {
        let font = "/usr/share/fonts/NotoSansCJK-Regular.ttc";
        let result = parse_language_match(&format!("{font}\n3\nja|zh-tw|zh-hk\n"), "zh-tw")
            .expect("matching indexed collection");
        assert_eq!(result.path, PathBuf::from(font));
        assert_eq!(result.index, 3);

        // A named variation instance in the high bits is not the collection face index.
        assert_eq!(
            parse_language_match("/font.ttc\n65539\nzh-tw\n", "zh-tw")
                .unwrap()
                .index,
            3
        );
        assert!(parse_language_match("/font.ttc\n0\nzh-cn|ja\n", "zh-tw").is_none());
        assert!(parse_language_match("/font.ttf\n0\nen|ar|fr\n", "ko").is_none());
        assert!(parse_language_match("/font.ttc\n-1\nja\n", "ja").is_none());
        assert!(parse_language_match("/font.woff\n0\nja\n", "ja").is_none());
        assert!(parse_language_match("/font.ttc\n0\n", "ja").is_none());
    }

    #[test]
    fn collection_face_header_rejects_bad_indices_and_truncation() {
        use std::io::Cursor;
        let mut bytes = vec![0_u8; 52];
        bytes[..4].copy_from_slice(b"ttcf");
        bytes[8..12].copy_from_slice(&2_u32.to_be_bytes());
        bytes[12..16].copy_from_slice(&24_u32.to_be_bytes());
        bytes[16..20].copy_from_slice(&40_u32.to_be_bytes());
        bytes[24..28].copy_from_slice(b"OTTO");
        bytes[40..44].copy_from_slice(b"\x00\x01\x00\x00");
        assert!(valid_face_header(Cursor::new(&bytes), 0));
        assert!(valid_face_header(Cursor::new(&bytes), 1));
        assert!(!valid_face_header(Cursor::new(&bytes), 2));
        assert!(!valid_face_header(Cursor::new(&bytes[..43]), 1));
        bytes[16..20].copy_from_slice(&4_u32.to_be_bytes()); // points into TTC header
        assert!(!valid_face_header(Cursor::new(&bytes), 1));
        let standalone = b"OTTO\x00\x00\x00\x00\x00\x00\x00\x00";
        assert!(valid_face_header(Cursor::new(standalone), 0));
        assert!(!valid_face_header(Cursor::new(standalone), 1));
    }

    #[test]
    fn locale_face_is_fallback_and_switches_only_when_face_changes() {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/OpenSans-Variable.ttf");
        let base = Fonts {
            system_sans: Some(path.clone()),
            system_mono: Some(path.clone()),
            ..Fonts::default()
        };
        let face = FontSource { path, index: 0 };
        let localized = Fonts {
            locale_fallback: Some(face.clone()),
            locale_script: Some(LocaleScript::Japanese),
            ..base.clone()
        };
        assert!(base.same_script(&base.for_locale("en")));
        assert!(!base.same_script(&localized));
        assert!(localized.same_script(&localized.clone()));
        let mut another_index = localized.clone();
        another_index.locale_fallback.as_mut().unwrap().index = 1;
        assert!(!localized.same_script(&another_index));
        assert!(localized.has_locale_font("ja"));
        assert!(!localized.has_locale_font("ko"));
        assert!(localized.has_locale_font("de"));

        let definitions = localized.definitions();
        for (name, family) in [
            ("regular", FontFamily::Proportional),
            (LIGHT, family(LIGHT)),
            (SEMILIGHT, family(SEMILIGHT)),
            (SEMIBOLD, family(SEMIBOLD)),
        ] {
            let chain = &definitions.families[&family];
            assert_eq!(chain[0], format!("open-sans-{name}"));
            assert_eq!(chain[1], "locale-sans");
            assert_eq!(chain[2], "system-sans");
        }
        let mono = &definitions.families[&FontFamily::Monospace];
        assert_eq!(mono[0], "system-mono");
        assert_eq!(mono[2], "locale-sans");
        let locale = &definitions.font_data["locale-sans"];
        assert_eq!(locale.index, face.index);
        assert!(matches!(locale.font, std::borrow::Cow::Borrowed(_)));
        assert_eq!(
            locale.font.as_ptr(),
            definitions.font_data["system-sans"].font.as_ptr(),
            "a file reused by different faces must use the same mapping"
        );
    }

    /// Opt in on a node with all four CJK fonts installed. Does not rely on a particular
    /// absolute path, font family, or collection ordering. Confirms epaint can parse
    /// each selected face and resolve every character in a representative localized label.
    #[test]
    #[ignore = "requires installed Chinese (both regions), Japanese and Korean system fonts"]
    fn installed_cjk_faces_have_glyphs() {
        use egui::epaint::text::{Fonts as PaintFonts, TextOptions};

        let base = Fonts::discover();
        let mut previous: Vec<(PathBuf, u32, *const u8)> = Vec::new();

        fn assert_rendered(renderer: &mut PaintFonts, family: FontFamily, sample: &str) {
            let font_id = egui::FontId::new(14.0, family);
            let galley = renderer.with_pixels_per_point(1.0).layout_no_wrap(
                sample.to_owned(),
                font_id,
                egui::Color32::WHITE,
            );
            assert_eq!(galley.rows.len(), 1);
            let row = &galley.rows[0];
            assert_eq!(row.glyphs.iter().map(|g| g.chr).collect::<String>(), sample);
            for glyph in row.glyphs.iter().filter(|g| !g.chr.is_whitespace()) {
                assert!(!glyph.uv_rect.is_nothing(), "{sample}: {:?}", glyph.chr);
                assert!(glyph.advance_width > 0.0, "{sample}: {:?}", glyph.chr);
            }
            assert!(!row.visuals.glyph_vertex_range.is_empty(), "{sample}");
            assert!(
                renderer.font_image_delta().is_some(),
                "{sample}: missing texture delta"
            );
        }

        // Negative control: the bundled Latin face really lacks Han. Test cmap membership,
        // not has_glyph(): epaint 0.36.2 compares the resolved *face* with the replacement
        // face, producing false negatives for supported characters on a single-face family.
        let mut latin_probe = FontDefinitions::empty();
        latin_probe.font_data.insert(
            "latin-only".into(),
            Arc::new(FontData::from_static(OPEN_SANS)),
        );
        latin_probe
            .families
            .insert(FontFamily::Proportional, vec!["latin-only".into()]);
        let mut latin = PaintFonts::new(TextOptions::default(), latin_probe);
        let mut latin_font = latin.fonts.font(&FontFamily::Proportional);
        assert!(latin_font.characters().contains_key(&'A'));
        assert!(!latin_font.characters().contains_key(&'任'));

        for (locale, sample) in [
            ("zh", "任务管理器"),
            ("zh_TW", "工作管理員"),
            ("ja", "タスクマネージャー"),
            ("ko", "작업 관리자"),
            ("zh", "任务管理器"),
        ] {
            let fonts = base.for_locale(locale);
            let source = fonts.locale_fallback.as_ref().expect(locale);
            let definitions = fonts.definitions();
            let data = &definitions.font_data["locale-sans"];
            assert_eq!(data.index, source.index);
            for (path, _, pointer) in &previous {
                if path == &source.path {
                    assert_eq!(*pointer, data.font.as_ptr(), "shared collection mapping");
                }
            }
            previous.push((source.path.clone(), source.index, data.font.as_ptr()));
            eprintln!(
                "{locale}: {:?} face {}",
                source.path.file_name(),
                source.index
            );
            // Single-face probe ensures other fonts cannot mask an invalid face or
            // missing glyph. Check actual cmap coverage and textured geometry.
            let mut probe = FontDefinitions::empty();
            probe.font_data.insert("locale-sans".into(), data.clone());
            probe
                .families
                .insert(FontFamily::Proportional, vec!["locale-sans".into()]);
            let mut renderer = PaintFonts::new(TextOptions::default(), probe);
            let mut face = renderer.fonts.font(&FontFamily::Proportional);
            let chars = face.characters();
            for c in sample.chars() {
                assert_eq!(
                    chars.get(&c),
                    Some(&vec!["locale-sans".to_owned()]),
                    "{locale}: unsupported {c:?}"
                );
            }
            assert!(
                !chars.contains_key(&'\u{10ffff}'),
                "{locale}: invalid scalar in cmap"
            );
            assert_rendered(&mut renderer, FontFamily::Proportional, sample);

            // The same text must also render through the actual production fallback chain,
            // not merely through an isolated face.
            let mut renderer = PaintFonts::new(TextOptions::default(), definitions);
            for family in [
                FontFamily::Proportional,
                family(LIGHT),
                family(SEMILIGHT),
                family(SEMIBOLD),
                FontFamily::Monospace,
            ] {
                let mut font = renderer.fonts.font(&family);
                let chars = font.characters();
                for c in sample.chars().filter(|c| !c.is_ascii()) {
                    assert!(
                        chars
                            .get(&c)
                            .is_some_and(|faces| faces.iter().any(|name| name == "locale-sans")),
                        "{locale}: {c:?} absent from {family:?}"
                    );
                }
                // A glyph may have been cached by an earlier family. The fresh renderer
                // for each family verifies the texture upload is generated, not reused.
                let mut fresh = PaintFonts::new(TextOptions::default(), fonts.definitions());
                assert_rendered(&mut fresh, family, sample);
            }
        }
    }

    #[test]
    fn bundled_families_use_open_sans_weights_and_preserve_fallbacks() {
        let defaults = FontDefinitions::default();
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/OpenSans-Variable.ttf");
        for fonts in [
            Fonts::default(),
            Fonts {
                system_sans: Some(path.clone()),
                system_mono: Some(path.clone()),
                ..Fonts::default()
            },
        ] {
            let definitions = fonts.definitions();
            let mut fallback = defaults.families[&FontFamily::Proportional].clone();
            if fonts.system_sans.is_some() {
                fallback.insert(0, "system-sans".into());
            }
            for (name, family, weight) in [
                ("regular", FontFamily::Proportional, 400.),
                (LIGHT, family(LIGHT), 300.),
                (SEMILIGHT, family(SEMILIGHT), 350.),
                (SEMIBOLD, family(SEMIBOLD), 600.),
            ] {
                let chain = &definitions.families[&family];
                assert_eq!(chain[0], format!("open-sans-{name}"));
                assert_eq!(&chain[1..], fallback.as_slice());
                let data = &definitions.font_data[&chain[0]];
                assert_eq!(data.font.as_ref(), OPEN_SANS);
                assert_eq!(data.tweak.coords, VariationCoords::new([("wght", weight)]));
            }
            let mut mono = defaults.families[&FontFamily::Monospace].clone();
            if fonts.system_mono.is_some() {
                mono.insert(0, "system-mono".into());
            }
            assert_eq!(definitions.families[&FontFamily::Monospace], mono);
            assert_eq!(
                definitions.font_data.len(),
                defaults.font_data.len()
                    + 4
                    + usize::from(fonts.system_sans.is_some())
                    + usize::from(fonts.system_mono.is_some())
            );
        }
    }
}
