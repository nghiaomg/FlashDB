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

/// A comment MySQL or MariaDB runs as SQL.
pub fn is_executable_comment(comment: &str) -> bool {
    comment.starts_with("/*!") || comment.starts_with("/*M!")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::driver::Driver;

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
