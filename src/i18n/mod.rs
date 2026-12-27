//! Localization runtime: English and Vietnamese catalogs, a persisted language
//! preference, interpolation (`{name}`), and plural selection. Port of the
//! former `src/lib/i18n/index.ts` and `language.svelte.ts`.
//!
//! The catalogs live in `en.rs` and `vi.rs` as flat `(key, text)` tables. A
//! nested key such as `common.rows` appears as `common.rows.one` and
//! `common.rows.other`, which is how plural forms are stored.

pub mod en;
pub mod vi;

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    Vietnamese,
}

impl Language {
    /// The language's code as stored in preferences (`en` or `vi`).
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Vietnamese => "vi",
        }
    }

    /// The language's name, for an instruction to the model.
    pub fn english_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Vietnamese => "Vietnamese",
        }
    }

    /// The language for a computer set to `locale`, such as `vi-VN`.
    pub fn from_locale(locale: &str) -> Language {
        let language = locale.split(['-', '_', '.']).next().unwrap_or("");
        Language::from_code(&language.to_ascii_lowercase())
    }

    pub fn from_code(code: &str) -> Language {
        if code == "vi" {
            Language::Vietnamese
        } else {
            Language::English
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::Vietnamese,
        _ => Language::English,
    }
}

pub fn set_language(language: Language) {
    CURRENT.store(
        match language {
            Language::English => 0,
            Language::Vietnamese => 1,
        },
        Ordering::Relaxed,
    );
}

fn catalog(language: Language) -> &'static [(&'static str, &'static str)] {
    match language {
        Language::English => en::ENTRIES,
        Language::Vietnamese => vi::ENTRIES,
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

/// Plural form of a key: `{key}.one` for one item and `{key}.other` otherwise,
/// following the active language's plural rule (Vietnamese has one form).
pub fn tp(key: &str, count: f64, vars: &[(&str, String)]) -> String {
    let branch = match current() {
        Language::English if count == 1.0 => "one",
        Language::English => "other",
        Language::Vietnamese => "other",
    };
    let full = format!("{key}.{branch}");
    let mut all: Vec<(&str, String)> = vars.to_vec();
    all.push(("count", crate::core::number::js_number(count)));
    tv(&full, &all)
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

/// Every catalog key, for consistency checks (see the i18n test).
#[cfg(test)]
pub fn all_keys(language: Language) -> Vec<&'static str> {
    catalog(language).iter().map(|(key, _)| *key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_computer_set_to_vietnamese_gets_vietnamese() {
        for locale in ["vi-VN", "vi", "vi_VN.UTF-8", "VI-vn"] {
            assert_eq!(Language::from_locale(locale), Language::Vietnamese);
        }
        for locale in ["en-US", "fr-FR", "vai", "", "C"] {
            assert_eq!(Language::from_locale(locale), Language::English);
        }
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

    #[test]
    fn catalogs_have_the_same_keys() {
        let english: BTreeSet<_> = all_keys(Language::English).into_iter().collect();
        let vietnamese: BTreeSet<_> = all_keys(Language::Vietnamese).into_iter().collect();
        let only_en: Vec<_> = english.difference(&vietnamese).collect();
        let only_vi: Vec<_> = vietnamese.difference(&english).collect();
        assert!(only_en.is_empty(), "keys missing from vi: {only_en:?}");
        assert!(only_vi.is_empty(), "keys missing from en: {only_vi:?}");
    }

    #[test]
    fn catalogs_have_no_duplicate_or_empty_entries() {
        for language in [Language::English, Language::Vietnamese] {
            let keys = all_keys(language);
            let unique: BTreeSet<_> = keys.iter().copied().collect();
            assert_eq!(unique.len(), keys.len(), "duplicate key in {language:?}");
            for (key, text) in catalog(language) {
                assert!(!text.trim().is_empty(), "empty value for {key}");
            }
        }
    }

    #[test]
    fn placeholders_match_between_languages() {
        let english: std::collections::HashMap<_, _> = en::ENTRIES.iter().copied().collect();
        for (key, text) in vi::ENTRIES {
            if let Some(source) = english.get(key) {
                assert_eq!(
                    placeholders(text),
                    placeholders(source),
                    "placeholder mismatch for {key}"
                );
            }
        }
    }
}
