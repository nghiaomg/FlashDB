//! Keeps database accounts and passwords away from the model in the chat mode.
//!
//! Three layers: scripts that reach for credentials are not run at all, every
//! known secret is cut out of what is sent, and results and error messages are
//! masked. A name check cannot see through a view or function that already
//! exists in the database; a login with few rights is what closes that.

use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::security::redact::redact_credentials;
use crate::core::sql::lexer::{Kind, tokenize};
use crate::core::sql::split::split_sql_statements;
use serde_json::{Map, Value};

pub const HIDDEN: &str = "[hidden]";

/// Catalogs and functions that show accounts, passwords, server files or
/// other sessions' statements. Matched anywhere in the script, quoted or not,
/// so that no quoting trick hides one.
const NAMES: &[&str] = &[
    "pg_authid",
    "pg_shadow",
    "pg_user",
    "pg_roles",
    "pg_group",
    "pg_auth_members",
    "pg_user_mapping",
    "pg_user_mappings",
    "pg_subscription",
    "pg_stat_activity",
    "pg_stat_get_activity",
    "pg_stat_ssl",
    "pg_stat_replication",
    "pg_stat_subscription",
    "pg_stat_wal_receiver",
    "pg_stat_statements",
    "pg_settings",
    "pg_file_settings",
    "pg_show_all_settings",
    "pg_hba_file_rules",
    "pg_ident_file_mappings",
    "pg_foreign_server",
    "pg_foreign_data_wrapper",
    "user_mappings",
    "user_mapping_options",
    "foreign_server_options",
    "processlist",
    "user_privileges",
    "user_attributes",
    "applicable_roles",
    "enabled_roles",
    "performance_schema",
    "current_user",
    "session_user",
    "current_role",
    "system_user",
    "pg_get_userbyid",
    "getpgusername",
    "current_setting",
    "set_config",
    "pg_read_file",
    "pg_read_binary_file",
    "pg_ls_dir",
    "pg_stat_file",
    "lo_import",
    "lo_export",
    "load_file",
    "load_extension",
    "dblink",
    "query_to_xml",
    "query_to_xmlschema",
    "query_to_xml_and_xmlschema",
    "table_to_xml",
    "cursor_to_xml",
    "schema_to_xml",
    "database_to_xml",
    "duckdb_secrets",
    "duckdb_settings",
    "which_secret",
    "getenv",
    "glob",
    "sniff_csv",
];

/// Files DuckDB opens when their name stands where a table would.
const FILE_ENDINGS: &[&str] = &[
    ".json", ".jsonl", ".ndjson", ".csv", ".tsv", ".txt", ".parquet", ".db", ".duckdb", ".gz",
    ".zst", ".xlsx",
];

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// Whether the chat must not run `sql`, approved or not.
pub fn reaches_credentials(driver: Driver, sql: &str) -> bool {
    let lower = sql.to_ascii_lowercase();
    let all = words(&lower);
    // Spellings that hide a name from the check, or run text built at runtime.
    let hidden = lower.contains("u&\"")
        || lower.contains("u&'")
        || lower.contains("/*!")
        || lower.contains("/*m!");
    let named = all.iter().any(|word| NAMES.contains(word))
        || lower.contains("flashdb.json")
        || ["mysql.", "`mysql`", "\"mysql\"", "sys.", "`sys`"]
            .iter()
            .any(|schema| lower.contains(schema))
        || lower.replace(char::is_whitespace, "").contains("user()");
    // `use mysql` would put the account tables within reach unqualified.
    let switches = driver == Driver::MySql && all.contains(&"use") && all.contains(&"mysql");
    let files = driver == Driver::DuckDb
        && (all
            .iter()
            .any(|word| word.starts_with("read_") || word.starts_with("parquet_"))
            || FILE_ENDINGS.iter().any(|ending| {
                lower.match_indices(ending).any(|(at, _)| {
                    !lower[at + ending.len()..]
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
            }));
    hidden
        || named
        || switches
        || files
        || split_sql_statements(driver, &lower)
            .iter()
            .any(|statement| forbidden_kind(driver, statement))
}

fn forbidden_kind(driver: Driver, statement: &str) -> bool {
    // A comment in front must not hide what kind of statement this is.
    let code: String = tokenize(driver, statement)
        .into_iter()
        .filter(|(kind, _)| *kind != Kind::Comment)
        .map(|(_, text)| text)
        .collect();
    let all = words(&code);
    let first = all.first().copied().unwrap_or("");
    let second = all.get(1).copied().unwrap_or("");
    let account = |word: &&str| matches!(*word, "user" | "role" | "password" | "identified");
    match first {
        "copy" | "do" | "prepare" | "execute" | "call" | "attach" | "install" | "load"
        | "pragma" | "grant" | "revoke" | "import" | "export" => true,
        "show" => !matches!(
            second,
            "tables" | "columns" | "index" | "indexes" | "databases" | "schemas" | "full"
        ),
        "set" => all.iter().any(account),
        "create" | "alter" | "drop" => {
            // Code hides what it reads; accounts carry passwords.
            all.iter()
                .take(6)
                .any(|word| matches!(*word, "function" | "procedure" | "server" | "subscription"))
                || matches!(second, "user" | "role" | "group")
        }
        _ => false,
    }
}

/// The accounts and passwords the app knows.
#[derive(Debug, Clone, Default)]
pub struct Secrets {
    passwords: Vec<String>,
    accounts: Vec<String>,
}

impl Secrets {
    pub fn collect<'a>(
        connections: impl IntoIterator<Item = &'a ConnectionConfig>,
        api_key: &str,
    ) -> Self {
        let mut secrets = Secrets::default();
        secrets.passwords.push(api_key.to_string());
        for config in connections {
            secrets.passwords.extend(
                [
                    &config.password,
                    &config.ssh_password,
                    &config.ssh_passphrase,
                ]
                .into_iter()
                .cloned(),
            );
            secrets.passwords.extend(
                config
                    .options
                    .iter()
                    .filter(|(key, _)| is_secret_name(key))
                    .map(|(_, value)| value.clone()),
            );
            secrets
                .accounts
                .extend([config.user.clone(), config.ssh_user.clone()]);
        }
        secrets.passwords.retain(|s| s.len() >= 3);
        secrets.accounts.retain(|s| s.len() >= 3);
        // Longest first, so that one secret inside another goes whole.
        secrets
            .passwords
            .sort_by_key(|s| std::cmp::Reverse(s.len()));
        secrets
    }

    /// Cuts passwords and credentials in addresses out of anything sent.
    pub fn redact(&self, text: &str) -> String {
        let text = self
            .passwords
            .iter()
            .fold(text.to_string(), |text, secret| cut(&text, secret));
        redact_credentials(&text)
    }

    /// Also cuts account names, for text that comes from the database. Not for
    /// schema or questions, where `admin` or `root` may be ordinary words.
    pub fn redact_database_text(&self, text: &str) -> String {
        self.accounts
            .iter()
            .fold(self.redact(text), |text, account| cut(&text, account))
    }

    /// A server error without the values it quotes: names that stand in the
    /// script stay, anything else is data.
    pub fn error(&self, error: &str, sql: &str) -> String {
        let error = error.split("DETAIL").next().unwrap_or("");
        let sql = sql.to_lowercase();
        let mut out = String::new();
        let mut rest = error;
        while let Some(start) = rest.find(['"', '\'', '`']) {
            let quote = rest[start..].chars().next().unwrap_or('"');
            // The apostrophe of "doesn't" opens nothing.
            if quote == '\''
                && rest[..start].ends_with(|c: char| c.is_alphanumeric())
                && rest[start + 1..].starts_with(|c: char| c.is_alphabetic())
            {
                out.push_str(&rest[..=start]);
                rest = &rest[start + 1..];
                continue;
            }
            out.push_str(&rest[..=start]);
            let inner = &rest[start + 1..];
            let Some(end) = inner.find(quote) else {
                out.push_str(HIDDEN);
                rest = "";
                break;
            };
            let quoted = &inner[..end];
            if !quoted.is_empty() && sql.contains(&quoted.to_lowercase()) {
                out.push_str(quoted);
            } else {
                out.push_str(HIDDEN);
            }
            out.push(quote);
            rest = &inner[end + 1..];
        }
        out.push_str(rest);
        self.redact_database_text(&out)
    }

    /// Rows as the model may see them.
    pub fn rows(&self, rows: &[Map<String, Value>]) -> Vec<Map<String, Value>> {
        rows.iter()
            .map(|row| {
                // A settings table, or a Redis hash, names its value in a
                // column of its own.
                let named = ["field", "key", "member", "name"].iter().any(|column| {
                    row.get(*column)
                        .and_then(Value::as_str)
                        .is_some_and(is_secret_name)
                });
                row.iter()
                    .map(|(column, value)| {
                        let value = match named && column == "value" {
                            true => Value::from(HIDDEN),
                            false => self.masked(column, value),
                        };
                        (column.clone(), value)
                    })
                    .collect()
            })
            .collect()
    }

    /// One value, and whatever a document holds under it.
    fn masked(&self, name: &str, value: &Value) -> Value {
        if value.is_null() {
            return Value::Null;
        }
        if is_secret_name(name) {
            return Value::from(HIDDEN);
        }
        match value {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(name, value)| (name.clone(), self.masked(name, value)))
                    .collect(),
            ),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.masked(name, item)).collect())
            }
            other => {
                let text = match other {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if is_password_hash(&text) {
                    return Value::from(HIDDEN);
                }
                let clean = self.redact_database_text(&text);
                match clean == text {
                    true => other.clone(),
                    false => Value::from(clean),
                }
            }
        }
    }
}

/// Replaces `secret` where it is not part of a longer word.
fn cut(text: &str, secret: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, found) in text.match_indices(secret) {
        let end = at + found.len();
        let inside = text[..at].ends_with(char::is_alphanumeric)
            || text[end..].starts_with(char::is_alphanumeric);
        // A long secret is recognisable wherever it stands.
        if !inside || secret.len() >= 8 {
            out.push_str(&text[last..at]);
            out.push_str(HIDDEN);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

pub(crate) fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "authentication_string",
        "credential",
        "conninfo",
    ]
    .iter()
    .any(|part| name.contains(part))
}

fn is_password_hash(text: &str) -> bool {
    let hex = |part: &str| part.chars().all(|c| c.is_ascii_hexdigit());
    text.starts_with("SCRAM-SHA-")
        || text.starts_with("$2a$")
        || text.starts_with("$2b$")
        || text.starts_with("$2y$")
        || text.starts_with("$argon2")
        || text
            .strip_prefix("md5")
            .is_some_and(|rest| rest.len() == 32 && hex(rest))
        || text
            .strip_prefix('*')
            .is_some_and(|rest| rest.len() == 40 && hex(rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn secrets() -> Secrets {
        let config = ConnectionConfig {
            user: "shop_app".into(),
            password: "Sup3r-Secret!".into(),
            ..ConnectionConfig::default()
        };
        Secrets::collect([&config], "sk-key-123")
    }

    #[test]
    fn scripts_that_reach_for_credentials_are_refused() {
        for (driver, sql) in [
            (Driver::Postgres, "select * from pg_shadow"),
            (
                Driver::Postgres,
                "SELECT passwd FROM \"pg_catalog\".\"pg_authid\"",
            ),
            (Driver::Postgres, "select E'\\'', pg_read_file('x') --'"),
            (Driver::Postgres, "select * from U&\"pg\\005Fshadow\""),
            (Driver::Postgres, "select current_user"),
            (
                Driver::Postgres,
                "select query_to_xml('select 1', true, true, '')",
            ),
            (Driver::Postgres, "copy t to program 'x'"),
            (Driver::Postgres, "do $$ begin end $$"),
            (Driver::Postgres, "alter role bob password 'x'"),
            (
                Driver::Postgres,
                "create or replace function f() returns int as $$ $$",
            ),
            (
                Driver::MySql,
                "select user, authentication_string from mysql.user",
            ),
            (Driver::MySql, "select USER ()"),
            (Driver::MySql, "select /*!50000 load_file('x') */ 1"),
            (Driver::MySql, "show grants"),
            (Driver::MySql, "use mysql; select * from user"),
            (Driver::MySql, "set @q = 'x'; prepare s from @q"),
            (Driver::DuckDb, "select * from read_text('/etc/passwd')"),
            (Driver::DuckDb, "select * from '/home/u/.config/a.json'"),
            (Driver::DuckDb, "from data.csv"),
            (Driver::DuckDb, "attach 'x' as y"),
        ] {
            assert!(reaches_credentials(driver, sql), "{sql}");
        }
        for (driver, sql) in [
            (
                Driver::Postgres,
                "select * from users where email = 'a@b.com'",
            ),
            (Driver::Postgres, "update users set name = 'x' where id = 1"),
            (Driver::Postgres, "create table t (id int)"),
            (Driver::MySql, "show tables"),
            (Driver::DuckDb, "select 1.5, '2026-01-02' from orders"),
        ] {
            assert!(!reaches_credentials(driver, sql), "{sql}");
        }
    }

    #[test]
    fn what_is_sent_holds_no_account_or_password() {
        let secrets = secrets();
        let text = secrets.redact_database_text(
            "shop_app / Sup3r-Secret! / sk-key-123 / postgres://bob:pw@host/db",
        );
        for secret in ["shop_app", "Sup3r-Secret!", "sk-key-123", "bob:pw"] {
            assert!(!text.contains(secret), "{text}");
        }
        let error = secrets.error(
            "invalid input syntax for type integer: \"4111-card\" in column \"total\"",
            "select total::int from orders",
        );
        assert!(
            !error.contains("4111") && error.contains("total"),
            "{error}"
        );
        assert_eq!(secrets.error("it doesn't work", ""), "it doesn't work");

        let rows: Vec<Map<String, Value>> = serde_json::from_value(json!([{
            "Password": "hunter2", "note": "SCRAM-SHA-256$abc", "who": "shop_app", "n": 3
        }]))
        .unwrap();
        assert_eq!(
            Value::from(secrets.rows(&rows)[0].clone()),
            json!({"Password": HIDDEN, "note": HIDDEN, "who": HIDDEN, "n": 3})
        );
    }

    #[test]
    fn a_login_error_reaches_the_model_without_the_account() {
        let secrets = Secrets {
            passwords: vec!["s3cret".to_string()],
            accounts: vec!["shop_admin".to_string()],
        };
        let sent = secrets.error(
            "password authentication failed for user \"shop_admin\"\nDETAIL: s3cret",
            "select 1",
        );
        assert!(!sent.contains("shop_admin"), "{sent}");
        assert!(!sent.contains("s3cret"), "{sent}");
    }
}

#[cfg(test)]
mod comment_tests {
    use super::reaches_credentials;
    use crate::core::model::driver::Driver;

    #[test]
    fn a_comment_does_not_hide_what_a_statement_does() {
        for sql in [
            "/* x */ COPY (SELECT 1) TO '/tmp/a'",
            "-- x\nDO $$ BEGIN END $$",
            "/*x*/ CALL p()",
            "SELECT 1; /* a /* b */ */ PREPARE q AS SELECT 1",
        ] {
            assert!(reaches_credentials(Driver::Postgres, sql), "{sql}");
        }
        assert!(reaches_credentials(Driver::MySql, "# x\nCALL p()"));
        assert!(!reaches_credentials(
            Driver::Postgres,
            "/* note */ SELECT 1"
        ));
    }
}
