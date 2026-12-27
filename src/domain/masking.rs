//! Hiding personal data in result grids, by column name.
//! Port of `lib/dataMasking.ts`. It changes only what is drawn.

use crate::domain::format::display_text;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Email,
    Phone,
    Credential,
    NationalId,
    Financial,
}

const PATTERNS: [(Category, &[&str]); 5] = [
    (Category::Email, &["email", "e_mail", "mail"]),
    (
        Category::Phone,
        &["phone", "mobile", "tel", "telephone", "sdt"],
    ),
    (
        Category::Credential,
        &[
            "password",
            "passwd",
            "pwd",
            "token",
            "secret",
            "apikey",
            "api_key",
            "credential",
            "auth",
        ],
    ),
    (
        Category::NationalId,
        &[
            "cccd",
            "ssn",
            "nationalid",
            "national_id",
            "citizenid",
            "citizen_id",
            "cmnd",
        ],
    ),
    (
        Category::Financial,
        &[
            "salary",
            "income",
            "card",
            "cardnumber",
            "card_number",
            "iban",
            "accountnumber",
            "account_number",
        ],
    ),
];

/// Whether `word` stands in `name` on its own, bounded by `_`, `-` or an end.
fn has_word(name: &str, word: &str) -> bool {
    let bounded = |c: Option<char>| matches!(c, None | Some('_') | Some('-'));
    name.match_indices(word).any(|(start, _)| {
        bounded(name[..start].chars().next_back())
            && bounded(name[start + word.len()..].chars().next())
    })
}

pub fn category(column: &str) -> Option<Category> {
    let name = column.trim().to_lowercase();
    PATTERNS
        .iter()
        .find(|(_, words)| words.iter().any(|word| has_word(&name, word)))
        .map(|(category, _)| *category)
}

/// What a sensitive cell shows instead of its value.
pub fn mask(value: &Value, category: Category) -> String {
    let text = display_text(value);
    match category {
        Category::Credential => "[redacted]".to_string(),
        Category::Email => match text.rfind('@') {
            Some(at) if at > 0 => {
                let first: String = text.chars().take(1).collect();
                format!("{first}***@{}", &text[at + 1..])
            }
            _ => "[redacted]".to_string(),
        },
        Category::Phone | Category::NationalId | Category::Financial => {
            let digits: Vec<char> = text.chars().filter(char::is_ascii_digit).collect();
            let source = if digits.is_empty() {
                text.chars().collect()
            } else {
                digits
            };
            // Short values are hidden whole: a tail would be all of them.
            let kept = if source.len() > 4 { 4 } else { 0 };
            let hidden = (source.len() - kept).clamp(3, 8);
            let tail: String = source[source.len() - kept..].iter().collect();
            format!("{}{tail}", "*".repeat(hidden))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn columns_are_recognised_by_whole_words() {
        assert_eq!(category("user_email"), Some(Category::Email));
        assert_eq!(category("Password"), Some(Category::Credential));
        assert_eq!(category("card_number"), Some(Category::Financial));
        assert_eq!(category("hotel"), None);
        assert_eq!(category("author"), None);
    }

    #[test]
    fn values_keep_only_what_identifies_them_loosely() {
        assert_eq!(mask(&json!("an@x.vn"), Category::Email), "a***@x.vn");
        assert_eq!(mask(&json!("hunter2"), Category::Credential), "[redacted]");
        assert_eq!(mask(&json!("0901234567"), Category::Phone), "******4567");
        assert_eq!(mask(&json!("1234"), Category::Financial), "****");
    }
}
