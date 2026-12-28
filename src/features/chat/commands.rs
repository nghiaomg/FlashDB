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
    match access {
        AiAccess::Ask => None,
        AiAccess::Reads => only_reads(driver, script).then_some(false),
        AiAccess::Full => risks(driver, script).is_empty().then_some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
