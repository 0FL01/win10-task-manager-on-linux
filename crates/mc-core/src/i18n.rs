/* crates/mc-core/src/i18n.rs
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

//! Translation helpers with the same names and xgettext keywords as the GTK application, backed
//! by a pure Rust `.mo` reader instead of libintl.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};

use gettext::Catalog;

pub const GETTEXT_PACKAGE: &str = "taskmanager";

/// Stable catalog IDs, with autonyms so users can find their language even in
/// an interface they cannot read. Keep these in sync with po/LINGUAS.
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("ar", "العربية", "Arabic"),
    ("be", "Беларуская", "Belarusian"),
    ("bg", "Български", "Bulgarian"),
    ("ca", "Català", "Catalan"),
    ("cs", "Čeština", "Czech"),
    ("da", "Dansk", "Danish"),
    ("de", "Deutsch", "German"),
    ("el", "Ελληνικά", "Greek"),
    ("es", "Español", "Spanish"),
    ("et", "Eesti", "Estonian"),
    ("eu", "Euskara", "Basque"),
    ("fa", "فارسی", "Persian"),
    ("fi", "Suomi", "Finnish"),
    ("fr", "Français", "French"),
    ("ga", "Gaeilge", "Irish"),
    ("gl", "Galego", "Galician"),
    ("he", "עברית", "Hebrew"),
    ("hi", "हिन्दी", "Hindi"),
    ("hu", "Magyar", "Hungarian"),
    ("ia", "Interlingua", "Interlingua"),
    ("id", "Bahasa Indonesia", "Indonesian"),
    ("it", "Italiano", "Italian"),
    ("ja", "日本語", "Japanese"),
    ("ka", "ქართული", "Georgian"),
    ("kab", "Taqbaylit", "Kabyle"),
    ("ko", "한국어", "Korean"),
    ("lt", "Lietuvių", "Lithuanian"),
    ("nb_NO", "Norsk bokmål", "Norwegian Bokmål"),
    ("nl", "Nederlands", "Dutch"),
    ("oc", "Occitan", "Occitan"),
    ("pl", "Polski", "Polish"),
    ("pt", "Português", "Portuguese"),
    ("pt_BR", "Português (Brasil)", "Brazilian Portuguese"),
    ("ro", "Română", "Romanian"),
    ("ru", "Русский", "Russian"),
    ("sk", "Slovenčina", "Slovak"),
    ("sr", "Српски", "Serbian"),
    ("sv", "Svenska", "Swedish"),
    ("ta", "தமிழ்", "Tamil"),
    ("th", "ไทย", "Thai"),
    ("tr", "Türkçe", "Turkish"),
    ("uk", "Українська", "Ukrainian"),
    ("vi", "Tiếng Việt", "Vietnamese"),
    ("zh", "简体中文", "Chinese (Simplified)"),
    ("zh_TW", "繁體中文", "Chinese (Traditional)"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocaleChoice {
    #[default]
    System,
    English,
    Language(&'static str),
}

impl LocaleChoice {
    pub fn from_id(id: &str) -> Self {
        match id {
            "en" => Self::English,
            _ => LANGUAGES
                .iter()
                .find(|(code, _, _)| *code == id)
                .map_or(Self::System, |(code, _, _)| Self::Language(code)),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::English => "en",
            Self::Language(id) => id,
        }
    }
}

/// UI expressions borrow a single immutable catalog on the GUI thread. There
/// is no shared lock, reference count bump, or IO for a string lookup.
thread_local! {
    static CATALOG: RefCell<Option<Catalog>> = const { RefCell::new(None) };
}

/// Only GNU gettext-compatible language IDs are file components. Never use an
/// unvalidated environment value as a filesystem path.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'@'))
}

fn untranslated_locale(name: &str) -> bool {
    matches!(name, "C" | "POSIX") || name.starts_with("C.") || name.starts_with("POSIX.")
}

/// Candidate locale names for the current environment, most specific first.
/// LC_ALL/LC_MESSAGES/LANG=C or POSIX must suppress LANGUAGE.
fn candidates(locale: Option<&str>, language: Option<&str>) -> Vec<String> {
    let Some(locale) = locale.filter(|v| !matches!(*v, "C" | "POSIX")) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for name in language
        .into_iter()
        .flat_map(|v| v.split(':'))
        .chain([locale])
    {
        if matches!(name, "C" | "POSIX") {
            break;
        }
        // C.UTF-8 is an encoding locale, not a catalog. Like the previous
        // behavior it still permits an explicit LANGUAGE override.
        if untranslated_locale(name) {
            continue;
        }
        let (base, modifier) = match name.split_once('@') {
            Some((b, m)) => (b, Some(m)),
            None => (name, None),
        };
        let base = base.split('.').next().unwrap_or_default();
        if !safe_id(base) || modifier.is_some_and(|m| !safe_id(m)) {
            continue;
        }
        // POSIX locale names use underscores; desktop environments can also
        // supply BCP 47 tags. Canonicalize case and separators so both address
        // the shipped gettext directory names (e.g. pt-BR -> pt_BR).
        let mut parts = base.split(['_', '-']);
        let lang = parts.next().unwrap_or_default().to_ascii_lowercase();
        if lang.is_empty() || !lang.bytes().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let mut parts = parts.peekable();
        let script = parts
            .next_if(|part| part.len() == 4 && part.bytes().all(|c| c.is_ascii_alphabetic()))
            .map(|part| {
                let mut script = part.to_ascii_lowercase();
                script[..1].make_ascii_uppercase();
                script
            });
        let region = parts
            .next_if(|part| {
                (part.len() == 2 && part.bytes().all(|c| c.is_ascii_alphabetic()))
                    || (part.len() == 3 && part.bytes().all(|c| c.is_ascii_digit()))
            })
            .map(str::to_ascii_uppercase);
        let base = std::iter::once(lang.as_str())
            .chain(script.as_deref())
            .chain(region.as_deref())
            .chain(parts)
            .collect::<Vec<_>>()
            .join("_");
        let mut push = |candidate: String| {
            if safe_id(&candidate) && !result.contains(&candidate) {
                result.push(candidate);
            }
        };
        if let Some(modifier) = modifier {
            push(format!("{base}@{modifier}"));
            push(format!("{lang}@{modifier}"));
        }
        push(base.clone());
        // Explicit script wins over the territory. The catalogs distinguish
        // simplified Chinese (zh) and traditional Chinese (zh_TW), not every
        // region. Do not invent aliases for unsupported unrelated languages.
        if lang == "zh" {
            let traditional = match script.as_deref() {
                Some("Hant") => true,
                Some(_) => false,
                None => matches!(region.as_deref(), Some("TW" | "HK" | "MO")),
            };
            if traditional {
                push("zh_TW".to_owned());
            }
        } else if let Some(region) = region {
            let regional = format!("{lang}_{region}");
            if LANGUAGES.iter().any(|(id, _, _)| *id == regional) {
                push(regional);
            }
        }
        push(lang);
    }
    result
}

pub fn requested_languages() -> Vec<String> {
    fn env(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }
    let locale = env("LC_ALL")
        .or_else(|| env("LC_MESSAGES"))
        .or_else(|| env("LANG"));
    candidates(locale.as_deref(), env("LANGUAGE").as_deref())
}

pub struct LoadedLanguage {
    pub choice: LocaleChoice,
    catalog: Option<Catalog>,
    resolved_id: String,
}

impl LoadedLanguage {
    /// Explicit locale errors fall back to source English, not a different
    /// locale. System mode tries the environment's fallback chain.
    pub fn load(locale_dir: &Path, choice: LocaleChoice) -> Self {
        let languages = match choice {
            LocaleChoice::System => requested_languages(),
            LocaleChoice::English => Vec::new(),
            LocaleChoice::Language(id) => vec![id.to_owned()],
        };
        let mut catalog = None;
        let mut resolved_id = String::from("en");
        for id in languages {
            if id == "en" || id.starts_with("en_") {
                break;
            }
            if !safe_id(&id) {
                continue;
            }
            let path = locale_dir
                .join(&id)
                .join("LC_MESSAGES")
                .join(format!("{GETTEXT_PACKAGE}.mo"));
            let Ok(file) = std::fs::File::open(&path) else {
                continue;
            };
            match Catalog::parse(std::io::BufReader::new(file)) {
                Ok(c) => {
                    log::debug!(target: "TaskManager::I18n", "Loaded {}", path.display());
                    catalog = Some(c);
                    resolved_id = id;
                    break;
                }
                Err(e) => {
                    log::warn!(target: "TaskManager::I18n", "Failed to parse {}: {e}", path.display())
                }
            }
        }
        Self {
            choice,
            catalog,
            resolved_id,
        }
    }

    /// The actual loaded catalog, or "en" for source-language fallback.
    /// Used to prepare the appropriate font family, even in System mode.
    pub fn resolved_id(&self) -> &str {
        &self.resolved_id
    }

    pub fn unavailable(&self) -> bool {
        matches!(self.choice, LocaleChoice::Language(_)) && self.catalog.is_none()
    }

    /// Called only on the GUI thread before building or reformatting views.
    pub fn activate(self) {
        CATALOG.with(|slot| *slot.borrow_mut() = self.catalog);
    }
}

pub fn init(locale_dir: &Path) {
    LoadedLanguage::load(locale_dir, LocaleChoice::System).activate()
}

/// The worker retains at most one waiting request and one result. A previous
/// load may complete after a new selection, but cannot publish stale state.
#[derive(Default)]
struct LoadState {
    generation: u64,
    request: Option<(u64, LocaleChoice)>,
    stopped: bool,
}

pub struct LocaleLoader<T = ()> {
    shared: Arc<(Mutex<LoadState>, Condvar)>,
    results: mpsc::Receiver<(u64, LoadedLanguage, T)>,
}

impl LocaleLoader {
    pub fn new(dir: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Self> {
        Self::new_with(dir, wake, |_| ())
    }
}

impl<T: Send + 'static> LocaleLoader<T> {
    /// Extra immutable presentation resources (such as locale-specific font
    /// definitions) are prepared alongside the catalog, on the same worker.
    /// They share the request generation and cannot be applied independently.
    pub fn new_with(
        dir: PathBuf,
        wake: Arc<dyn Fn() + Send + Sync>,
        prepare: impl Fn(&LoadedLanguage) -> T + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn(
            move |choice| {
                let language = LoadedLanguage::load(&dir, choice);
                let extra = prepare(&language);
                (language, extra)
            },
            wake,
        )
    }

    fn spawn(
        load: impl Fn(LocaleChoice) -> (LoadedLanguage, T) + Send + 'static,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(LoadState::default()), Condvar::new()));
        let worker = Arc::clone(&shared);
        let (send, results) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("language-loader".into())
            .spawn(move || {
                loop {
                    let (id, choice) = {
                        let mut state = worker.0.lock().unwrap();
                        while !state.stopped && state.request.is_none() {
                            state = worker.1.wait(state).unwrap();
                        }
                        if state.stopped {
                            return;
                        }
                        state.request.take().unwrap()
                    };
                    let (result, extra) = load(choice);
                    let state = worker.0.lock().unwrap();
                    if state.stopped {
                        return;
                    }
                    if state.generation == id {
                        // A request drains the previous result while holding
                        // this same generation lock, so the one-slot result
                        // channel cannot be full for its latest completion.
                        let sent = send.try_send((id, result, extra)).is_ok();
                        drop(state);
                        if sent {
                            wake();
                        }
                    }
                }
            })?;
        Ok(Self { shared, results })
    }

    pub fn request(&self, choice: LocaleChoice) -> u64 {
        // This lock protects mailbox pointers only; the worker never holds it during IO.
        let mut state = self.shared.0.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        let id = state.generation;
        state.request = Some((id, choice));
        let previous = self.results.try_recv().ok();
        drop(state);
        self.shared.1.notify_one();
        drop(previous);
        id
    }

    pub fn try_result(&self) -> Option<(u64, LoadedLanguage, T)> {
        // The channel is nonblocking and cannot lose the sole wake due to
        // a racing worker lock acquisition (important while paused).
        self.results.try_recv().ok()
    }
}

impl<T> Drop for LocaleLoader<T> {
    fn drop(&mut self) {
        let mut state = self.shared.0.lock().unwrap();
        state.stopped = true;
        self.shared.1.notify_one();
    }
}

fn gettext(msg: &str) -> String {
    CATALOG.with(|slot| match slot.borrow().as_ref() {
        Some(c) => c.gettext(msg).to_owned(),
        None => msg.to_owned(),
    })
}

fn ngettext(single: &str, multiple: &str, n: u32) -> String {
    CATALOG.with(|slot| match slot.borrow().as_ref() {
        Some(c) => c.ngettext(single, multiple, n as u64).to_owned(),
        None => if n == 1 { single } else { multiple }.to_owned(),
    })
}

fn pgettext(ctx: &str, msg: &str) -> String {
    CATALOG.with(|slot| match slot.borrow().as_ref() {
        Some(c) => c.pgettext(ctx, msg).to_owned(),
        None => msg.to_owned(),
    })
}

fn freplace(input: String, args: &[&str]) -> String {
    let mut parts = input.split("{}");
    let mut output = parts.next().unwrap_or_default().to_string();
    for (p, a) in parts.zip(args.iter()) {
        output += &((*a).to_string() + p);
    }
    output
}

/// Keep UI-authored status text as a message ID, but never translate an
/// arbitrary backend diagnostic or user-supplied value.
#[derive(Default)]
pub enum StatusText {
    #[default]
    Empty,
    Message(&'static str),
    Raw(String),
}

impl StatusText {
    pub fn text(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Message(id) => i18n(id),
            Self::Raw(text) => text.clone(),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::Empty;
    }
}

/// Marks a literal for extraction by xgettext (keyword `n_`) without translating it; the
/// value is translated later with `i18n(...)`.
pub const fn n_(msgid: &'static str) -> &'static str {
    msgid
}

// Simple translations functions

pub fn i18n(format: &str) -> String {
    gettext(format)
}

pub fn i18n_f(format: &str, args: &[&str]) -> String {
    freplace(gettext(format), args)
}

// Singular and plural translations functions

pub fn ni18n_f(single: &str, multiple: &str, number: u32, args: &[&str]) -> String {
    freplace(ngettext(single, multiple, number), args)
}

// Translations with context functions

pub fn pi18n(ctx: &str, format: &str) -> String {
    pgettext(ctx, format)
}

/// Removes GTK mnemonic underscores (`_Quit` -> `Quit`); egui has no mnemonics.
pub fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_and_regional_fallbacks() {
        assert!(candidates(Some("C"), Some("ru:de")).is_empty());
        assert_eq!(candidates(Some("C.UTF-8"), Some("ru:de")), ["ru", "de"]);
        assert!(candidates(Some("POSIX"), Some("ru")).is_empty());
        assert!(candidates(None, Some("de")).is_empty());
        assert_eq!(
            candidates(Some("zh_TW.UTF-8"), Some("pt_BR:de")),
            ["pt_BR", "pt", "de", "zh_TW", "zh"]
        );
        assert_eq!(
            candidates(Some("sr_RS.UTF-8@latin"), None),
            ["sr_RS@latin", "sr@latin", "sr_RS", "sr"]
        );
        assert_eq!(
            candidates(Some("de_DE.UTF-8"), Some("../secret:/etc/passwd:de")),
            ["de", "de_DE"]
        );
        assert_eq!(
            LocaleChoice::from_id("zh_TW"),
            LocaleChoice::Language("zh_TW")
        );
        assert_eq!(
            LocaleChoice::from_id("pt_BR"),
            LocaleChoice::Language("pt_BR")
        );
        assert_eq!(LocaleChoice::from_id("../../bad"), LocaleChoice::System);
        assert_eq!(LocaleChoice::from_id("en"), LocaleChoice::English);
    }

    #[test]
    fn desktop_locale_tags_resolve_to_shipped_gettext_names() {
        let cases: &[(&str, &[&str])] = &[
            ("zh-TW", &["zh_TW", "zh"]),
            ("zh-HK", &["zh_HK", "zh_TW", "zh"]),
            ("zh_MO.UTF-8", &["zh_MO", "zh_TW", "zh"]),
            ("zh-Hant-HK", &["zh_Hant_HK", "zh_TW", "zh"]),
            ("zh-Hant", &["zh_Hant", "zh_TW", "zh"]),
            ("zh-CN", &["zh_CN", "zh"]),
            ("zh-SG", &["zh_SG", "zh"]),
            ("zh-Hans", &["zh_Hans", "zh"]),
            ("zh-Hans-TW", &["zh_Hans_TW", "zh"]),
            ("zh-u-ca-HK", &["zh_u_ca_HK", "zh"]),
            ("PT-br", &["pt_BR", "pt"]),
            ("pt-Latn-BR", &["pt_Latn_BR", "pt_BR", "pt"]),
            ("pt-BR.UTF-8", &["pt_BR", "pt"]),
            ("de-DE", &["de_DE", "de"]),
            ("nb-no", &["nb_NO", "nb"]),
            ("en-US", &["en_US", "en"]),
            ("zz-ZZ", &["zz_ZZ", "zz"]),
        ];
        for (locale, expected) in cases {
            assert_eq!(candidates(Some(locale), None), *expected, "{locale}");
        }
        assert_eq!(
            candidates(Some("de-DE"), Some("zh-HK:pt-BR")),
            ["zh_HK", "zh_TW", "zh", "pt_BR", "pt", "de_DE", "de"]
        );
        assert!(candidates(Some("C"), Some("zh-HK")).is_empty());
        assert_eq!(
            candidates(Some("C.UTF-8"), Some("zh-HK")),
            ["zh_HK", "zh_TW", "zh"]
        );
        assert_eq!(
            candidates(Some("de-DE"), Some("zh-HK/../../bad:en-US:ru")),
            ["en_US", "en", "ru", "de_DE", "de"]
        );
    }

    #[test]
    fn language_table_matches_shipped_catalogs() {
        let mut listed = include_str!("../../../po/LINGUAS")
            .lines()
            .map(|line| line.split('#').next().unwrap_or(""))
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>();
        let mut metadata = LANGUAGES.iter().map(|(id, _, _)| *id).collect::<Vec<_>>();
        listed.sort_unstable();
        metadata.sort_unstable();
        assert_eq!(listed, metadata);
    }

    #[test]
    fn latest_request_wins_during_a_slow_load() {
        use std::{sync::mpsc, time::Duration};
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = mpsc::sync_channel(1);
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        let loader = LocaleLoader::spawn(
            move |choice| {
                if choice == LocaleChoice::Language("de") {
                    entered_tx.send(()).unwrap();
                    resume_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                (
                    LoadedLanguage {
                        choice,
                        catalog: None,
                        resolved_id: "en".into(),
                    },
                    choice.id(),
                )
            },
            Arc::new(move || {
                let _ = wake_tx.try_send(());
            }),
        )
        .unwrap();
        let a = loader.request(LocaleChoice::Language("de"));
        entered_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let b = loader.request(LocaleChoice::English);
        assert_ne!(a, b);
        assert!(loader.try_result().is_none());
        resume_tx.send(()).unwrap();
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let (id, result, extra) = loader.try_result().expect("latest result");
        assert_eq!(extra, "en");
        assert_eq!((id, result.choice), (b, LocaleChoice::English));
        assert!(loader.try_result().is_none());
    }

    #[test]
    fn missing_and_malformed_catalog_are_not_silent_success() {
        let root = std::env::temp_dir().join(format!("tm-i18n-bad-catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("zh_TW/LC_MESSAGES");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("taskmanager.mo"), b"not a catalog").unwrap();
        let malformed = LoadedLanguage::load(&root, LocaleChoice::Language("zh_TW"));
        assert!(malformed.unavailable());
        malformed.activate();
        assert_eq!(i18n("Processes"), "Processes");
        assert!(LoadedLanguage::load(&root, LocaleChoice::Language("pt_BR")).unavailable());
        let english = LoadedLanguage::load(&root, LocaleChoice::English);
        assert!(!english.unavailable());
        english.activate();
        assert_eq!(i18n("Processes"), "Processes");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_context_must_not_use_an_unrelated_unqualified_translation() {
        // Real GNU MO lookup with contexts that disambiguate a memory slot
        // from battery state, and a GPU engine from the clipboard action.
        let messages = [
            (
                "",
                "Content-Type: text/plain; charset=UTF-8\nPlural-Forms: nplurals=2; plural=n != 1;\n",
            ),
            ("Copy", "Clipboard copy"),
            ("Empty", "Battery empty"),
            ("GPU engine\u{4}Copy", "Engine transfer"),
            ("memory slot\u{4}Empty", "Unpopulated slot"),
        ];
        let count = messages.len() as u32;
        let mut bytes = vec![];
        for value in [0x950412deu32, 0, count, 28, 28 + count * 8, 0, 0] {
            bytes.extend(value.to_le_bytes());
        }
        let mut strings = vec![];
        for translated in [false, true] {
            for (source, target) in messages {
                let text = if translated { target } else { source };
                bytes.extend((text.len() as u32).to_le_bytes());
                bytes.extend((28 + count * 16 + strings.len() as u32).to_le_bytes());
                strings.extend_from_slice(text.as_bytes());
                strings.push(0);
            }
        }
        bytes.extend(strings);
        LoadedLanguage {
            choice: LocaleChoice::Language("de"),
            catalog: Some(Catalog::parse(std::io::Cursor::new(bytes)).unwrap()),
            resolved_id: "de".into(),
        }
        .activate();
        // Variables keep test-only contexts out of source extraction.
        let empty = "Empty";
        let copy = "Copy";
        let memory_slot = "memory slot";
        let gpu_engine = "GPU engine";
        let missing = "other context";
        assert_eq!(i18n(empty), "Battery empty");
        assert_eq!(pi18n(memory_slot, empty), "Unpopulated slot");
        assert_eq!(pi18n(missing, empty), empty);
        assert_eq!(i18n(copy), "Clipboard copy");
        assert_eq!(pi18n(gpu_engine, copy), "Engine transfer");
        assert_eq!(pi18n(missing, copy), copy);
        LoadedLanguage {
            choice: LocaleChoice::English,
            catalog: None,
            resolved_id: "en".into(),
        }
        .activate();
    }

    #[test]
    fn positional_replacement() {
        assert_eq!(freplace("{} of {}".into(), &["1", "2"]), "1 of 2");
        assert_eq!(freplace("{} and {}".into(), &["a"]), "a and ");
        assert_eq!(freplace("no args".into(), &["x"]), "no args");
    }

    #[test]
    fn untranslated_plural_selection() {
        assert_eq!(ni18n_f("{} day", "{} days", 1, &["1"]), "1 day");
        assert_eq!(ni18n_f("{} day", "{} days", 3, &["3"]), "3 days");
    }

    #[test]
    fn mnemonics_are_stripped() {
        assert_eq!(strip_mnemonic("_Quit"), "Quit");
        assert_eq!(strip_mnemonic("Force _Stop"), "Force Stop");
        assert_eq!(strip_mnemonic("a__b"), "a_b");
    }
}
