//! Reads SQL the way each database does. The splitter and every check are built
//! on this.

use crate::core::model::driver::Driver;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Word,
    Literal,
    Quoted,
    Comment,
    Punct,
    Space,
}

/// Splits `sql` the way `driver`'s own lexer reads it. The splitter and every
/// check are built on this, so that none of them sees code where the database
/// sees a string or a comment, or the other way round.
pub(crate) fn tokenize(driver: Driver, sql: &str) -> Vec<(Kind, &str)> {
    let mysql = driver == Driver::MySql;
    // MySQL and ClickHouse escape with `\` inside a string.
    let backslash_strings = matches!(driver, Driver::MySql | Driver::ClickHouse);
    // DuckDB reads strings and comments as PostgreSQL does.
    let postgres = matches!(driver, Driver::Postgres | Driver::DuckDb);
    let mut tokens: Vec<(Kind, &str)> = Vec::new();
    let mut rest = sql;
    while let Some(first) = rest.chars().next() {
        let next = rest[first.len_utf8()..].chars().next();
        let (kind, length) = match first {
            '\'' => {
                // MySQL and ClickHouse escape with `\` in every string, PostgreSQL in E'…'.
                let escapes = backslash_strings
                    || tokens.last().is_some_and(|(kind, text)| {
                        *kind == Kind::Word && text.eq_ignore_ascii_case("e")
                    });
                (Kind::Literal, quoted_length(rest, escapes))
            }
            // A string to MySQL unless ANSI_QUOTES is set, a name elsewhere.
            '"' => (Kind::Quoted, quoted_length(rest, mysql)),
            '`' => (Kind::Quoted, quoted_length(rest, false)),
            // MySQL wants a space after `--`: `1--1` is arithmetic there.
            '-' if next == Some('-')
                && (!mysql
                    || rest[2..]
                        .chars()
                        .next()
                        .is_none_or(|c| c.is_whitespace() || c.is_control())) =>
            {
                (Kind::Comment, line_length(rest))
            }
            '#' if mysql => (Kind::Comment, line_length(rest)),
            '/' if next == Some('*') => (Kind::Comment, comment_length(rest, postgres)),
            '$' if postgres => match dollar_quoted_length(rest) {
                Some(length) => (Kind::Literal, length),
                None => (Kind::Punct, 1),
            },
            c if c.is_whitespace() => (Kind::Space, rest.len() - rest.trim_start().len()),
            c if is_word(c) => {
                let end = rest
                    .find(|c: char| !(is_word(c) || c == '$'))
                    .unwrap_or(rest.len());
                (Kind::Word, end)
            }
            c => (Kind::Punct, c.len_utf8()),
        };
        tokens.push((kind, &rest[..length]));
        rest = &rest[length..];
    }
    tokens
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The quoted text `text` starts with, quotes included. A doubled quote does
/// not end it; unterminated, it runs to the end.
fn quoted_length(text: &str, backslash_escapes: bool) -> usize {
    let mut chars = text.char_indices();
    let Some((_, quote)) = chars.next() else {
        return text.len();
    };
    let mut chars = chars.peekable();
    while let Some((at, c)) = chars.next() {
        if backslash_escapes && c == '\\' {
            chars.next();
        } else if c == quote && chars.next_if(|(_, c)| *c == quote).is_none() {
            return at + quote.len_utf8();
        }
    }
    text.len()
}

fn line_length(text: &str) -> usize {
    text.find(['\n', '\r']).unwrap_or(text.len())
}

/// PostgreSQL's block comments nest; MySQL's end at the first `*/`.
fn comment_length(text: &str, nests: bool) -> usize {
    let bytes = text.as_bytes();
    let (mut at, mut depth) = (2, 1);
    while at + 1 < bytes.len() {
        match &bytes[at..at + 2] {
            b"*/" => {
                at += 2;
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            b"/*" if nests => {
                at += 2;
                depth += 1;
            }
            _ => at += 1,
        }
    }
    text.len()
}

/// `$$…$$` or `$tag$…$tag$` at the start of `text`; `$1` is a parameter.
fn dollar_quoted_length(text: &str) -> Option<usize> {
    let tag_end = 1 + text[1..].find('$')?;
    let tag = &text[1..tag_end];
    let is_tag = tag.chars().all(is_word) && !tag.starts_with(|c: char| c.is_ascii_digit());
    if !is_tag {
        return None;
    }
    let mark = &text[..=tag_end];
    Some(
        text[mark.len()..]
            .find(mark)
            .map_or(text.len(), |at| mark.len() * 2 + at),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(driver: Driver, sql: &str) -> Vec<&str> {
        tokenize(driver, sql)
            .into_iter()
            .filter(|(kind, _)| *kind == Kind::Word)
            .map(|(_, text)| text)
            .collect()
    }

    #[test]
    fn reads_strings_and_comments_as_each_database_does() {
        let postgres = |sql| words(Driver::Postgres, sql);
        let mysql = |sql| words(Driver::MySql, sql);
        assert_eq!(postgres("a $q$ ' $q$ b"), ["a", "b"]);
        assert_eq!(postgres("a $$ ; $$ $1 b"), ["a", "1", "b"]);
        assert_eq!(postgres("a /* x /* y */ ' */ b"), ["a", "b"]);
        assert_eq!(postgres("a E'\\'' b"), ["a", "E", "b"]);
        assert_eq!(postgres("a '\\' b"), ["a", "b"]);
        assert_eq!(postgres("a # b"), ["a", "b"]);
        assert_eq!(postgres("a --b\nc"), ["a", "c"]);
        assert_eq!(mysql("a # b\nc"), ["a", "c"]);
        assert_eq!(mysql("a --1 b"), ["a", "1", "b"]);
        assert_eq!(mysql("a -- 1\nb"), ["a", "b"]);
        assert_eq!(mysql(r#"a "x\"; y" b"#), ["a", "b"]);
        assert_eq!(mysql("a `x;y` b"), ["a", "b"]);
    }
}
