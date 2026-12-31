//! The scripts the chat takes for each kind of database: which may run at all,
//! and which may run without asking.

use crate::core::engine::mongo::split_json_statements;
use crate::core::engine::redis_driver::{split_redis_commands, tokenize};
use crate::core::model::ai_access::AiAccess;
use crate::core::model::driver::Driver;
use crate::core::security::nosql::{Verdict, mongo_verdict, redis_verdict};
use crate::core::security::read_only::is_read_only;
use crate::core::security::secrets::{is_secret_name, reaches_credentials};
use crate::core::sql::lexer::{Kind, tokenize as tokenize_sql};
use crate::core::sql::query_guard::risks;
use serde_json::Value;

/// How many keys one DEL or UNLINK may name before it waits for the user.
const MANY_KEYS: usize = 10;

/// What the model is told when a script is refused for what it reaches.
pub const BLOCKED: &str = "Blocked by the app: this script could read accounts, passwords, server \
    files, server settings or other sessions, which you are never given. Do not try another way.";
/// What it is told when a command would run code on the server.
pub const NO_JAVASCRIPT: &str = "Blocked by the app: it does not run server-side JavaScript \
    ($where, $function, $accumulator). Use query and aggregation operators instead.";
/// What it is told when a command cannot be checked.
pub const UNCHECKED: &str = "Not run: each MongoDB command is one JSON object with \"operation\", \
    \"collection\" and \"database\", using an operation named in your instructions; separate \
    commands with `;`.";

/// The verdict on each command of a MongoDB or Redis script.
fn verdicts(driver: Driver, script: &str) -> Vec<Verdict> {
    match driver {
        Driver::MongoDb => split_json_statements(script)
            .iter()
            .map(|statement| {
                serde_json::from_str(statement)
                    .map_or(Verdict::Malformed, |command| mongo_verdict(&command))
            })
            .collect(),
        Driver::Redis => split_redis_commands(script)
            .iter()
            .map(|command| redis_verdict(&tokenize(command)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Why the chat must not run `script`, approved or not.
pub fn refusal(driver: Driver, script: &str) -> Option<&'static str> {
    if driver.is_sql() {
        return reaches_credentials(driver, script).then_some(BLOCKED);
    }
    let verdicts = verdicts(driver, script);
    if verdicts.contains(&Verdict::Refused) {
        Some(BLOCKED)
    } else if verdicts.contains(&Verdict::RunsCode) {
        Some(NO_JAVASCRIPT)
    } else if verdicts.is_empty() || verdicts.contains(&Verdict::Malformed) {
        Some(UNCHECKED)
    } else {
        None
    }
}

/// Whether `script` may run before the user has seen it.
pub fn only_reads(driver: Driver, script: &str) -> bool {
    if driver.is_sql() {
        return is_read_only(driver, script);
    }
    let verdicts = verdicts(driver, script);
    !verdicts.is_empty() && verdicts.iter().all(|verdict| *verdict == Verdict::Reads)
}

/// Whether the column names of a result may be made from its rows: DuckDB's
/// PIVOT, and MongoDB turning values into field names. Such names are values,
/// and go to the model no sooner than values do.
pub fn columns_from_rows(driver: Driver, script: &str) -> bool {
    match driver {
        Driver::DuckDb => tokenize_sql(driver, script).iter().any(|(kind, word)| {
            *kind == Kind::Word
                && (word.eq_ignore_ascii_case("pivot") || word.eq_ignore_ascii_case("pivot_wider"))
        }),
        Driver::MongoDb => split_json_statements(script).iter().any(|statement| {
            serde_json::from_str(statement).is_ok_and(|command| builds_field_names(&command))
        }),
        _ => false,
    }
}

fn builds_field_names(value: &serde_json::Value) -> bool {
    // JavaScript returns whatever object it likes.
    const BUILDERS: &[&str] = &["$accumulator", "$arrayToObject", "$function"];
    match value {
        serde_json::Value::Object(map) => map
            .iter()
            .any(|(key, value)| BUILDERS.contains(&key.as_str()) || builds_field_names(value)),
        serde_json::Value::Array(items) => items.iter().any(builds_field_names),
        _ => false,
    }
}

/// Whether a Redis reply may hold a password without any name to tell by: the
/// script asked for one, or for the values of a hash without its fields.
pub fn replies_unnamed_secrets(driver: Driver, script: &str) -> bool {
    driver == Driver::Redis
        && split_redis_commands(script).iter().any(|command| {
            let tokens = tokenize(command);
            tokens
                .first()
                .is_some_and(|name| name.eq_ignore_ascii_case("hvals"))
                || tokens.iter().skip(1).any(|word| is_secret_name(word))
        })
}

/// Whether the chat's access lets a script run without the user. `Some(true)`
/// means it runs with the right to write; `None` means it waits for the user.
/// Even with full access, a script that drops, truncates, flushes or changes
/// every row waits for the user to see it.
pub fn unasked(access: AiAccess, driver: Driver, script: &str) -> Option<bool> {
    // A DuckDB statement that names a file, a URL or an extension reads outside
    // the database. The user decides on those, whatever the access level.
    if driver == Driver::DuckDb && duckdb_reaches_outside(script) {
        return None;
    }
    match access {
        AiAccess::Ask => None,
        AiAccess::Reads => only_reads(driver, script).then_some(false),
        AiAccess::Full => (risks(driver, script).is_empty()
            && nosql_risks(driver, script).is_empty()
            && !calls_user_function(driver, script))
        .then_some(true),
    }
}

/// Whether a SQL script calls a function other than the common built-in ones.
/// A user function can write rows (a function that deletes is a write the
/// guard cannot see), so with full access the user decides on it.
pub fn calls_user_function(driver: Driver, script: &str) -> bool {
    if !matches!(driver, Driver::Postgres | Driver::MySql | Driver::DuckDb) {
        return false;
    }
    const NOT_FUNCTIONS: &[&str] = &[
        "in", "values", "exists", "as", "over", "filter", "cast", "select", "from", "where", "on",
        "using", "and", "or", "not", "with", "join", "any", "all", "some", "array", "row",
    ];
    const BUILT_IN: &[&str] = &[
        "count",
        "sum",
        "avg",
        "min",
        "max",
        "now",
        "lower",
        "upper",
        "length",
        "char_length",
        "coalesce",
        "nullif",
        "greatest",
        "least",
        "abs",
        "round",
        "ceil",
        "floor",
        "concat",
        "substring",
        "substr",
        "trim",
        "ltrim",
        "rtrim",
        "replace",
        "date_trunc",
        "to_char",
        "to_date",
        "to_timestamp",
        "extract",
        "date_part",
        "current_date",
        "current_timestamp",
        "md5",
        "left",
        "right",
        "position",
        "strpos",
        "split_part",
        "regexp_replace",
        "json_extract_path_text",
        "jsonb_extract_path_text",
        "row_number",
        "rank",
        "dense_rank",
        "lag",
        "lead",
        "first_value",
        "last_value",
        "string_agg",
        "unnest",
        "generate_series",
    ];
    let tokens = tokenize_sql(driver, script);
    let mut words = tokens.iter().filter(|(kind, _)| *kind != Kind::Space);
    let mut previous = words.next();
    for next in words {
        if let Some((Kind::Word, name)) = previous
            && next.1 == "("
        {
            let lower = name.to_ascii_lowercase();
            if !NOT_FUNCTIONS.contains(&lower.as_str()) && !BUILT_IN.contains(&lower.as_str()) {
                return true;
            }
        }
        previous = Some(next);
    }
    false
}

/// Whether a DuckDB script can read or write outside its own database: file
/// readers, COPY, ATTACH, extensions, or a quoted path or URL.
pub fn duckdb_reaches_outside(script: &str) -> bool {
    let lower = script.to_ascii_lowercase();
    const WORDS: [&str; 12] = [
        "read_text",
        "read_csv",
        "read_parquet",
        "read_json",
        "read_blob",
        "read_ndjson",
        "glob(",
        "copy ",
        "attach",
        "install ",
        "load ",
        "httpfs",
    ];
    if WORDS.iter().any(|word| lower.contains(word)) {
        return true;
    }
    const EXTENSIONS: [&str; 8] = [
        ".csv", ".parquet", ".json", ".txt", ".xlsx", ".tsv", ".ndjson", ".db",
    ];
    lower.split('\'').skip(1).step_by(2).any(|literal| {
        literal.contains("://")
            || literal.contains('/')
            || literal.contains('\\')
            || EXTENSIONS.iter().any(|ext| literal.ends_with(ext))
    })
}

/// Why a MongoDB or Redis script waits for the user even with full access:
/// it drops, deletes or updates a whole collection, flushes or shuts down the
/// server, or changes its settings.
pub fn nosql_risks(driver: Driver, script: &str) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    match driver {
        Driver::MongoDb => {
            let mut changes = 0usize;
            for statement in split_json_statements(script) {
                if let Ok(command) = serde_json::from_str::<Value>(&statement) {
                    reasons.extend(mongo_risks(&command));
                    changes += usize::from(mongo_changes(&command));
                }
            }
            // The limit is for the whole script, not for each statement.
            if changes > MANY_KEYS {
                reasons.push("manyKeys");
            }
        }
        Driver::Redis => {
            let mut deleted = 0usize;
            for command in split_redis_commands(script) {
                let tokens = tokenize(&command);
                reasons.extend(redis_risks(&tokens));
                if tokens.first().is_some_and(|name| {
                    matches!(name.to_ascii_lowercase().as_str(), "del" | "unlink")
                }) {
                    deleted += tokens.len().saturating_sub(1);
                }
            }
            if deleted > MANY_KEYS {
                reasons.push("manyKeys");
            }
        }
        _ => {}
    }
    reasons.sort_unstable();
    reasons.dedup();
    reasons
}

fn mongo_risks(command: &Value) -> Vec<&'static str> {
    let Some(map) = command.as_object() else {
        return Vec::new();
    };
    // A command in the raw form names its change as its first key.
    let raw = |name: &str| map.contains_key(name);
    let operation = map
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    // Only a filter that pins a field to a value narrows the change. An empty
    // filter, or one made of operators such as `$ne` or `$exists`, can match
    // every document.
    let unfiltered = match map.get("filter") {
        None | Some(Value::Null) => true,
        Some(Value::Object(filter)) => !filter.iter().any(|(_, value)| pins(value)),
        Some(_) => false,
    };
    let mut reasons = Vec::new();
    if matches!(operation.as_str(), "drop" | "dropdatabase") || raw("drop") || raw("dropDatabase") {
        reasons.push("drop");
    }
    if (operation == "deletemany" || operation == "remove") && unfiltered {
        reasons.push("deleteAll");
    }
    if operation == "updatemany" && unfiltered {
        reasons.push("updateAll");
    }
    // A bulk write that deletes any document may delete all of them.
    if (operation == "bulkwrite" || raw("bulkWrite")) && mentions_key(command, "deletes") {
        reasons.push("deleteAll");
    }
    // A stage that writes to another collection replaces it.
    if mentions_key(command, "$out") || mentions_key(command, "$merge") {
        reasons.push("overwrite");
    }
    reasons
}

/// Whether a filter value pins a field to one value: a plain value, or `$eq`.
fn pins(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("$eq"),
        _ => true,
    }
}

/// Whether a command writes or deletes documents, counted for the script limit.
fn mongo_changes(command: &Value) -> bool {
    let Some(map) = command.as_object() else {
        return false;
    };
    let operation = map
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        operation.as_str(),
        "deleteone" | "deletemany" | "remove" | "updateone" | "updatemany" | "bulkwrite"
    ) || map
        .keys()
        .any(|key| matches!(key.as_str(), "delete" | "update" | "bulkWrite"))
}

/// Whether `key` names a field anywhere in `value`.
fn mentions_key(value: &Value, key: &str) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(name, value)| name == key || mentions_key(value, key)),
        Value::Array(items) => items.iter().any(|item| mentions_key(item, key)),
        _ => false,
    }
}

fn redis_risks(tokens: &[String]) -> Vec<&'static str> {
    let Some(name) = tokens.first().map(|name| name.to_ascii_lowercase()) else {
        return Vec::new();
    };
    let mut reasons = Vec::new();
    match name.as_str() {
        "flushdb" | "flushall" => reasons.push("flush"),
        "shutdown" => reasons.push("shutdown"),
        // These replace a key that may already exist: RENAME over another key,
        // SET over a key of another type (the type is not known without a
        // round trip, so every SET waits), RESTORE and COPY with REPLACE.
        "rename" | "set" => reasons.push("overwrite"),
        "restore" | "copy"
            if tokens
                .iter()
                .any(|token| token.eq_ignore_ascii_case("replace")) =>
        {
            reasons.push("overwrite")
        }
        "del" | "unlink" if tokens.len() - 1 > MANY_KEYS => reasons.push("manyKeys"),
        "config"
            if tokens
                .get(1)
                .is_some_and(|sub| sub.eq_ignore_ascii_case("set")) =>
        {
            reasons.push("configSet")
        }
        _ if name.contains("drop") => reasons.push("drop"),
        _ => {}
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_access_still_asks_for_overwrites_and_unpinned_deletes() {
        let asks = |driver, script: &str| unasked(AiAccess::Full, driver, script).is_none();
        assert!(asks(
            Driver::MongoDb,
            r#"{"operation":"aggregate","collection":"a","pipeline":[{"$out":"customers"}]}"#
        ));
        assert!(asks(
            Driver::MongoDb,
            r#"{"operation":"deleteMany","collection":"a","filter":{"_id":{"$exists":true}}}"#
        ));
        assert!(!asks(
            Driver::MongoDb,
            r#"{"operation":"deleteOne","collection":"a","filter":{"_id":"x"}}"#
        ));
        assert!(asks(Driver::Redis, "RENAME a b"));
        assert!(asks(Driver::Redis, "SET k v"));
        assert!(!asks(Driver::Redis, "GET k"));
        let many: String = (0..=MANY_KEYS).map(|i| format!("DEL k{i}\n")).collect();
        assert!(asks(Driver::Redis, &many));
    }

    #[test]
    fn each_access_lets_through_only_what_it_names() {
        let read = "SELECT 1";
        let write = "DELETE FROM orders";
        assert_eq!(unasked(AiAccess::Ask, Driver::Postgres, read), None);
        assert_eq!(unasked(AiAccess::Ask, Driver::Postgres, write), None);
        assert_eq!(
            unasked(AiAccess::Reads, Driver::Postgres, read),
            Some(false)
        );
        assert_eq!(unasked(AiAccess::Reads, Driver::Postgres, write), None);
        assert_eq!(unasked(AiAccess::Full, Driver::Postgres, read), Some(true));
        // Full access still waits for the user on a destructive script.
        assert_eq!(unasked(AiAccess::Full, Driver::Postgres, write), None);
        assert_eq!(
            unasked(
                AiAccess::Full,
                Driver::Postgres,
                "UPDATE orders SET paid = true WHERE id = 1"
            ),
            Some(true)
        );
        for script in [
            "DROP TABLE orders",
            "TRUNCATE orders",
            "UPDATE orders SET paid = true",
        ] {
            assert_eq!(
                unasked(AiAccess::Full, Driver::Postgres, script),
                None,
                "{script}"
            );
        }
        assert_eq!(unasked(AiAccess::Full, Driver::Redis, "FLUSHALL"), None);
    }

    #[test]
    fn full_access_asks_before_nosql_destruction() {
        let shop =
            |body: &str| format!(r#"{{"operation":"{body}","collection":"a","database":"shop"}}"#);
        for script in [
            shop("deleteMany"),
            r#"{"operation":"deleteMany","collection":"a","database":"shop","filter":{}}"#.to_string(),
            r#"{"operation":"updateMany","collection":"a","database":"shop","filter":{},"update":{"$set":{"a":1}}}"#.to_string(),
            shop("drop"),
            r#"{"operation":"bulkWrite","collection":"a","database":"shop","deletes":[{"q":{},"limit":0}]}"#.to_string(),
            r#"{"dropDatabase":1,"$db":"shop"}"#.to_string(),
        ] {
            assert_eq!(
                unasked(AiAccess::Full, Driver::MongoDb, &script),
                None,
                "{script}"
            );
        }
        let filtered =
            r#"{"operation":"deleteMany","collection":"a","database":"shop","filter":{"_id":"1"}}"#;
        assert_eq!(
            unasked(AiAccess::Full, Driver::MongoDb, filtered),
            Some(true)
        );
        assert_eq!(
            nosql_risks(Driver::MongoDb, &shop("insertOne")),
            Vec::<&str>::new()
        );

        for script in [
            "FLUSHDB",
            "FLUSHALL",
            "SHUTDOWN",
            "SHUTDOWN NOSAVE",
            "CONFIG SET maxmemory 1",
            "config set dir /tmp",
            "UNLINK a b c d e f g h i j k",
            "DEL a b c d e f g h i j k",
        ] {
            assert_eq!(
                unasked(AiAccess::Full, Driver::Redis, script),
                None,
                "{script}"
            );
        }
        assert_eq!(unasked(AiAccess::Full, Driver::Redis, "DEL a"), Some(true));
        // SET may replace a key of another type, which is not known without a
        // round trip, so every SET waits for the user.
        assert_eq!(unasked(AiAccess::Full, Driver::Redis, "SET a 1"), None);
    }

    #[test]
    fn duckdb_file_access_waits_for_the_user_at_every_level() {
        for script in [
            "SELECT read_text('/etc/passwd')",
            "SELECT * FROM read_csv_auto('secrets.csv')",
            "SELECT * FROM 'data/users.parquet'",
            "ATTACH 'other.db' AS o",
            "COPY users TO 'out.csv'",
            "INSTALL httpfs",
        ] {
            assert_eq!(
                unasked(AiAccess::Reads, Driver::DuckDb, script),
                None,
                "{script}"
            );
            assert_eq!(
                unasked(AiAccess::Full, Driver::DuckDb, script),
                None,
                "{script}"
            );
        }
        assert_eq!(
            unasked(
                AiAccess::Reads,
                Driver::DuckDb,
                "SELECT count(*) FROM users"
            ),
            Some(false)
        );
    }

    #[test]
    fn some_statements_name_columns_after_rows() {
        let pivot = "SELECT * FROM (PIVOT u ON email USING count(*))";
        assert!(columns_from_rows(Driver::DuckDb, pivot));
        for script in ["SELECT 'pivot' AS a -- pivot", "UNPIVOT u ON a, b"] {
            assert!(!columns_from_rows(Driver::DuckDb, script), "{script}");
        }
        let keyed = r#"{"operation": "aggregate", "database": "d", "collection": "c",
            "pipeline": [{"$replaceRoot": {"newRoot": {"$arrayToObject": "$pairs"}}}]}"#;
        assert!(columns_from_rows(Driver::MongoDb, keyed));
        let plain = r#"{"operation": "find", "database": "d", "collection": "c",
            "filter": {"note": "$arrayToObject"}}"#;
        assert!(!columns_from_rows(Driver::MongoDb, plain));
    }

    #[test]
    fn every_command_of_a_script_is_judged() {
        let read = r#"{"operation":"find","collection":"a","database":"shop"}"#;
        let write = r#"{"operation":"deleteOne","collection":"a","database":"shop"}"#;
        let private = r#"{"operation":"find","collection":"system.users","database":"admin"}"#;
        assert!(only_reads(Driver::MongoDb, &format!("{read};{read}")));
        assert!(!only_reads(Driver::MongoDb, &format!("{read};{write}")));
        assert_eq!(refusal(Driver::MongoDb, &format!("{read};{write}")), None);
        assert_eq!(
            refusal(Driver::MongoDb, &format!("{read};{private}")),
            Some(BLOCKED)
        );
        assert_eq!(
            refusal(Driver::MongoDb, &format!("{read}\n{read}")),
            Some(UNCHECKED)
        );

        // A read that runs JavaScript on the server is no read to run unasked.
        for filter in [
            r#"{"$where":"while(true){}"}"#,
            r#"{"$or":[{"a":1},{"\u0024where":"true"}]}"#,
            r#"{"$expr":{"$function":{"body":"function(){}","args":[],"lang":"js"}}}"#,
        ] {
            let script = format!(
                r#"{{"operation":"find","collection":"a","database":"shop","filter":{filter}}}"#
            );
            assert_eq!(
                refusal(Driver::MongoDb, &script),
                Some(NO_JAVASCRIPT),
                "{filter}"
            );
            assert!(!only_reads(Driver::MongoDb, &script), "{filter}");
        }

        assert!(only_reads(Driver::Redis, "GET a\nTTL a"));
        assert!(!only_reads(Driver::Redis, "GET a\nDEL a"));
        assert_eq!(refusal(Driver::Redis, "GET a\nACL LIST"), Some(BLOCKED));
        // Quoting does not hide a command from the check that runs it.
        assert_eq!(refusal(Driver::Redis, "\"AC\"\"L\" LIST"), Some(BLOCKED));

        assert!(replies_unnamed_secrets(
            Driver::Redis,
            "HGET user:1 password"
        ));
        assert!(replies_unnamed_secrets(Driver::Redis, "HVALS user:1"));
        assert!(!replies_unnamed_secrets(Driver::Redis, "HGET user:1 name"));
    }
}

#[cfg(test)]
mod user_function_tests {
    use super::*;

    #[test]
    fn a_user_function_waits_for_the_user_with_full_access() {
        assert!(calls_user_function(
            Driver::Postgres,
            "SELECT purge_orders()"
        ));
        assert!(!calls_user_function(
            Driver::Postgres,
            "SELECT count(*), lower(name) FROM t"
        ));
        assert!(!calls_user_function(
            Driver::Postgres,
            "SELECT x FROM t WHERE x IN (1, 2)"
        ));
        assert_eq!(
            unasked(AiAccess::Full, Driver::Postgres, "SELECT purge_orders()"),
            None
        );
        assert_eq!(
            unasked(AiAccess::Full, Driver::Postgres, "SELECT count(*) FROM t"),
            Some(true)
        );
    }
}
