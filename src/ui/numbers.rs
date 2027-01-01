//! Numbers as the interface shows them: counts of rows and pages, with the
//! digits grouped by three in the way the language writes them.

use crate::i18n::{self, Language};

/// A count with its digits grouped: `1,500,000` in English and `1.500.000`
/// in Vietnamese.
pub fn count_text(count: i64) -> String {
    group_digits(count, separator(i18n::current()))
}

/// The character that groups digits in a language: a comma in English and
/// Chinese, a full stop in Vietnamese and German, a thin space in French and
/// a no-break space in the Slavic and Nordic languages.
pub fn separator(language: Language) -> char {
    match language {
        Language::Vietnamese
        | Language::German
        | Language::Spanish
        | Language::PortugueseBrazil
        | Language::Italian
        | Language::Dutch
        | Language::Turkish
        | Language::Indonesian => '.',
        Language::French => '\u{202f}',
        Language::Russian
        | Language::Ukrainian
        | Language::Polish
        | Language::Czech
        | Language::Swedish => '\u{a0}',
        _ => ',',
    }
}

fn group_digits(count: i64, separator: char) -> String {
    let digits = count.unsigned_abs().to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if count < 0 {
        text.push('-');
    }
    for (index, digit) in digits.char_indices() {
        // A separator goes before every group of three counted from the right.
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(separator);
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::group_digits;

    #[test]
    fn digits_are_grouped_by_three_from_the_right() {
        assert_eq!(group_digits(7, ','), "7");
        assert_eq!(group_digits(200, ','), "200");
        assert_eq!(group_digits(1_000, ','), "1,000");
        assert_eq!(group_digits(1_500_000, ','), "1,500,000");
        assert_eq!(group_digits(1_500_000, '.'), "1.500.000");
    }

    #[test]
    fn a_negative_count_keeps_its_sign_in_front() {
        assert_eq!(group_digits(-1_200, '.'), "-1.200");
    }
}
