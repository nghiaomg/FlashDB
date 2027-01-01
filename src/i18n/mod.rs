//! Localization runtime: one catalog per language, a persisted language
//! preference, interpolation (`{name}`), and plural selection. Port of the
//! former `src/lib/i18n/index.ts` and `language.svelte.ts`.
//!
//! The catalogs live in one file per language (`en.rs`, `vi.rs`, `zh_cn.rs`
//! and so on) as flat `(key, text)` tables. A nested key such as `common.rows`
//! appears as `common.rows.one` and `common.rows.other`. Languages with more
//! plural forms add `few` and `many` (see `plural_form`).

pub mod cs;
pub mod de;
pub mod en;
pub mod es;
pub mod fr;
pub mod hi;
pub mod id;
pub mod it;
pub mod ja;
pub mod ko;
pub mod ms;
pub mod nl;
pub mod pl;
pub mod pt_br;
pub mod ru;
pub mod sv;
pub mod th;
pub mod tr;
pub mod uk;
pub mod vi;
pub mod zh_cn;
pub mod zh_tw;

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    Vietnamese,
    ChineseSimplified,
    ChineseTraditional,
    Japanese,
    Korean,
    Spanish,
    PortugueseBrazil,
    French,
    German,
    Italian,
    Russian,
    Ukrainian,
    Polish,
    Czech,
    Dutch,
    Swedish,
    Turkish,
    Hindi,
    Thai,
    Indonesian,
    Malay,
}

impl Language {
    /// Every language, in the order the settings page lists them.
    pub const ALL: [Language; 22] = [
        Language::English,
        Language::Vietnamese,
        Language::ChineseSimplified,
        Language::ChineseTraditional,
        Language::Japanese,
        Language::Korean,
        Language::Spanish,
        Language::PortugueseBrazil,
        Language::French,
        Language::German,
        Language::Italian,
        Language::Russian,
        Language::Ukrainian,
        Language::Polish,
        Language::Czech,
        Language::Dutch,
        Language::Swedish,
        Language::Turkish,
        Language::Hindi,
        Language::Thai,
        Language::Indonesian,
        Language::Malay,
    ];

    /// The language's code as stored in preferences, such as `en` or `pt-BR`.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Vietnamese => "vi",
            Language::ChineseSimplified => "zh-CN",
            Language::ChineseTraditional => "zh-TW",
            Language::Japanese => "ja",
            Language::Korean => "ko",
            Language::Spanish => "es",
            Language::PortugueseBrazil => "pt-BR",
            Language::French => "fr",
            Language::German => "de",
            Language::Italian => "it",
            Language::Russian => "ru",
            Language::Ukrainian => "uk",
            Language::Polish => "pl",
            Language::Czech => "cs",
            Language::Dutch => "nl",
            Language::Swedish => "sv",
            Language::Turkish => "tr",
            Language::Hindi => "hi",
            Language::Thai => "th",
            Language::Indonesian => "id",
            Language::Malay => "ms",
        }
    }

    /// The language's name in English, for an instruction to the model.
    pub fn english_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Vietnamese => "Vietnamese",
            Language::ChineseSimplified => "Simplified Chinese",
            Language::ChineseTraditional => "Traditional Chinese",
            Language::Japanese => "Japanese",
            Language::Korean => "Korean",
            Language::Spanish => "Spanish",
            Language::PortugueseBrazil => "Brazilian Portuguese",
            Language::French => "French",
            Language::German => "German",
            Language::Italian => "Italian",
            Language::Russian => "Russian",
            Language::Ukrainian => "Ukrainian",
            Language::Polish => "Polish",
            Language::Czech => "Czech",
            Language::Dutch => "Dutch",
            Language::Swedish => "Swedish",
            Language::Turkish => "Turkish",
            Language::Hindi => "Hindi",
            Language::Thai => "Thai",
            Language::Indonesian => "Indonesian",
            Language::Malay => "Malay",
        }
    }

    /// The language's name as its own speakers write it, for the picker.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Vietnamese => "Tiếng Việt",
            Language::ChineseSimplified => "简体中文",
            Language::ChineseTraditional => "繁體中文",
            Language::Japanese => "日本語",
            Language::Korean => "한국어",
            Language::Spanish => "Español",
            Language::PortugueseBrazil => "Português (Brasil)",
            Language::French => "Français",
            Language::German => "Deutsch",
            Language::Italian => "Italiano",
            Language::Russian => "Русский",
            Language::Ukrainian => "Українська",
            Language::Polish => "Polski",
            Language::Czech => "Čeština",
            Language::Dutch => "Nederlands",
            Language::Swedish => "Svenska",
            Language::Turkish => "Türkçe",
            Language::Hindi => "हिन्दी",
            Language::Thai => "ไทย",
            Language::Indonesian => "Bahasa Indonesia",
            Language::Malay => "Bahasa Melayu",
        }
    }

    /// The language for a computer set to `locale`, such as `vi-VN`. Chinese
    /// with a Taiwan, Hong Kong or Macau region, or a Hant script, is
    /// Traditional; other Portuguese is read as Brazilian.
    pub fn from_locale(locale: &str) -> Language {
        let mut parts = locale.split(['-', '_', '.']);
        let language = parts.next().unwrap_or("").to_ascii_lowercase();
        if language == "zh" {
            let traditional = locale.split(['-', '_', '.']).skip(1).any(|part| {
                matches!(
                    part.to_ascii_uppercase().as_str(),
                    "TW" | "HK" | "MO" | "HANT"
                )
            });
            return if traditional {
                Language::ChineseTraditional
            } else {
                Language::ChineseSimplified
            };
        }
        Language::from_code(&language)
    }

    /// The language for a stored code, in any letter case. Unknown codes are
    /// English.
    pub fn from_code(code: &str) -> Language {
        match code.to_ascii_lowercase().as_str() {
            "vi" => Language::Vietnamese,
            "zh" | "zh-cn" | "zh-hans" => Language::ChineseSimplified,
            "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant" => Language::ChineseTraditional,
            "ja" => Language::Japanese,
            "ko" => Language::Korean,
            "es" => Language::Spanish,
            "pt" | "pt-br" => Language::PortugueseBrazil,
            "fr" => Language::French,
            "de" => Language::German,
            "it" => Language::Italian,
            "ru" => Language::Russian,
            "uk" => Language::Ukrainian,
            "pl" => Language::Polish,
            "cs" => Language::Czech,
            "nl" => Language::Dutch,
            "sv" => Language::Swedish,
            "tr" => Language::Turkish,
            "hi" => Language::Hindi,
            "th" => Language::Thai,
            "id" => Language::Indonesian,
            "ms" => Language::Malay,
            _ => Language::English,
        }
    }

    fn index(self) -> u8 {
        Language::ALL
            .iter()
            .position(|language| *language == self)
            .unwrap_or(0) as u8
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Language {
    Language::ALL
        .get(CURRENT.load(Ordering::Relaxed) as usize)
        .copied()
        .unwrap_or_default()
}

pub fn set_language(language: Language) {
    CURRENT.store(language.index(), Ordering::Relaxed);
}

fn catalog(language: Language) -> &'static [(&'static str, &'static str)] {
    match language {
        Language::English => en::ENTRIES,
        Language::Vietnamese => vi::ENTRIES,
        Language::ChineseSimplified => zh_cn::ENTRIES,
        Language::ChineseTraditional => zh_tw::ENTRIES,
        Language::Japanese => ja::ENTRIES,
        Language::Korean => ko::ENTRIES,
        Language::Spanish => es::ENTRIES,
        Language::PortugueseBrazil => pt_br::ENTRIES,
        Language::French => fr::ENTRIES,
        Language::German => de::ENTRIES,
        Language::Italian => it::ENTRIES,
        Language::Russian => ru::ENTRIES,
        Language::Ukrainian => uk::ENTRIES,
        Language::Polish => pl::ENTRIES,
        Language::Czech => cs::ENTRIES,
        Language::Dutch => nl::ENTRIES,
        Language::Swedish => sv::ENTRIES,
        Language::Turkish => tr::ENTRIES,
        Language::Hindi => hi::ENTRIES,
        Language::Thai => th::ENTRIES,
        Language::Indonesian => id::ENTRIES,
        Language::Malay => ms::ENTRIES,
    }
}

fn lookup(entries: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    entries
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, text)| *text)
}

fn interpolate(template: &str, vars: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                let is_name =
                    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
                match vars.iter().find(|(key, _)| *key == name) {
                    Some((_, value)) if is_name => out.push_str(value),
                    _ => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Translates a key in the active language, falling back to English. A missing
/// key is returned as-is, so it stays visible during development.
pub fn t(key: &str) -> String {
    tv(key, &[])
}

/// Translates a key and fills its `{name}` placeholders.
pub fn tv(key: &str, vars: &[(&str, String)]) -> String {
    let template = lookup(catalog(current()), key)
        .or_else(|| lookup(en::ENTRIES, key))
        .unwrap_or(key);
    interpolate(template, vars)
}

/// The plural form of `count` in a language, named as the catalog names it:
/// `one`, `few`, `many` or `other`. The rules follow CLDR for the languages
/// that the catalogs cover.
pub fn plural_form(language: Language, count: f64) -> &'static str {
    let whole = count.abs().trunc() as i64;
    let last = whole % 10;
    let last_two = whole % 100;
    match language {
        Language::English
        | Language::German
        | Language::Spanish
        | Language::PortugueseBrazil
        | Language::Italian
        | Language::Dutch
        | Language::Swedish => {
            if whole == 1 {
                "one"
            } else {
                "other"
            }
        }
        // French and Hindi read 0 and 1 in the singular.
        Language::French | Language::Hindi => {
            if whole <= 1 {
                "one"
            } else {
                "other"
            }
        }
        Language::Russian | Language::Ukrainian => {
            if last == 1 && last_two != 11 {
                "one"
            } else if (2..=4).contains(&last) && !(12..=14).contains(&last_two) {
                "few"
            } else {
                "many"
            }
        }
        Language::Polish => {
            if whole == 1 {
                "one"
            } else if (2..=4).contains(&last) && !(12..=14).contains(&last_two) {
                "few"
            } else {
                "many"
            }
        }
        Language::Czech => {
            if whole == 1 {
                "one"
            } else if (2..=4).contains(&whole) {
                "few"
            } else {
                "other"
            }
        }
        // These languages put the noun in one form after any number.
        Language::Vietnamese
        | Language::ChineseSimplified
        | Language::ChineseTraditional
        | Language::Japanese
        | Language::Korean
        | Language::Turkish
        | Language::Thai
        | Language::Indonesian
        | Language::Malay => "other",
    }
}

/// Plural form of a key: `{key}.one`, `{key}.few`, `{key}.many` or
/// `{key}.other`, chosen by the active language's plural rule. A form the
/// language lacks falls back to its `other` form, then to English.
pub fn tp(key: &str, count: f64, vars: &[(&str, String)]) -> String {
    let language = current();
    let form = plural_form(language, count);
    let own = catalog(language);
    let template = lookup(own, &format!("{key}.{form}"))
        .or_else(|| lookup(own, &format!("{key}.other")))
        .or_else(|| lookup(en::ENTRIES, &format!("{key}.{form}")))
        .or_else(|| lookup(en::ENTRIES, &format!("{key}.other")))
        .unwrap_or(key);
    let mut all: Vec<(&str, String)> = vars.to_vec();
    all.push(("count", crate::core::number::js_number(count)));
    interpolate(template, &all)
}

/// Maps the backend's canonical error sentences onto catalog keys. Real
/// database errors pass through unchanged.
pub fn translate_error(message: &str) -> String {
    match message {
        "Database layer is only available in the desktop app." => t("messages.desktopOnly"),
        "No active connection. Connect first." => t("messages.noActiveConnection"),
        "Connection profile not found" => t("messages.profileNotFound"),
        "This connection is read-only" => t("messages.readOnlyRefused"),
        "Commit or roll back the open transaction first" => t("messages.openTransaction"),
        "The password could not be read from the system keychain" => {
            t("messages.keychainUnreadable")
        }
        "Connection failed" => t("messages.connectionFailed"),
        "Query canceled" => t("messages.canceled"),
        other => other.to_string(),
    }
}

/// Every catalog key, for consistency checks (see the i18n tests).
#[cfg(test)]
pub fn all_keys(language: Language) -> Vec<&'static str> {
    catalog(language).iter().map(|(key, _)| *key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashMap};

    #[test]
    fn a_computer_set_to_a_language_gets_that_language() {
        let cases = [
            ("vi-VN", Language::Vietnamese),
            ("vi_VN.UTF-8", Language::Vietnamese),
            ("zh-CN", Language::ChineseSimplified),
            ("zh-Hans-CN", Language::ChineseSimplified),
            ("zh-TW", Language::ChineseTraditional),
            ("zh_HK", Language::ChineseTraditional),
            ("zh-Hant", Language::ChineseTraditional),
            ("ja-JP", Language::Japanese),
            ("ko_KR", Language::Korean),
            ("pt-BR", Language::PortugueseBrazil),
            ("pt-PT", Language::PortugueseBrazil),
            ("fr-FR", Language::French),
            ("de-DE", Language::German),
            ("ru-RU", Language::Russian),
            ("uk-UA", Language::Ukrainian),
            ("id-ID", Language::Indonesian),
            ("ms-MY", Language::Malay),
        ];
        for (locale, language) in cases {
            assert_eq!(Language::from_locale(locale), language, "{locale}");
        }
        for locale in ["en-US", "xx-YY", "vai", "", "C"] {
            assert_eq!(Language::from_locale(locale), Language::English, "{locale}");
        }
    }

    #[test]
    fn every_language_survives_a_round_trip_through_its_code() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), language);
        }
        assert_eq!(Language::from_code("VI"), Language::Vietnamese);
        assert_eq!(Language::from_code("nope"), Language::English);
    }

    #[test]
    fn plural_forms_follow_each_languages_rule() {
        use Language::*;
        assert_eq!(plural_form(English, 1.0), "one");
        assert_eq!(plural_form(English, 0.0), "other");
        assert_eq!(plural_form(French, 0.0), "one");
        assert_eq!(plural_form(Russian, 1.0), "one");
        assert_eq!(plural_form(Russian, 2.0), "few");
        assert_eq!(plural_form(Russian, 4.0), "few");
        assert_eq!(plural_form(Russian, 5.0), "many");
        assert_eq!(plural_form(Russian, 11.0), "many");
        assert_eq!(plural_form(Russian, 21.0), "one");
        assert_eq!(plural_form(Russian, 112.0), "many");
        assert_eq!(plural_form(Polish, 12.0), "many");
        assert_eq!(plural_form(Polish, 22.0), "few");
        assert_eq!(plural_form(Czech, 3.0), "few");
        assert_eq!(plural_form(Czech, 5.0), "other");
        assert_eq!(plural_form(Japanese, 1.0), "other");
    }

    fn placeholders(text: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('}') else { break };
            names.insert(after[..end].to_string());
            rest = &after[end + 1..];
        }
        names
    }

    /// The plural stem of a key such as `common.rows.one`, when it has one.
    fn plural_stem(key: &str) -> Option<&str> {
        ["one", "few", "many", "other"]
            .iter()
            .find_map(|form| key.strip_suffix(&format!(".{form}")))
    }

    #[test]
    fn every_language_has_every_english_key() {
        let english: BTreeSet<_> = all_keys(Language::English).into_iter().collect();
        for language in Language::ALL {
            let own: BTreeSet<_> = all_keys(language).into_iter().collect();
            for key in &english {
                let covered = own.contains(key)
                    || plural_stem(key)
                        .is_some_and(|stem| own.contains(format!("{stem}.other").as_str()));
                assert!(covered, "{language:?} lacks {key}");
            }
            for key in &own {
                let known = english.contains(key)
                    || plural_stem(key)
                        .is_some_and(|stem| english.contains(format!("{stem}.other").as_str()));
                assert!(known, "{language:?} has {key}, which English does not");
            }
        }
    }

    #[test]
    fn catalogs_have_no_duplicate_or_empty_entries() {
        for language in Language::ALL {
            let keys = all_keys(language);
            let unique: BTreeSet<_> = keys.iter().copied().collect();
            assert_eq!(unique.len(), keys.len(), "duplicate key in {language:?}");
            for (key, text) in catalog(language) {
                assert!(
                    !text.trim().is_empty(),
                    "empty value for {key} in {language:?}"
                );
            }
        }
    }

    #[test]
    fn placeholders_match_english_in_every_language() {
        let english: HashMap<_, _> = en::ENTRIES.iter().copied().collect();
        for language in Language::ALL {
            for (key, text) in catalog(language) {
                let source = english.get(key).copied().or_else(|| {
                    plural_stem(key)
                        .and_then(|stem| english.get(format!("{stem}.other").as_str()).copied())
                });
                if let Some(source) = source {
                    assert_eq!(
                        placeholders(text),
                        placeholders(source),
                        "placeholder mismatch for {key} in {language:?}"
                    );
                }
            }
        }
    }
}
