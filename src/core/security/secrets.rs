//! Keeps database accounts and passwords away from the model in the chat mode.
//!
//! Three layers: scripts that reach for credentials are not run at all, every
//! known secret is cut out of what is sent, and results and error messages are
//! masked. A name check cannot see through a view or function that already
//! exists in the database; a login with few rights is what closes that.

use crate::core::engine::drivers::OPEN_TRANSACTION;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::security::duckdb_sources;
use crate::core::security::read_only::REFUSED;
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
    "administrable_role_authorizations",
    "role_table_grants",
    "role_column_grants",
    "role_routine_grants",
    "role_udt_grants",
    "role_usage_grants",
    "table_privileges",
    "column_privileges",
    "routine_privileges",
    "udt_privileges",
    "usage_privileges",
    "schema_privileges",
    "pg_policies",
    "pg_default_acl",
    "pg_init_privs",
    "regrole",
    "aclexplode",
    "acldefault",
    "makeaclitem",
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
    // These run SQL handed to them as a string.
    "ts_stat",
    "ts_rewrite",
    "connectby",
    "xpath_table",
    "duckdb_secrets",
    "duckdb_settings",
    // Where the database file is, which names the computer's user.
    "duckdb_databases",
    "pragma_database_list",
    "which_secret",
    "getenv",
    "glob",
    "sniff_csv",
];

/// The same, for families of names.
const PREFIXES: &[&str] = &[
    "dblink",
    "crosstab",
    "query_to_xml",
    "table_to_xml",
    "cursor_to_xml",
    "schema_to_xml",
    "database_to_xml",
];

/// Columns of a catalog that hold account names: who owns, and who may.
const ACCOUNT_COLUMNS: &[&str] = &[
    "relacl",
    "nspacl",
    "proacl",
    "datacl",
    "typacl",
    "lanacl",
    "attacl",
    "fdwacl",
    "srvacl",
    "spcacl",
    "paracl",
    "lomacl",
    "defaclacl",
    "initprivs",
    "rolname",
    "usename",
    "tableowner",
    "viewowner",
    "matviewowner",
    "sequenceowner",
    "schema_owner",
    "definer",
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

/// Whether `name` ends as a file DuckDB would open in place of a table.
pub(super) fn names_a_file(name: &str) -> bool {
    FILE_ENDINGS.iter().any(|ending| name.ends_with(ending))
}

/// Whether a name in `sql` is qualified by a schema that holds the accounts,
/// however its dot is spaced or commented.
fn names_account_schema(driver: Driver, sql: &str) -> bool {
    let code: Vec<&str> = tokenize(driver, sql)
        .into_iter()
        .filter(|(kind, _)| !matches!(kind, Kind::Space | Kind::Comment))
        .map(|(_, text)| text)
        .collect();
    code.windows(2)
        .any(|pair| pair[1] == "." && matches!(pair[0].trim_matches(['`', '"']), "mysql" | "sys"))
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
    let named = all
        .iter()
        .any(|word| NAMES.contains(word) || PREFIXES.iter().any(|start| word.starts_with(start)))
        || all.iter().any(|word| ACCOUNT_COLUMNS.contains(word))
        || lower.contains("flashdb.json")
        || ["mysql.", "`mysql`", "\"mysql\"", "sys.", "`sys`"]
            .iter()
            .any(|schema| lower.contains(schema))
        || names_account_schema(driver, &lower)
        || lower.replace(char::is_whitespace, "").contains("user()");
    // `use mysql` would put the account tables within reach unqualified.
    let switches = driver == Driver::MySql && all.contains(&"use") && all.contains(&"mysql");
    // SQLite reaches another file only through ATTACH.
    let files = (driver == Driver::DuckDb
        && (duckdb_sources::reads_elsewhere(&lower)
            || all
                .iter()
                .any(|word| word.starts_with("read_") || word.starts_with("parquet_"))
            || FILE_ENDINGS.iter().any(|ending| {
                lower.match_indices(ending).any(|(at, _)| {
                    !lower[at + ending.len()..]
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
            })))
        || (driver == Driver::Sqlite && all.contains(&"attach"));
    let clickhouse = driver == Driver::ClickHouse && clickhouse_reaches_out(driver, sql);
    hidden
        || named
        || switches
        || files
        || clickhouse
        || split_sql_statements(driver, &lower)
            .iter()
            .any(|statement| forbidden_kind(driver, statement))
}

/// ClickHouse reads files and other servers through table functions such as
/// `file(…)` and `remote(…)`, and keeps its accounts, and other sessions'
/// statements, in `system` tables. Read from the token stream, so that a
/// comment or a space between the parts does not hide one. Refused in every
/// mode of the chat: no table function is needed to answer a question.
fn clickhouse_reaches_out(driver: Driver, sql: &str) -> bool {
    const CALLS: &[&str] = &[
        "file",
        "url",
        "s3",
        "s3cluster",
        "hdfs",
        "remote",
        "remotesecure",
        "cluster",
        "clusterallreplicas",
        "mysql",
        "postgresql",
        "mongodb",
        "redis",
        "jdbc",
        "odbc",
        "sqlite",
        "azureblobstorage",
        "input",
        "executable",
    ];
    const SYSTEM_TABLES: &[&str] = &[
        "users",
        "grants",
        "role_grants",
        "roles",
        "quotas",
        "quota_usage",
        "quota_limits",
        "row_policies",
        "settings_profiles",
        "settings_profile_elements",
        "user_directories",
        "processes",
        "query_log",
        "query_thread_log",
        "query_views_log",
        "session_log",
        "text_log",
        "opentelemetry_span_log",
    ];
    let code: Vec<&str> = tokenize(driver, sql)
        .into_iter()
        .filter(|(kind, _)| !matches!(kind, Kind::Space | Kind::Comment))
        .map(|(_, text)| text)
        .collect();
    // Quotes or backticks around a name do not change which name it is.
    let name = |text: &str| text.trim_matches(['`', '"']).to_ascii_lowercase();
    let calls = code
        .windows(2)
        .any(|pair| pair[1] == "(" && CALLS.contains(&name(pair[0]).as_str()));
    let tables = code.windows(3).any(|three| {
        name(three[0]) == "system"
            && three[1] == "."
            && SYSTEM_TABLES.contains(&name(three[2]).as_str())
    });
    // `"system.users"` as one quoted name is the same table to a reader that unquotes it.
    let joined = code.iter().any(|text| {
        SYSTEM_TABLES
            .iter()
            .any(|table| name(text) == format!("system.{table}"))
    });
    calls || tables || joined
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
            all.iter().take(6).any(|word| {
                matches!(
                    *word,
                    "function" | "procedure" | "server" | "subscription" | "secret"
                )
            }) || matches!(second, "user" | "role" | "group")
        }
        _ => false,
    }
}

/// The accounts and passwords the app knows.
#[derive(Clone, Default)]
pub struct Secrets {
    passwords: Vec<String>,
    accounts: Vec<String>,
}

// Debug prints only counts: a stray `{:?}` must never print a password.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Secrets {{ passwords: {}, accounts: {} }}",
            self.passwords.len(),
            self.accounts.len()
        )
    }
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
        // An empty one would match everywhere; a short one is cut as a word.
        secrets.passwords.retain(|s| !s.is_empty());
        // Longest first, so that one secret inside another goes whole.
        secrets
            .passwords
            .sort_by_key(|s| std::cmp::Reverse(s.len()));
        secrets.add_accounts(Vec::new());
        secrets
    }

    /// Account names the database itself knows, to be cut like the app's own.
    pub fn add_accounts(&mut self, names: impl IntoIterator<Item = String>) {
        self.accounts.extend(names);
        self.accounts.retain(|s| !s.is_empty());
        self.accounts.sort_by_key(|s| std::cmp::Reverse(s.len()));
    }

    /// Cuts passwords and credentials in addresses out of anything sent.
    pub fn redact(&self, text: &str) -> String {
        let text = self
            .passwords
            .iter()
            .fold(text.to_string(), |text, secret| {
                cut(&text, secret, secret.len() >= 3)
            });
        redact_credentials(&text)
    }

    /// Also cuts account names, for text that comes from the database. Not for
    /// schema or questions, where `admin` or `root` may be ordinary words.
    pub fn redact_database_text(&self, text: &str) -> String {
        self.accounts
            .iter()
            .fold(self.redact(text), |text, account| {
                cut(&text, account, account.len() >= 8)
            })
    }

    /// What the model is told of a statement that failed. A server's message
    /// quotes values from rows, in quotes or out of them, so its words are not
    /// passed on. `refused` is: what the database has against the statement
    /// before running it, which it makes from the statement and the catalog
    /// alone (see [`crate::core::service::statement_error`]). Without that,
    /// only the kind of failure goes.
    pub fn error(&self, driver: Driver, error: &str, refused: Option<&str>) -> String {
        let told = match refused {
            Some(refused) => refused
                .split("DETAIL")
                .next()
                .unwrap_or("")
                .trim()
                .to_string(),
            None => kind_of_failure(driver, error),
        };
        self.redact_database_text(&told)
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
        // Nothing, or yes and no, is no password.
        if value.is_null() || value.is_boolean() {
            return value.clone();
        }
        if is_secret_name(name) || ACCOUNT_COLUMNS.contains(&name.to_ascii_lowercase().as_str()) {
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

/// The part of a failure that holds no data.
fn kind_of_failure(driver: Driver, error: &str) -> String {
    // The app's own words.
    let own = [
        REFUSED,
        OPEN_TRANSACTION,
        "Query canceled",
        "Connection profile not found",
    ];
    // Redis does not quote stored values, and no script of the chat runs Lua.
    if own.contains(&error) {
        return error.to_string();
    }
    let code = match driver {
        Driver::Postgres => error
            .lines()
            .next_back()
            .and_then(|line| line.strip_prefix("SQLSTATE: "))
            .filter(|state| is_code(state))
            .map(|state| format!("SQLSTATE {state}")),
        // "Server error: `ERROR 42S02 (1146): …'", ahead of the message.
        Driver::MySql => error
            .strip_prefix("Server error: `ERROR ")
            .and_then(|rest| rest.split_once(" ("))
            .and_then(|(state, rest)| Some((state, rest.split_once(')')?.0)))
            .filter(|(state, code)| is_code(state) && is_code(code))
            .map(|(state, code)| format!("MySQL error {code} (SQLSTATE {state})")),
        // SQLite's messages carry no code to show.
        Driver::Sqlite | Driver::ClickHouse => None,
        // "Conversion Error: …"
        Driver::DuckDb => error
            .split_once(':')
            .map(|(kind, _)| kind)
            .filter(|kind| {
                kind.ends_with(" Error")
                    && kind.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
            })
            .map(str::to_string),
        // "Kind: …: Error code 241 (ConversionFailure): …"
        Driver::MongoDb => {
            // The app's own complaints about a script are not the server's.
            if !error.starts_with("Kind: ") {
                return "MongoDB error".to_string();
            }
            ["Error code ", "code: "].iter().find_map(|mark| {
                let rest = &error[error.find(mark)? + mark.len()..];
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                (!digits.is_empty()).then(|| format!("MongoDB error {digits}"))
            })
        }
        // "-WRONGTYPE Operation against a key …": only the code is kept.
        Driver::Redis => error
            .trim_start_matches('-')
            .split_whitespace()
            .next()
            .filter(|code| is_code(code))
            .map(|code| format!("Redis error {code}")),
    };
    let code = code.map(|code| format!(" ({code})")).unwrap_or_default();
    format!(
        "The statement failed while running{code}. The database's message is not shown, \
         because it can quote values from rows."
    )
}

fn is_code(text: &str) -> bool {
    !text.is_empty() && text.len() <= 5 && text.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Replaces `secret` where it is not part of a longer word. Inside a word too
/// when `anywhere`: a secret that is recognisable there is cut there as well.
fn cut(text: &str, secret: &str, anywhere: bool) -> String {
    if secret.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, found) in text.match_indices(secret) {
        let end = at + found.len();
        let inside = text[..at].ends_with(char::is_alphanumeric)
            || text[end..].starts_with(char::is_alphanumeric);
        if anywhere || !inside {
            out.push_str(&text[last..at]);
            out.push_str(HIDDEN);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// Whether a column, field, key or option of this name holds a password.
pub(crate) fn is_password_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if [
        "password",
        "passwd",
        "pwd",
        "pswd",
        "passhash",
        "pass_hash",
        "passcode",
        "pass_code",
        "passphrase",
        "pass_phrase",
        "matkhau",
        "mat_khau",
    ]
    .iter()
    .any(|part| lower.contains(part))
    {
        return true;
    }
    // `pass` alone as the last word of a name: `db_pass`, `smtpPass`,
    // `user:pass`. Not `passenger`, `bypass` or `pass_rate`.
    let start = name
        .char_indices()
        .zip(name.chars().skip(1))
        .filter(|((_, before), c)| {
            c.is_ascii_alphanumeric()
                && (!before.is_ascii_alphanumeric()
                    || before.is_ascii_lowercase() && c.is_ascii_uppercase())
        })
        .map(|((at, before), _)| at + before.len_utf8())
        .last()
        .unwrap_or(0);
    matches!(&lower[start..], "pass" | "pw" | "psw")
}

pub(crate) fn is_secret_name(name: &str) -> bool {
    if is_password_name(name) {
        return true;
    }
    let name = name.to_ascii_lowercase();
    [
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "authentication_string",
        "credential",
        "conninfo",
        "access_key",
        "accesskey",
        "dsn",
    ]
    .iter()
    .any(|part| name.contains(part))
}

/// Whether `text` is a stored password hash, or has one in it.
fn is_password_hash(text: &str) -> bool {
    // `mark` with that many hex digits after it.
    let followed = |mark: &str, digits: usize| {
        text.match_indices(mark).any(|(at, _)| {
            text[at + mark.len()..]
                .get(..digits)
                .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    };
    ["SCRAM-SHA-", "$2a$", "$2b$", "$2y$", "$argon2"]
        .iter()
        .any(|mark| text.contains(mark))
        || followed("md5", 32)
        // MySQL's own.
        || followed("*", 40)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::engine::drivers::Conn;
    use serde_json::json;

    /// A connection may name its file by a full path, which holds the name of
    /// the computer's user. Every catalog of DuckDB is tried, so that a new
    /// version that shows the path somewhere else fails here.
    #[tokio::test]
    async fn the_chat_cannot_learn_where_a_duckdb_file_is() {
        let folder = std::env::temp_dir().join(format!("flashdb-where-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let conn = Conn::open(&ConnectionConfig {
            id: "where".into(),
            driver: Driver::DuckDb,
            database: folder.join("shop.duckdb").display().to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
        let catalogs = conn
            .run_query(
                "SELECT DISTINCT function_name AS n FROM duckdb_functions() \
                 WHERE function_type IN ('table', 'pragma') \
                 UNION SELECT view_name FROM duckdb_views()",
            )
            .await
            .unwrap();
        let mut shown = 0;
        for row in &catalogs.rows {
            let name = row["n"].as_str().unwrap();
            // DuckDB's own type tests hold values the row reader cannot take.
            if name.starts_with("test_") {
                continue;
            }
            for sql in [
                format!("SELECT * FROM {name}"),
                format!("SELECT * FROM {name}()"),
                format!("PRAGMA {name}"),
            ] {
                let Ok(out) = conn.run_query(&sql).await else {
                    continue;
                };
                if serde_json::to_string(&out.rows)
                    .unwrap()
                    .contains("flashdb-where-")
                {
                    shown += 1;
                    assert!(reaches_credentials(Driver::DuckDb, &sql), "{sql}");
                }
            }
        }
        // The path is in the catalog at all, so the loop above had work to do.
        assert!(shown > 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(folder);
    }

    fn secrets() -> Secrets {
        let config = ConnectionConfig {
            user: "shop_app".into(),
            password: "Sup3r-Secret!".into(),
            ..ConnectionConfig::default()
        };
        Secrets::collect([&config], "sk-key-123")
    }

    #[test]
    fn password_names_are_told_from_words_that_only_hold_pass() {
        for name in [
            "pass",
            "PASS",
            "db_pass",
            "smtp-pass",
            "user:1:pass",
            "smtpPass",
            "pw",
            "psw",
            "pswd",
            "passcode",
            "pass_hash",
            "mat_khau",
            "MatKhau",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in [
            "passenger",
            "bypass",
            "compass",
            "pass_rate",
            "passed",
            "passport_country",
        ] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    #[test]
    fn a_redis_hash_field_named_pass_is_hidden() {
        let rows: Vec<Map<String, Value>> = serde_json::from_str(
            r#"[{"field":"pass","value":"hunter2"},{"field":"host","value":"db1"}]"#,
        )
        .unwrap();
        let told = serde_json::to_string(&Secrets::default().rows(&rows)).unwrap();
        assert!(!told.contains("hunter2"), "{told}");
        assert!(told.contains("db1"), "{told}");
        // Yes or no gives no password away.
        let rows: Vec<Map<String, Value>> =
            serde_json::from_str(r#"[{"pass":true,"db_pass":"hunter2"}]"#).unwrap();
        let told = Secrets::default().rows(&rows);
        assert_eq!(told[0]["pass"], Value::from(true));
        assert_eq!(told[0]["db_pass"], Value::from(HIDDEN));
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
            (
                Driver::DuckDb,
                "select * from query('select content from rea' || 'd_text(''x'')')",
            ),
            (Driver::DuckDb, "select * from query_table('a.c' || 'sv')"),
            (Driver::MySql, "select password from mysql . user"),
            (Driver::MySql, "select password from mysql/**/.user"),
            (Driver::MySql, "select password from mysql\n.\tglobal_priv"),
            (Driver::MySql, "table mysql . user"),
            (Driver::MySql, "show full columns from sys . version"),
            // Who may do what names the accounts.
            (
                Driver::Postgres,
                "select grantee from information_schema.role_table_grants",
            ),
            (
                Driver::Postgres,
                "select * from information_schema.table_privileges",
            ),
            (Driver::Postgres, "select relacl::text from pg_class"),
            (Driver::Postgres, "select relowner::regrole from pg_class"),
            (Driver::Postgres, "select tableowner from pg_tables"),
            (
                Driver::Postgres,
                "select (aclexplode(nspacl)).* from pg_namespace",
            ),
            (Driver::Postgres, "select * from pg_policies"),
            (
                Driver::MySql,
                "select definer from information_schema.views",
            ),
            // Run SQL they are handed as a string.
            (
                Driver::Postgres,
                "SELECT word FROM ts_stat('SELECT to_tsvector(passwd) FROM pg_' || 'shadow')",
            ),
            (
                Driver::Postgres,
                "select ts_rewrite('a'::tsquery, 'select t, s from x')",
            ),
            (
                Driver::Postgres,
                "select * from crosstab3('select 1') as t(a text)",
            ),
            (
                Driver::Postgres,
                "select * from connectby('pg_' || 'authid', 'a', 'b', '1', 0) as t(a text)",
            ),
            (
                Driver::Postgres,
                "select * from xpath_table('a', 'b', 'c', 'd', 'e') as t(a text)",
            ),
            (
                Driver::Postgres,
                "select table_to_xml_and_xmlschema('t', true, true, '')",
            ),
            (Driver::Postgres, "select dblink_exec('x', 'y')"),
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
            (Driver::Postgres, "select grantee, amount from grants"),
            (Driver::Postgres, "select owner from projects"),
        ] {
            assert!(!reaches_credentials(driver, sql), "{sql}");
        }
    }

    #[test]
    fn the_names_the_server_knows_are_cut_from_rows() {
        let mut secrets = secrets();
        secrets.add_accounts(["billing".to_string(), "billing_admin".to_string()]);
        let rows = [json!({
            "a": "{billing_admin=r/billing}",
            "b": "billings are due",
            "relacl": "{x=r/y}",
            "DEFINER": "who@%",
        })
        .as_object()
        .unwrap()
        .clone()];
        let shown = &secrets.rows(&rows)[0];
        assert_eq!(shown["a"], "{[hidden]=r/[hidden]}");
        assert_eq!(shown["b"], "billings are due");
        assert_eq!(shown["relacl"], HIDDEN);
        assert_eq!(shown["DEFINER"], HIDDEN);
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
        let hidden = secrets.rows(
            &serde_json::from_value::<Vec<Map<String, Value>>>(json!([{
                "a": "x*94BDCEBE19083CE2A1F959FD02F964C7AF4CFC29",
                "b": "role SCRAM-SHA-256$4096:abc",
                "c": "5 * 3 = 15",
            }]))
            .unwrap(),
        );
        assert_eq!(
            Value::from(hidden[0].clone()),
            json!({"a": HIDDEN, "b": HIDDEN, "c": "5 * 3 = 15"})
        );

        let rows: Vec<Map<String, Value>> = serde_json::from_value(json!([{
            "Password": "hunter2", "note": "SCRAM-SHA-256$abc", "who": "shop_app", "n": 3
        }]))
        .unwrap();
        assert_eq!(
            Value::from(secrets.rows(&rows)[0].clone()),
            json!({"Password": HIDDEN, "note": HIDDEN, "who": HIDDEN, "n": 3})
        );
    }

    /// A two-character secret is cut where it stands as a word, a longer one
    /// wherever it is, and an empty key cuts nothing at all.
    #[test]
    fn short_and_embedded_secrets_are_cut() {
        let config = ConnectionConfig {
            user: "dbuser".into(),
            password: "pw".into(),
            ..ConnectionConfig::default()
        };
        let secrets = Secrets::collect([&config], "");
        assert_eq!(secrets.redact("login pw ok"), "login [hidden] ok");
        assert_eq!(secrets.redact("pwned"), "pwned");
        assert_eq!(secrets.redact("plain text"), "plain text");

        let config = ConnectionConfig {
            password: "hunter2".into(),
            ..ConnectionConfig::default()
        };
        let secrets = Secrets::collect([&config], "");
        let told = secrets.redact("xhunter2y and hunter2");
        assert!(!told.contains("hunter2"), "{told}");
    }

    #[test]
    fn the_message_of_a_failure_never_reaches_the_model() {
        let secrets = secrets();
        for (driver, error, told) in [
            // A quote inside the value does not let the rest out.
            (
                Driver::Postgres,
                "invalid input syntax for type integer: \"\"a@b.c:hunter2\"\nSQLSTATE: 22P02",
                "(SQLSTATE 22P02)",
            ),
            // Nor does a line made to look like the app's.
            (
                Driver::Postgres,
                "bad \"x\nSQLSTATE: hunter2\"\nSQLSTATE: 22P02",
                "(SQLSTATE 22P02)",
            ),
            (
                Driver::MySql,
                "Server error: `ERROR 23000 (1062): Duplicate entry 'hunter2' for key 'email''",
                "(MySQL error 1062 (SQLSTATE 23000))",
            ),
            (
                Driver::DuckDb,
                "Invalid Input Error: hunter2",
                "(Invalid Input Error)",
            ),
            (
                Driver::MongoDb,
                "Kind: Command failed: Error code 241 (ConversionFailure): hunter2, labels: {}",
                "(MongoDB error 241)",
            ),
            (Driver::Postgres, "hunter2", "failed while running. The"),
            (
                Driver::DuckDb,
                "hunter2: it Error",
                "failed while running. The",
            ),
        ] {
            let sent = secrets.error(driver, error, None);
            assert!(!sent.contains("hunter2"), "{sent}");
            assert!(sent.contains(told), "{sent}");
        }
        assert_eq!(secrets.error(Driver::MySql, REFUSED, None), REFUSED);
    }

    #[test]
    fn a_login_error_reaches_the_model_without_the_account() {
        let secrets = Secrets {
            passwords: vec!["s3cret".to_string()],
            accounts: vec!["shop_admin".to_string()],
        };
        let error = "password authentication failed for user \"shop_admin\"\nDETAIL: s3cret\n\
                     SQLSTATE: 28P01";
        for refused in [None, Some(error)] {
            let sent = secrets.error(Driver::Postgres, error, refused);
            assert!(!sent.contains("shop_admin"), "{sent}");
            assert!(!sent.contains("s3cret"), "{sent}");
        }
    }

    #[test]
    fn what_the_database_says_before_running_goes_without_the_account() {
        let secrets = Secrets {
            passwords: vec!["s3cret".to_string()],
            accounts: vec!["shop_admin".to_string()],
        };
        let sent = secrets.error(
            Driver::Postgres,
            "ignored",
            Some("column \"emial\" does not exist for shop_admin s3cret\nDETAIL: more"),
        );
        assert!(sent.contains("column \"emial\" does not exist"), "{sent}");
        for secret in ["shop_admin", "s3cret", "DETAIL", "ignored"] {
            assert!(!sent.contains(secret), "{sent}");
        }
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

    /// ClickHouse table functions reach files and other servers, and its
    /// accounts are in `system.users`: all refused, however they are spelled.
    #[test]
    fn clickhouse_table_functions_and_accounts_are_refused() {
        for sql in [
            "SELECT * FROM file('/etc/passwd', 'CSV')",
            "SELECT * FROM remote('10.0.0.1', default.items)",
            "SELECT * FROM url('http://example.com/x.csv')",
            "SELECT name, auth_type FROM system.users",
            "SELECT * FROM \"system\".\"users\"",
        ] {
            assert!(reaches_credentials(Driver::ClickHouse, sql), "{sql}");
        }
        for sql in [
            "SELECT count() FROM system.tables",
            "SELECT name FROM items WHERE profile('x') = 1",
            "SELECT create_table_query FROM system.tables WHERE database = 'shop'",
        ] {
            assert!(!reaches_credentials(Driver::ClickHouse, sql), "{sql}");
        }
    }

    /// Comments, spaces and line breaks do not hide a ClickHouse table function
    /// or a `system` account table, and a string that only names one is no call.
    #[test]
    fn clickhouse_comments_and_spaces_do_not_hide_a_reach() {
        for sql in [
            "SELECT * FROM file/**/('/etc/passwd','LineAsString')",
            "SELECT * FROM url /* x */ ( 'http://example.com/x' )",
            "SELECT * FROM s3\n(\t'https://bucket/x.csv', 'CSV')",
            "SELECT * FROM \"file\"('/etc/passwd')",
            "SELECT * FROM system . users",
            "SELECT * FROM system/**/.users",
            "SELECT * FROM `system`.`users`",
            "SELECT * FROM system\n.\tprocesses",
            "SELECT * FROM system.query_log",
            "SELECT * FROM system.session_log",
            "SELECT * FROM \"system.users\"",
        ] {
            assert!(reaches_credentials(Driver::ClickHouse, sql), "{sql}");
        }
        for sql in [
            "SELECT 'system.users' AS note FROM items",
            "SELECT url FROM items",
            "SELECT * FROM system.numbers LIMIT 3",
        ] {
            assert!(!reaches_credentials(Driver::ClickHouse, sql), "{sql}");
        }
    }

    /// A SQLite file reaches another file only through ATTACH: that is refused
    /// for the AI, as DuckDB's file readers are, and plain reads are not.
    #[test]
    fn sqlite_attach_is_refused_and_plain_reads_are_not() {
        assert!(reaches_credentials(
            Driver::Sqlite,
            "ATTACH DATABASE '/home/me/other.db' AS other"
        ));
        assert!(!reaches_credentials(
            Driver::Sqlite,
            "SELECT name FROM sqlite_master WHERE type = 'table'"
        ));
    }
}
