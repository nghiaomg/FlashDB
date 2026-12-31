//! What a connection marked read-only may run. The check is an allow list: a
//! statement it does not recognise is refused. PostgreSQL and MySQL sessions
//! are also set read-only by the database itself.

use crate::core::model::driver::Driver;
use crate::core::sql::lexer::{Kind, tokenize};
use crate::core::sql::split::{is_executable_comment, split_sql_statements};
use serde_json::Value;

pub const REFUSED: &str = "This connection is read-only";

/// Words that make an SQL statement write, or lift the session's protection.
const WRITES: [&str; 14] = [
    "insert", "update", "delete", "merge", "drop", "create", "alter", "truncate", "grant",
    "revoke", "call", "copy", "into", "vacuum",
];

/// Functions whose effect a rolled-back transaction does not take back: they
/// act on other sessions, server files, locks or other servers, or run SQL
/// text of their own that could.
const IRREVERSIBLE: &[&str] = &[
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_log_backend_memory_contexts",
    "pg_switch_wal",
    "pg_create_restore_point",
    "pg_promote",
    "pg_wal_replay_pause",
    "pg_wal_replay_resume",
    "pg_backup_start",
    "pg_backup_stop",
    "pg_start_backup",
    "pg_stop_backup",
    "pg_create_physical_replication_slot",
    "pg_create_logical_replication_slot",
    "pg_copy_physical_replication_slot",
    "pg_copy_logical_replication_slot",
    "pg_drop_replication_slot",
    "pg_replication_slot_advance",
    "pg_logical_slot_get_changes",
    "pg_logical_slot_get_binary_changes",
    "pg_replication_origin_create",
    "pg_replication_origin_drop",
    "pg_replication_origin_advance",
    "pg_stat_reset",
    "pg_stat_reset_shared",
    "pg_stat_reset_slru",
    "pg_stat_reset_single_table_counters",
    "pg_stat_reset_single_function_counters",
    "pg_stat_reset_replication_slot",
    "pg_stat_reset_subscription_stats",
    "pg_stat_statements_reset",
    "pg_advisory_lock",
    "pg_advisory_lock_shared",
    "pg_try_advisory_lock",
    "pg_try_advisory_lock_shared",
    "pg_advisory_unlock",
    "pg_advisory_unlock_shared",
    "pg_advisory_unlock_all",
    "pg_file_write",
    "pg_file_rename",
    "pg_file_unlink",
    "pg_file_sync",
    "lo_export",
    "setval",
    "dblink",
    "dblink_exec",
    "dblink_open",
    "dblink_fetch",
    "dblink_close",
    "dblink_send_query",
    "dblink_connect",
    "dblink_connect_u",
    "dblink_disconnect",
    "query_to_xml",
    "query_to_xmlschema",
    "query_to_xml_and_xmlschema",
    "ts_stat",
    "ts_rewrite",
    "crosstab",
    "crosstab2",
    "crosstab3",
    "crosstab4",
    "connectby",
    "get_lock",
    "release_lock",
    "release_all_locks",
    "sys_exec",
    "sys_eval",
    "sys_set",
];

/// Functions that write, though a rollback would undo them.
const WRITING: &[&str] = &[
    "set_config",
    "nextval",
    "lo_create",
    "lo_creat",
    "lo_from_bytea",
    "lo_import",
    "lo_put",
    "lowrite",
    "lo_truncate",
    "lo_truncate64",
    "lo_unlink",
    "pg_notify",
    "pg_logical_emit_message",
];

/// The names `tokens` call as functions, quoted or not, in lower case.
pub fn calls<'a>(tokens: &'a [(Kind, &str)]) -> impl Iterator<Item = String> + 'a {
    let code: Vec<&(Kind, &str)> = tokens
        .iter()
        .filter(|(kind, _)| !matches!(kind, Kind::Space | Kind::Comment))
        .collect();
    let names: Vec<String> = code
        .windows(2)
        .filter(|pair| pair[1].1 == "(")
        .filter_map(|pair| match pair[0] {
            (Kind::Word, name) => Some(name.to_ascii_lowercase()),
            (Kind::Quoted, name) => Some(unquoted(name).to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    names.into_iter()
}

fn unquoted(name: &str) -> String {
    let Some(quote) = name.chars().next() else {
        return String::new();
    };
    let inner = name.strip_prefix(quote).unwrap_or(name);
    let inner = inner.strip_suffix(quote).unwrap_or(inner);
    inner.replace(&format!("{quote}{quote}"), &quote.to_string())
}

/// Whether `statement` calls, or may hide a call of, a built-in that does what
/// running it again would repeat.
pub fn calls_a_writer(driver: Driver, statement: &str) -> bool {
    let tokens = tokenize(driver, statement);
    // MySQL runs what such a comment holds.
    let hidden = driver == Driver::MySql
        && tokens
            .iter()
            .any(|(kind, text)| *kind == Kind::Comment && is_executable_comment(text));
    // A Unicode escape in `U&"…"` can spell any name.
    let escaped = tokens.windows(3).any(|three| {
        three[0].1.eq_ignore_ascii_case("u") && three[1].1 == "&" && three[2].0 == Kind::Quoted
    });
    hidden
        || escaped
        || calls(&tokens)
            .any(|name| IRREVERSIBLE.contains(&name.as_str()) || WRITING.contains(&name.as_str()))
}

/// Whether one statement only reads.
fn statement_reads(driver: Driver, statement: &str) -> bool {
    if calls_a_writer(driver, statement) {
        return false;
    }
    let words: Vec<String> = tokenize(driver, statement)
        .iter()
        .filter(|(kind, _)| *kind == Kind::Word)
        .map(|(_, text)| text.to_ascii_lowercase())
        .collect();
    matches!(
        words.first().map(String::as_str),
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
}

/// Whether trying `sql` and rolling it back could still change something.
pub fn irreversible(driver: Driver, sql: &str) -> bool {
    split_sql_statements(driver, sql).iter().any(|statement| {
        calls(&tokenize(driver, statement)).any(|name| IRREVERSIBLE.contains(&name.as_str()))
    })
}

// KEYS walks every key in one blocking call, so it is not a read to run
// unasked on a shared server; SCAN is the form that yields.
const REDIS_READS: [&str; 43] = [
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
        .all(|statement| statement_reads(driver, statement))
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
        "object" => matches!(
            sub.as_deref(),
            Some("encoding" | "freq" | "idletime" | "refcount" | "help")
        ),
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

/// A benchmark runs its script many times, so only reading is allowed.
pub fn is_read_only(driver: Driver, sql: &str) -> bool {
    let statements = split_sql_statements(driver, sql);
    !statements.is_empty()
        && statements.iter().all(|statement| {
            let first = tokenize(driver, statement)
                .into_iter()
                .find(|(kind, _)| *kind == Kind::Word)
                .map(|(_, text)| text.to_ascii_lowercase());
            matches!(
                first.as_deref(),
                Some("select" | "with" | "show" | "values" | "table")
            )
        })
        && sql_allowed(driver, sql)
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
    fn disguised_writes_do_not_pass() {
        for sql in [
            r#"select "set_config"('default_transaction_read_only', 'off', false)"#,
            "select pg_catalog.\"pg_terminate_backend\" /* x */ (1)",
            r#"select U&"set\005Fconfig"('a', 'b', false)"#,
            "select $q$'$q$, set_config('a', 'off', false), '1'",
            "select 1 /* /* */ ' */ , set_config('a', 'off', false) --'",
            "select query_to_xml('select 1', true, false, '')",
            "select lo_from_bytea(0, 'x')",
        ] {
            assert!(!sql_allowed(Driver::Postgres, sql), "{sql}");
        }
        for sql in [
            "select 1--1; set session transaction read write",
            "/*! set session transaction read write */",
            "select 1 /*M! into outfile '/tmp/x' */",
            "select `get_lock`('a', 1)",
            r#"select "a\"", 1; set @x = 1; select """#,
        ] {
            assert!(!sql_allowed(Driver::MySql, sql), "{sql}");
        }
        // Names that are only written about, or are columns.
        for sql in [
            r#"select "update", lo_price, 'set_config(' from t"#,
            "select 1 -- pg_terminate_backend(1)",
        ] {
            assert!(sql_allowed(Driver::Postgres, sql), "{sql}");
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

    #[test]
    fn only_reading_scripts_may_be_repeated() {
        for sql in [
            "select 1",
            "with a as (select 1) select * from a; show x",
            "select 'delete'",
        ] {
            assert!(is_read_only(Driver::Postgres, sql), "{sql}");
        }
        for sql in [
            "",
            "delete from t",
            "select 1; drop table t",
            "with a as (delete from t returning *) select * from a",
            "select * into u from t",
            "select nextval('s')",
        ] {
            assert!(!is_read_only(Driver::Postgres, sql), "{sql}");
        }
    }
}

#[cfg(test)]
mod redis_object_tests {
    use super::redis_allowed;

    fn tokens(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn only_reading_object_subcommands_pass() {
        assert!(redis_allowed(&tokens(&["OBJECT", "ENCODING", "k"])));
        assert!(!redis_allowed(&tokens(&["OBJECT", "FREQ-RESET"])));
        assert!(!redis_allowed(&tokens(&["OBJECT", "anything"])));
        assert!(!redis_allowed(&tokens(&["OBJECT"])));
    }
}
