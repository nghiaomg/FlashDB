//! Parameter placeholders and destructive-statement detection, ported from
//! `src/lib/queryGuard.ts`. Comments and string literals are never scanned.

use crate::backend::db::{Driver, split_sql_statements, string_literal};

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
    // DuckDB reads strings and comments as PostgreSQL does.
    let postgres = matches!(driver, Driver::Postgres | Driver::DuckDb);
    let mut tokens: Vec<(Kind, &str)> = Vec::new();
    let mut rest = sql;
    while let Some(first) = rest.chars().next() {
        let next = rest[first.len_utf8()..].chars().next();
        let (kind, length) = match first {
            '\'' => {
                // MySQL escapes with `\` in every string, PostgreSQL in E'…'.
                let escapes = mysql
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

/// A `:name` or `{{name}}` placeholder covering `tokens[start..end]`.
struct Placeholder<'a> {
    start: usize,
    end: usize,
    name: &'a str,
}

fn placeholders<'a>(tokens: &[(Kind, &'a str)]) -> Vec<Placeholder<'a>> {
    let text = |index: usize| tokens.get(index).map(|(_, text)| *text);
    let name = |index: usize| {
        tokens
            .get(index)
            .filter(|(kind, text)| {
                *kind == Kind::Word && !text.starts_with(|c: char| c.is_ascii_digit())
            })
            .map(|(_, text)| *text)
    };
    let skip_space = |index: usize| match tokens.get(index) {
        Some((Kind::Space, _)) => index + 1,
        _ => index,
    };
    let mut found = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        // `::` is PostgreSQL's cast operator.
        if text(index) == Some(":") && text(index + 1) == Some(":") {
            index += 2;
            continue;
        }
        if text(index) == Some(":") {
            if let Some(name) = name(index + 1) {
                found.push(Placeholder {
                    start: index,
                    end: index + 2,
                    name,
                });
                index += 2;
                continue;
            }
        }
        if text(index) == Some("{") && text(index + 1) == Some("{") {
            let at = skip_space(index + 2);
            let close = skip_space(at + 1);
            if let Some(name) = name(at) {
                if text(close) == Some("}") && text(close + 1) == Some("}") {
                    found.push(Placeholder {
                        start: index,
                        end: close + 2,
                        name,
                    });
                    index = close + 2;
                    continue;
                }
            }
        }
        index += 1;
    }
    found
}

/// Placeholder names in first-seen order, without duplicates.
pub fn extract_params(driver: Driver, sql: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for placeholder in placeholders(&tokenize(driver, sql)) {
        if !names.iter().any(|name| name == placeholder.name) {
            names.push(placeholder.name.to_string());
        }
    }
    names
}

/// Replaces each placeholder with its value as a quoted string literal.
pub fn bind_params(driver: Driver, sql: &str, values: &[(String, String)]) -> String {
    let tokens = tokenize(driver, sql);
    let mut out = String::new();
    let mut next = 0;
    for placeholder in placeholders(&tokens) {
        let Some((_, value)) = values.iter().find(|(name, _)| name == placeholder.name) else {
            continue;
        };
        out.extend(
            tokens[next..placeholder.start]
                .iter()
                .map(|(_, text)| *text),
        );
        out.push_str(&string_literal(driver, value));
        next = placeholder.end;
    }
    out.extend(tokens[next..].iter().map(|(_, text)| *text));
    out
}

/// Why a script should be confirmed before it runs; empty when it is harmless.
pub fn risks(driver: Driver, sql: &str) -> Vec<&'static str> {
    let words: Vec<String> = tokenize(driver, sql)
        .into_iter()
        .filter(|(kind, _)| matches!(kind, Kind::Word | Kind::Punct))
        .map(|(_, text)| text.to_ascii_uppercase())
        .collect();
    let has = |word: &str| words.iter().any(|item| item == word);
    let mut reasons = Vec::new();
    if has("DROP") {
        reasons.push("drop");
    }
    if has("TRUNCATE") {
        reasons.push("truncate");
    }
    if has("FLUSHALL") || has("FLUSHDB") {
        reasons.push("flush");
    }
    // Each statement needs its own WHERE, so look no further than the next `;`.
    for statement in words.split(|word| word == ";") {
        for (verb, reason) in [("DELETE", "deleteAll"), ("UPDATE", "updateAll")] {
            if let Some(at) = statement.iter().position(|word| word == verb) {
                // `ON DELETE`, `FOR UPDATE` and `ON UPDATE` are clauses, not statements.
                let clause = at > 0 && matches!(statement[at - 1].as_str(), "ON" | "FOR");
                if !clause
                    && !statement[at..].iter().any(|word| word == "WHERE")
                    && !reasons.contains(&reason)
                {
                    reasons.push(reason);
                }
            }
        }
    }
    reasons
}

/// Whether a transaction is open after `script` ran, `open` being the state
/// before. `failed` scripts may have run their first statements only, so they
/// can open a transaction but never close one.
pub fn transaction_after(driver: Driver, script: &str, open: bool, failed: bool) -> bool {
    split_sql_statements(driver, script)
        .iter()
        .fold(open, |open, statement| {
            let words = top_words(driver, statement);
            let word = |index: usize| words.get(index).map(String::as_str).unwrap_or("");
            match (word(0), word(1)) {
                ("begin", _) | ("start", "transaction") => true,
                _ if failed => open,
                // Back to a savepoint: the transaction goes on.
                ("rollback", "to") => open,
                ("rollback" | "commit" | "end" | "abort", _) => false,
                // MySQL commits before it changes a schema.
                ("create" | "alter" | "drop" | "truncate" | "rename", _)
                    if driver == Driver::MySql =>
                {
                    false
                }
                _ => open,
            }
        })
}

fn top_words(driver: Driver, statement: &str) -> Vec<String> {
    tokenize(driver, statement)
        .iter()
        .filter(|(kind, _)| *kind == Kind::Word)
        .map(|(_, text)| text.to_ascii_lowercase())
        .collect()
}

/// `statement` cut to `limit` rows from `offset`, when it is a plain read that
/// sets no bounds of its own.
pub fn page_query(driver: Driver, statement: &str, limit: usize, offset: usize) -> Option<String> {
    let tokens = tokenize(driver, statement);
    let mut depth = 0i32;
    let mut words = Vec::new();
    let mut body = String::new();
    for (kind, text) in tokens {
        match (kind, text) {
            (Kind::Punct, "(") => depth += 1,
            (Kind::Punct, ")") => depth -= 1,
            (Kind::Punct, ";") if depth == 0 => continue,
            (Kind::Word, _) if depth == 0 => words.push(text.to_ascii_lowercase()),
            _ => {}
        }
        body.push_str(text);
    }
    let bounded = [
        "limit", "offset", "fetch", "for", "into", "insert", "update", "delete",
    ];
    if !matches!(words.first()?.as_str(), "select" | "with")
        || words.iter().any(|word| bounded.contains(&word.as_str()))
    {
        return None;
    }
    // On its own line, past any comment the statement ends with.
    Some(format!("{}\nLIMIT {limit} OFFSET {offset}", body.trim()))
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

    #[test]
    fn finds_placeholders_outside_literals_comments_and_casts() {
        let sql = "select :id::int, {{ name }}, ':no', '{{no}}' -- :no\n/* :no */ where a = :id";
        assert_eq!(extract_params(Driver::Postgres, sql), ["id", "name"]);
        assert!(extract_params(Driver::Postgres, "select a[1:2], '10:30'").is_empty());
    }

    #[test]
    fn binds_values_as_escaped_literals() {
        let values = vec![("v".to_string(), r"O'Hara\".to_string())];
        assert_eq!(
            bind_params(Driver::Postgres, "select :v, ':v', {{v}}", &values),
            r"select 'O''Hara\', ':v', 'O''Hara\'"
        );
        assert_eq!(
            bind_params(Driver::MySql, "select :v", &values),
            r"select 'O''Hara\\'"
        );
    }

    #[test]
    fn flags_destructive_statements_only() {
        assert!(risks(Driver::Postgres, "select 'drop table x' -- delete from y").is_empty());
        assert!(risks(Driver::Postgres, "delete from t where id = 1").is_empty());
        assert!(risks(Driver::Postgres, "select * from t for update").is_empty());
        assert_eq!(risks(Driver::Postgres, "DROP TABLE t"), ["drop"]);
        assert_eq!(risks(Driver::Postgres, "delete from t"), ["deleteAll"]);
        assert_eq!(
            risks(Driver::Postgres, "update t set a = 1; select 1 where true"),
            ["updateAll"]
        );
        assert_eq!(risks(Driver::Postgres, "truncate t"), ["truncate"]);
    }

    #[test]
    fn follows_the_transaction_state() {
        let after = |sql, open| transaction_after(Driver::Postgres, sql, open, false);
        assert!(after("BEGIN", false));
        assert!(after("start transaction; select 1", false));
        assert!(after("rollback to savepoint a", true));
        assert!(!after("select 1; commit", true));
        assert!(!after("begin; delete from a; rollback", false));
        assert!(transaction_after(
            Driver::Postgres,
            "begin; boom; commit",
            false,
            true
        ));
        assert!(!transaction_after(
            Driver::MySql,
            "create table a (id int)",
            true,
            false
        ));
    }

    #[test]
    fn pages_only_unbounded_reads() {
        let page = |sql| page_query(Driver::Postgres, sql, 11, 20);
        assert_eq!(
            page("select * from a; ").as_deref(),
            Some("select * from a\nLIMIT 11 OFFSET 20")
        );
        assert_eq!(
            page("with x as (select 1 limit 1) select * from x -- all").as_deref(),
            Some("with x as (select 1 limit 1) select * from x -- all\nLIMIT 11 OFFSET 20")
        );
        for sql in [
            "select * from a limit 5",
            "select * from a for update",
            "select * into b from a",
            "with x as (select 1) delete from a",
            "update a set b = 1",
            "show tables",
        ] {
            assert_eq!(page(sql), None, "{sql}");
        }
    }
}
