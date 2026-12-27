//! What a connection marked read-only may run. The check is an allow list: a
//! statement it does not recognise is refused. PostgreSQL and MySQL sessions
//! are also set read-only by the database itself.

use crate::backend::db::{Driver, split_sql_statements};
use crate::domain::query_guard::{Kind, tokenize};
use serde_json::Value;

pub const REFUSED: &str = "This connection is read-only";

/// Words that make an SQL statement write, or lift the session's protection.
const WRITES: [&str; 17] = [
    "insert",
    "update",
    "delete",
    "merge",
    "drop",
    "create",
    "alter",
    "truncate",
    "grant",
    "revoke",
    "call",
    "copy",
    "into",
    "nextval",
    "setval",
    "set_config",
    "vacuum",
];

const REDIS_READS: [&str; 44] = [
    "bitcount",
    "dbsize",
    "exists",
    "get",
    "getbit",
    "getrange",
    "hexists",
    "hget",
    "hgetall",
    "hkeys",
    "hlen",
    "hmget",
    "hscan",
    "hvals",
    "info",
    "keys",
    "lindex",
    "llen",
    "lrange",
    "mget",
    "ping",
    "pttl",
    "scan",
    "scard",
    "select",
    "sismember",
    "smembers",
    "srandmember",
    "sscan",
    "strlen",
    "time",
    "ttl",
    "type",
    "xlen",
    "xrange",
    "xrevrange",
    "zcard",
    "zcount",
    "zrange",
    "zrangebyscore",
    "zrank",
    "zrevrange",
    "zscan",
    "zscore",
];

/// MongoDB commands and convenience operations that only read, lower-cased.
const MONGO_READS: [&str; 16] = [
    "find",
    "findone",
    "count",
    "countdocuments",
    "distinct",
    "aggregate",
    "listindexes",
    "listcollections",
    "listdatabases",
    "collstats",
    "dbstats",
    "explain",
    "ping",
    "buildinfo",
    "serverstatus",
    "connectionstatus",
];

/// Whether every statement of an SQL script only reads.
pub fn sql_allowed(driver: Driver, script: &str) -> bool {
    split_sql_statements(driver, script)
        .iter()
        .all(|statement| {
            let words: Vec<String> = tokenize(statement)
                .iter()
                .filter(|(kind, _)| *kind == Kind::Word)
                .map(|(_, text)| text.to_ascii_lowercase())
                .collect();
            let first = words.first().map(String::as_str);
            matches!(
                first,
                None | Some(
                    "select"
                        | "with"
                        | "show"
                        | "values"
                        | "table"
                        | "explain"
                        | "describe"
                        | "desc"
                        | "begin"
                        | "commit"
                        | "rollback"
                )
            ) && !words.iter().any(|word| {
                // `BEGIN READ WRITE` would undo the session's setting.
                WRITES.contains(&word.as_str()) || word == "write"
            })
        })
}

/// Whether one Redis command, split into words, only reads.
pub fn redis_allowed(tokens: &[String]) -> bool {
    let Some(name) = tokens.first().map(|name| name.to_ascii_lowercase()) else {
        return true;
    };
    let sub = tokens.get(1).map(|word| word.to_ascii_lowercase());
    match name.as_str() {
        "client" => sub.as_deref() == Some("list"),
        "config" | "slowlog" => sub.as_deref() == Some("get"),
        "memory" => sub.as_deref() == Some("usage"),
        "object" => sub.as_deref() != Some("freq-reset"),
        _ => REDIS_READS.contains(&name.as_str()),
    }
}

/// Whether a MongoDB command or convenience object only reads.
pub fn mongo_allowed(command: &Value) -> bool {
    let Some(map) = command.as_object() else {
        return false;
    };
    let name = match map.get("operation").and_then(Value::as_str) {
        Some(operation) => operation,
        None => match map.keys().next() {
            Some(first) => first,
            None => return false,
        },
    };
    MONGO_READS.contains(&name.to_ascii_lowercase().as_str()) && !writes_out(command)
}

/// An aggregation stage that stores its result.
fn writes_out(value: &Value) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(key, value)| key == "$out" || key == "$merge" || writes_out(value)),
        Value::Array(items) => items.iter().any(writes_out),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tokens(command: &str) -> Vec<String> {
        command.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn sql_reads_pass_and_writes_do_not() {
        for sql in [
            "select * from users",
            "with a as (select 1) select * from a; show search_path",
            "explain select 1",
            "begin; select 'delete'; rollback",
        ] {
            assert!(sql_allowed(Driver::Postgres, sql), "{sql}");
        }
        for sql in [
            "delete from users",
            "select 1; drop table users",
            "with gone as (delete from users returning *) select * from gone",
            "explain analyze update users set a = 1",
            "select * into copy_of from users",
            "set session default_transaction_read_only = off",
            "select set_config('default_transaction_read_only', 'off', false)",
            "begin read write",
        ] {
            assert!(!sql_allowed(Driver::Postgres, sql), "{sql}");
        }
    }

    #[test]
    fn redis_and_mongo_use_allow_lists() {
        assert!(redis_allowed(&tokens("HGETALL h")));
        assert!(redis_allowed(&tokens("config get maxmemory")));
        for command in ["SET a 1", "DEL a", "FLUSHALL", "config set a b", "EVAL x 0"] {
            assert!(!redis_allowed(&tokens(command)), "{command}");
        }
        assert!(mongo_allowed(&json!({"find": "a", "filter": {}})));
        assert!(mongo_allowed(
            &json!({"collection": "a", "operation": "findOne"})
        ));
        assert!(!mongo_allowed(&json!({"delete": "a", "deletes": []})));
        assert!(!mongo_allowed(
            &json!({"collection": "a", "operation": "insertOne"})
        ));
        assert!(!mongo_allowed(
            &json!({"aggregate": "a", "pipeline": [{"$match": {}}, {"$out": "b"}]})
        ));
    }
}
