//! Cutting a script into statements the way the database would.

use crate::core::model::driver::Driver;
use crate::core::sql::lexer::{Kind, tokenize};

pub fn leading_keyword(sql: &str) -> Option<String> {
    let mut rest = sql.trim_start();
    loop {
        if rest.starts_with("--") {
            match rest.find('\n') {
                Some(pos) => rest = rest[pos + 1..].trim_start(),
                None => return None,
            }
        } else if rest.starts_with("/*") {
            match rest.find("*/") {
                Some(pos) => rest = rest[pos + 2..].trim_start(),
                None => return None,
            }
        } else {
            break;
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
        .collect();
    if word.is_empty() {
        None
    } else {
        Some(word.to_ascii_uppercase())
    }
}

pub fn split_sql_statements(driver: Driver, sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut statement = String::new();
    // Comments alone are no statement. MySQL runs the text of `/*! … */`.
    let mut code = false;
    for (kind, text) in tokenize(driver, sql)
        .into_iter()
        .chain([(Kind::Punct, ";")])
    {
        if (kind, text) == (Kind::Punct, ";") {
            if code {
                out.push(statement.trim().to_string());
            }
            statement.clear();
            code = false;
            continue;
        }
        code |= match kind {
            Kind::Space => false,
            Kind::Comment => driver == Driver::MySql && is_executable_comment(text),
            _ => true,
        };
        statement.push_str(text);
    }
    out
}

/// Each statement of a script with the byte range it covers, from its first
/// word to the `;` that ends it (or to the end of the script).
pub fn statement_spans(driver: Driver, sql: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut spans = Vec::new();
    let mut statement = String::new();
    let mut code = false;
    // A statement's range starts after the `;` before it, so comments in front
    // of it belong to it, as they do in its text.
    let mut start = 0;
    let mut offset = 0;
    for (kind, text) in tokenize(driver, sql)
        .into_iter()
        .chain([(Kind::Punct, ";")])
    {
        let at = offset;
        offset += text.len();
        if (kind, text) == (Kind::Punct, ";") {
            if code {
                spans.push((start..at, statement.trim().to_string()));
            }
            statement.clear();
            code = false;
            start = offset;
            continue;
        }
        code |= match kind {
            Kind::Space => false,
            Kind::Comment => driver == Driver::MySql && is_executable_comment(text),
            _ => true,
        };
        statement.push_str(text);
    }
    spans
}

/// The statement the cursor is in, or the nearest one when the cursor is
/// between statements. Scripts of other kinds have no statements to pick, so
/// the caller runs their whole text.
pub fn statement_at(driver: Driver, sql: &str, cursor: usize) -> Option<String> {
    statement_spans(driver, sql)
        .into_iter()
        .min_by_key(|(range, _)| {
            if cursor < range.start {
                range.start - cursor
            } else {
                cursor.saturating_sub(range.end)
            }
        })
        .map(|(_, text)| text)
}

/// A comment MySQL or MariaDB runs as SQL.
pub fn is_executable_comment(comment: &str) -> bool {
    comment.starts_with("/*!") || comment.starts_with("/*M!")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::driver::Driver;

    #[test]
    fn the_statement_under_the_cursor_is_picked() {
        let script = "select 1;\nselect 2 from t;\n-- note\nselect 3";
        assert_eq!(
            statement_at(Driver::Postgres, script, 3).as_deref(),
            Some("select 1")
        );
        assert_eq!(
            statement_at(Driver::Postgres, script, 14).as_deref(),
            Some("select 2 from t")
        );
        // The end of the script is the last statement, after its comment.
        assert_eq!(
            statement_at(Driver::Postgres, script, script.len()).as_deref(),
            Some("-- note\nselect 3")
        );
        // Between statements the nearest one is taken: here the second.
        assert_eq!(
            statement_at(Driver::Postgres, "select 1;   select 2", 11).as_deref(),
            Some("select 2")
        );
        assert_eq!(statement_at(Driver::Postgres, "  ; ", 1), None);
    }

    #[test]
    fn spans_cover_the_script_they_come_from() {
        let script = "select 'a;b' as x; /* c */ update t set a = 1 where b = \"q\"";
        let spans = statement_spans(Driver::Postgres, script);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].1, "select 'a;b' as x");
        assert_eq!(&script[spans[0].0.clone()], "select 'a;b' as x");
        assert_eq!(spans[1].1, "/* c */ update t set a = 1 where b = \"q\"");
        assert_eq!(script[spans[1].0.clone()].trim(), spans[1].1.as_str());
        // The tokens together are the script, so no offset is lost.
        let joined: String = tokenize(Driver::Postgres, script)
            .iter()
            .map(|(_, text)| *text)
            .collect();
        assert_eq!(joined, script);
    }

    #[test]
    fn leading_keyword_skips_comments() {
        assert_eq!(
            leading_keyword("  -- note\n /* block */ SELECT 1").as_deref(),
            Some("SELECT")
        );
        assert_eq!(
            leading_keyword("/* only a comment */ UPDATE t SET a = 1").as_deref(),
            Some("UPDATE")
        );
        assert_eq!(leading_keyword("-- nothing else"), None);
    }

    #[test]
    fn a_backslash_escapes_a_quote_only_where_the_engine_says_so() {
        let sql = r"SELECT 'C:\'; SELECT 2";
        assert_eq!(split_sql_statements(Driver::Postgres, sql).len(), 2);
        assert_eq!(split_sql_statements(Driver::MySql, sql).len(), 1);
        let escaped = r"SELECT E'a\';b'; SELECT 2";
        assert_eq!(split_sql_statements(Driver::Postgres, escaped).len(), 2);
    }

    #[test]
    fn split_sql_statements_handles_quotes_and_comments() {
        let sql = "SELECT ';' AS x; -- a; comment\nSELECT 2; /* block; */ SELECT 3";
        assert_eq!(split_sql_statements(Driver::Postgres, sql).len(), 3);
        let function =
            "CREATE FUNCTION f() RETURNS void AS $$ BEGIN; END; $$ LANGUAGE plpgsql; SELECT 1;";
        let parts = split_sql_statements(Driver::Postgres, function);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].contains("BEGIN; END;"));
        assert_eq!(leading_keyword(&parts[0]).as_deref(), Some("CREATE"));
    }
}
