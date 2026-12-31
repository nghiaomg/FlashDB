//! The activity log: what was run, on which connection, and how it went.
//! Passwords and tokens are masked before an entry is stored.

use crate::core::export::guard_formula;
use crate::core::model::driver::Driver;
use crate::core::security::secrets::{is_password_name, is_secret_name};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MASK: &str = "•••";
/// Longer statements are cut: a restore runs thousands of rows.
const MAX_TEXT: usize = 1000;
pub const LIMIT: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Entry {
    pub ts: i64,
    pub connection: String,
    pub statement: String,
    pub duration_ms: u64,
    pub rows: Option<u64>,
    pub error: Option<String>,
}

fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
}

/// Whether the statement may carry a credential anywhere among its values.
fn is_sensitive(statement: &str) -> bool {
    words(statement).any(|word| {
        is_secret_name(&word)
            || matches!(
                word.as_str(),
                "identified" | "auth" | "requirepass" | "masterauth" | "setuser"
            )
    })
}

/// Replaces every quoted or `$tag$` literal.
fn mask_literals(text: &str, quotes: &[char], backslash: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| c == '$' || quotes.contains(&c)) {
        let open = if rest[at..].starts_with('$') {
            let tag = rest[at + 1..]
                .find('$')
                .filter(|end| {
                    rest[at + 1..at + 1 + end]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
                .map(|end| &rest[at..at + end + 2]);
            match tag {
                Some(tag) => tag,
                None => {
                    out.push_str(&rest[..=at]);
                    rest = &rest[at + 1..];
                    continue;
                }
            }
        } else {
            &rest[at..at + 1]
        };
        out.push_str(&rest[..at]);
        out.push_str(open);
        out.push_str(MASK);
        let body = &rest[at + open.len()..];
        // A doubled or escaped quote does not end the literal.
        let mut end = None;
        let mut skip = 0;
        for (index, c) in body.char_indices() {
            if index < skip {
                continue;
            }
            if c == '\\' && open != "$" && backslash {
                skip = index + 2;
            } else if body[index..].starts_with(open) {
                let after = index + open.len();
                if open.len() == 1 && body[after..].starts_with(open) {
                    skip = after + 1;
                } else {
                    end = Some(after);
                    break;
                }
            }
        }
        match end {
            Some(end) => {
                out.push_str(open);
                rest = &body[end..];
            }
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn mask_json(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (name, value) in map.iter_mut() {
                if is_secret_name(name) {
                    *value = Value::from(MASK);
                } else {
                    mask_json(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_json),
        _ => {}
    }
}

/// Whether the statement spells out a password. Such a statement is kept out
/// of the query history: masked there, running it again would set the mask.
pub fn holds_password(statement: &str) -> bool {
    let named = words(statement).any(|word| {
        is_password_name(&word)
            || matches!(
                word.as_str(),
                "token"
                    | "secret"
                    | "api_key"
                    | "apikey"
                    | "private_key"
                    | "access_key"
                    | "credential"
            )
            || ["identified", "requirepass", "masterauth"]
                .iter()
                .any(|part| word.contains(part))
            || word == "auth"
            || word == "setuser"
    });
    // A URL with userinfo in it holds a password too.
    let url = crate::core::security::redact::redact_credentials(statement) != statement;
    (named || url) && !statement.contains(MASK) && mask(statement.trim()).contains(MASK)
}

/// Whether `driver` reads `\` as an escape inside a string literal.
/// PostgreSQL and DuckDB do not: `'C:\temp\'` ends at its second quote.
fn backslash_escapes(driver: Driver) -> bool {
    matches!(driver, Driver::MySql | Driver::ClickHouse)
}

fn mask(text: &str) -> String {
    mask_with(text, true)
}

fn mask_with(text: &str, backslash: bool) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) if value.is_object() => {
            mask_json(&mut value);
            value.to_string()
        }
        // Redis and `\password` style values stand unquoted, and a Redis
        // script holds one command a line.
        _ if is_sensitive(text) => mask_literals(text, &['\'', '"'], backslash)
            .split('\n')
            .map(mask_unquoted)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => text.to_string(),
    }
}

/// Masks the values of one line that stand without quotes.
fn mask_unquoted(line: &str) -> String {
    let command = words(line).next().unwrap_or_default();
    let takes_secrets = matches!(
        command.as_str(),
        "auth"
            | "acl"
            | "config"
            | "hset"
            | "hsetnx"
            | "hmset"
            | "set"
            | "setex"
            | "psetex"
            | "setnx"
            | "getset"
            | "append"
            | "mset"
            | "msetnx"
    );
    if !takes_secrets || !is_sensitive(line) {
        return mask_bare_values(line);
    }
    let keep = if command == "auth" { 1 } else { 2 };
    let head: Vec<&str> = line.split_whitespace().take(keep).collect();
    format!("{} {MASK}", head.join(" "))
}

/// `statement` as it may be stored, for a database of `driver`.
pub fn sanitize_for(driver: Driver, statement: &str) -> String {
    let mut clean = mask_with(statement.trim(), backslash_escapes(driver));
    if let Some((end, _)) = clean.char_indices().nth(MAX_TEXT) {
        clean.truncate(end);
        clean.push('…');
    }
    clean
}

/// Masks `password=value` written without quotes.
fn mask_bare_values(text: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|part| match part.split_once('=') {
            Some((name, value)) if is_secret_name(name) && !value.trim().is_empty() => {
                if value.starts_with('\'') {
                    part.to_string()
                } else {
                    let space = &value[value.trim_end().len()..];
                    format!("{name}={MASK}{space}")
                }
            }
            _ => part.to_string(),
        })
        .collect()
}

/// An error of `statement`: servers quote values back.
pub fn sanitize_error(error: &str, statement: &str) -> String {
    if is_sensitive(statement) || is_sensitive(error) {
        mask_literals(
            error.split("DETAIL").next().unwrap_or(""),
            &['\'', '"'],
            true,
        )
    } else {
        error.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    All,
    Changes,
    Errors,
}

/// Whether the statement changed something, going by its first word.
pub fn is_change(statement: &str) -> bool {
    let text = statement.trim_start();
    let first = words(text).next().unwrap_or_default();
    !matches!(
        first.as_str(),
        "select" | "show" | "explain" | "with" | "describe" | "desc" | "get" | "find"
    )
}

impl Entry {
    pub fn matches(&self, kind: Kind, needle: &str) -> bool {
        let kind = match kind {
            Kind::All => true,
            Kind::Changes => is_change(&self.statement),
            Kind::Errors => self.error.is_some(),
        };
        let needle = needle.trim().to_lowercase();
        kind && (needle.is_empty()
            || self.statement.to_lowercase().contains(&needle)
            || self.connection.to_lowercase().contains(&needle))
    }
}

pub fn to_csv(entries: &[&Entry]) -> String {
    let field = |text: &str| format!("\"{}\"", guard_formula(text).replace('"', "\"\""));
    let mut out = "time,connection,duration_ms,rows,statement,error\n".to_string();
    for entry in entries {
        let time = chrono::DateTime::from_timestamp_millis(entry.ts)
            .map(|time| time.to_rfc3339())
            .unwrap_or_default();
        out += &format!(
            "{time},{},{},{},{},{}\n",
            field(&entry.connection),
            entry.duration_ms,
            entry.rows.map(|rows| rows.to_string()).unwrap_or_default(),
            field(&entry.statement),
            field(entry.error.as_deref().unwrap_or("")),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_backslashes_do_not_escape_a_quote() {
        let sql = r"UPDATE t SET path = 'C:\temp\', api_key = 'sk-123'";
        assert!(!sanitize_for(Driver::Postgres, sql).contains("sk-123"));
        // MySQL does read `\'` as an escaped quote, so the same text is one literal there.
        let my = r"UPDATE t SET note = 'it\'s', api_key = 'sk-9'";
        assert!(!sanitize_for(Driver::MySql, my).contains("sk-9"));
    }

    #[test]
    fn credentials_are_masked_before_storing() {
        for statement in [
            "CREATE ROLE a PASSWORD 'hunter2'",
            "CREATE ROLE a PASSWORD $x$hunter2$x$",
            "CREATE USER a IDENTIFIED BY \"hunter2\"",
            "ALTER ROLE a PASSWORD 'it''s hunter2'",
            "INSERT INTO t (password) VALUES ('hunter2')",
            "UPDATE t SET api_key=hunter2",
            "AUTH hunter2",
            "CONFIG SET requirepass hunter2",
            r#"{"createUser":"a","pwd":"hunter2"}"#,
        ] {
            let clean = sanitize_for(Driver::Postgres, statement);
            assert!(!clean.contains("hunter2"), "{statement} -> {clean}");
        }
        assert_eq!(
            sanitize_for(Driver::Postgres, "SELECT 'x' FROM t"),
            "SELECT 'x' FROM t"
        );
        assert!(!sanitize_error("bad value \"hunter2\"", "SET password = 1").contains("hunter2"));
    }

    #[test]
    fn only_statements_with_a_password_stay_out_of_history() {
        assert!(holds_password("alter role a password 'hunter2'"));
        assert!(holds_password("AUTH hunter2"));
        assert!(holds_password(r#"{"createUser":"a","pwd":"hunter2"}"#));
        assert!(!holds_password("SELECT password FROM users"));
        assert!(!holds_password("SELECT * FROM tokens WHERE name = 'x'"));
        for statement in [
            "HSET user:1 pass hunter2",
            "HSET cfg smtp_pass hunter2",
            "SETEX session:pass 60 hunter2",
            "SELECT dblink_connect('host=db pass=hunter2')",
        ] {
            assert!(holds_password(statement), "{statement}");
            assert!(
                !sanitize_for(Driver::Postgres, statement).contains("hunter2"),
                "{statement}"
            );
        }
        // Wherever it stands in a script of several commands.
        for script in [
            "GET a\nAUTH hunter2",
            "GET a\nHSET user:1 pass hunter2\nGET b",
        ] {
            assert!(holds_password(script), "{script}");
            assert!(
                !sanitize_for(Driver::Postgres, script).contains("hunter2"),
                "{script}"
            );
        }
        assert!(sanitize_for(Driver::Redis, "GET a\nAUTH hunter2").starts_with("GET a\n"));
        assert!(!holds_password("HGET user:1 pass"));
        assert!(!holds_password(
            "SELECT * FROM flights WHERE passenger = 'x'"
        ));
    }

    #[test]
    fn filters_and_exports() {
        let entry = Entry {
            statement: "=1+1".into(),
            connection: "shop".into(),
            ..Entry::default()
        };
        assert!(entry.matches(Kind::Changes, "SHOP"));
        assert!(!entry.matches(Kind::Errors, ""));
        assert!(to_csv(&[&entry]).contains("\"'=1+1\""));
    }
}
