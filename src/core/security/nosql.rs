//! What the chat may run on MongoDB and Redis. Their commands have no one way
//! of naming what they read, so only known data commands pass, on ordinary
//! databases and collections; everything else is refused.

use crate::core::security::read_only::{mongo_allowed, redis_allowed};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Reads,
    Writes,
    /// Reaches accounts, settings, scripts or the server itself.
    Refused,
    /// Has the MongoDB server run JavaScript, which can do anything for any
    /// length of time.
    RunsCode,
    /// Not written in a form that can be checked.
    Malformed,
}

const MONGO_OPERATIONS: [&str; 18] = [
    "find",
    "findone",
    "aggregate",
    "count",
    "distinct",
    "insertone",
    "insertmany",
    "updateone",
    "updatemany",
    "replaceone",
    "deleteone",
    "deletemany",
    "drop",
    "rename",
    "listindexes",
    "createindex",
    "dropindex",
    "dropindexes",
];

/// Operators whose value is JavaScript for the server to run.
const JAVASCRIPT: [&str; 3] = ["$where", "$function", "$accumulator"];

/// Databases holding accounts, sessions and the log of every write.
const PRIVATE_DATABASES: [&str; 3] = ["admin", "local", "config"];

/// Stages that show other sessions and their statements.
const PRIVATE_STAGES: [&str; 6] = [
    "$currentop",
    "$listsessions",
    "$listlocalsessions",
    "$listsampledqueries",
    "$querystats",
    "$plancachestats",
];

/// Redis commands that change keys and say nothing about the server.
const REDIS_WRITES: [&str; 57] = [
    "append",
    "decr",
    "decrby",
    "del",
    "expire",
    "expireat",
    "getdel",
    "getex",
    "getset",
    "hdel",
    "hincrby",
    "hincrbyfloat",
    "hmset",
    "hset",
    "hsetnx",
    "incr",
    "incrby",
    "incrbyfloat",
    "linsert",
    "lpop",
    "lpush",
    "lpushx",
    "lrem",
    "lset",
    "ltrim",
    "mset",
    "msetnx",
    "persist",
    "pexpire",
    "pexpireat",
    "psetex",
    "rename",
    "renamenx",
    "rpop",
    "rpush",
    "rpushx",
    "sadd",
    "set",
    "setex",
    "setnx",
    "setrange",
    "smove",
    "spop",
    "srem",
    "unlink",
    "xadd",
    "xdel",
    "xtrim",
    "zadd",
    "zincrby",
    "zpopmax",
    "zpopmin",
    "zrem",
    "zremrangebylex",
    "zremrangebyrank",
    "zremrangebyscore",
    "setbit",
];

pub fn private_database(name: &str) -> bool {
    // A blank or padded name is refused too: the server may read it as admin.
    let name = name.trim();
    name.is_empty()
        || name.contains(['\0', '$', '/', '\\', '.', ' '])
        || PRIVATE_DATABASES
            .iter()
            .any(|private| name.eq_ignore_ascii_case(private))
}

/// Whether a collection name is one an application made.
pub fn ordinary_collection(name: &str) -> bool {
    !name.is_empty() && !name.contains('$') && !name.to_ascii_lowercase().starts_with("system.")
}

/// Judges one MongoDB command, which must be in the convenience form so that
/// its collection and database stand where they can be read.
pub fn mongo_verdict(command: &Value) -> Verdict {
    let Some(map) = command.as_object() else {
        return Verdict::Malformed;
    };
    let operation = map.get("operation").and_then(Value::as_str);
    // As anything but a string, a name could be a UUID the check cannot follow.
    let collection = map.get("collection").and_then(Value::as_str);
    let database = map.get("database").and_then(Value::as_str);
    let (Some(operation), Some(collection), Some(database)) = (operation, collection, database)
    else {
        return Verdict::Malformed;
    };
    if !MONGO_OPERATIONS.contains(&operation.to_ascii_lowercase().as_str()) {
        return Verdict::Malformed;
    }
    let renamed = ["newName", "to"]
        .iter()
        .filter_map(|key| map.get(*key))
        .all(|name| name.as_str().is_some_and(ordinary_collection));
    if private_database(database)
        || map.contains_key("$db")
        || !ordinary_collection(collection)
        || !renamed
        || names_private(command)
    {
        return Verdict::Refused;
    }
    if runs_javascript(command) {
        return Verdict::RunsCode;
    }
    match mongo_allowed(command) {
        true => Verdict::Reads,
        false => Verdict::Writes,
    }
}

fn runs_javascript(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, value)| {
            JAVASCRIPT.contains(&key.to_ascii_lowercase().as_str()) || runs_javascript(value)
        }),
        Value::Array(items) => items.iter().any(runs_javascript),
        _ => false,
    }
}

/// Whether a pipeline names a collection, database or stage that is private.
fn names_private(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            // `{db, coll}` is how a stage names another database.
            let elsewhere = map.contains_key("coll")
                && map
                    .get("db")
                    .is_some_and(|db| db.as_str().is_none_or(private_database));
            elsewhere
                || map.iter().any(|(key, value)| {
                    let key = key.to_ascii_lowercase();
                    let collection = matches!(
                        key.as_str(),
                        "from" | "coll" | "into" | "$unionwith" | "$out" | "$merge"
                    );
                    PRIVATE_STAGES.contains(&key.as_str())
                        || (collection
                            && value
                                .as_str()
                                .is_some_and(|name| !ordinary_collection(name)))
                        || names_private(value)
                })
        }
        Value::Array(items) => items.iter().any(names_private),
        _ => false,
    }
}

/// Judges one Redis command, split into words.
pub fn redis_verdict(tokens: &[String]) -> Verdict {
    let Some(name) = tokens.first().map(|name| name.to_ascii_lowercase()) else {
        return Verdict::Malformed;
    };
    // These read, but show other clients, settings or their commands.
    let private = matches!(name.as_str(), "client" | "config" | "slowlog" | "select");
    if !private && redis_allowed(tokens) {
        Verdict::Reads
    } else if REDIS_WRITES.contains(&name.as_str()) {
        Verdict::Writes
    } else {
        Verdict::Refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mongo(operation: &str, collection: &str) -> Value {
        json!({ "operation": operation, "collection": collection, "database": "shop" })
    }

    #[test]
    fn mongodb_reads_and_writes_on_ordinary_collections_pass() {
        assert_eq!(mongo_verdict(&mongo("find", "orders")), Verdict::Reads);
        assert_eq!(
            mongo_verdict(&mongo("deleteMany", "orders")),
            Verdict::Writes
        );
        let mut out = mongo("aggregate", "orders");
        out["pipeline"] = json!([{ "$match": { "path": "system.log" } }, { "$out": "copy" }]);
        assert_eq!(mongo_verdict(&out), Verdict::Writes);
    }

    #[test]
    fn mongodb_accounts_are_out_of_reach() {
        let elsewhere = |database: &str, collection: &str| json!({ "operation": "find", "collection": collection, "database": database });
        let stage = |stage: Value| {
            let mut command = mongo("aggregate", "orders");
            command["pipeline"] = json!([stage]);
            command
        };
        for command in [
            elsewhere("admin", "system.users"),
            elsewhere("Admin", "people"),
            elsewhere("local", "oplog.rs"),
            elsewhere("config", "transactions"),
            mongo("find", "system.users"),
            mongo("find", "$cmd.sys.inprog"),
            stage(json!({ "$lookup": { "from": "system.users", "as": "u" } })),
            stage(json!({ "$lookup": { "from": { "db": "admin", "coll": "x" } } })),
            stage(json!({ "$unionWith": "system.profile" })),
            stage(json!({ "$facet": { "a": [{ "$unionWith": { "coll": "system.users" } }] } })),
            stage(json!({ "$out": { "db": "admin", "coll": "copy" } })),
            stage(json!({ "$currentOp": {} })),
        ] {
            assert_eq!(mongo_verdict(&command), Verdict::Refused, "{command}");
        }
        // Raw commands are not taken, nor names that are not plain text.
        for command in [
            json!({ "usersInfo": 1 }),
            json!({ "find": "system.users" }),
            json!({ "operation": "find", "collection": { "$uuid": "1" }, "database": "shop" }),
            json!({ "operation": "find", "collection": "orders" }),
            json!({ "operation": "usersInfo", "collection": "a", "database": "shop" }),
            json!([mongo("find", "orders")]),
        ] {
            assert_eq!(mongo_verdict(&command), Verdict::Malformed, "{command}");
        }
    }

    #[test]
    fn redis_accounts_settings_and_scripts_are_out_of_reach() {
        let tokens = |command: &str| -> Vec<String> {
            command.split_whitespace().map(str::to_string).collect()
        };
        for command in [
            "GET a",
            "hgetall user:1",
            "SCAN 0",
            "MEMORY USAGE a",
            "info",
        ] {
            assert_eq!(redis_verdict(&tokens(command)), Verdict::Reads, "{command}");
        }
        for command in ["SET a 1", "del a b", "EXPIRE a 10", "lpop queue"] {
            assert_eq!(
                redis_verdict(&tokens(command)),
                Verdict::Writes,
                "{command}"
            );
        }
        for command in [
            "ACL LIST",
            "acl getuser default",
            "CONFIG GET requirepass",
            "CONFIG SET requirepass x",
            "CLIENT LIST",
            "SLOWLOG GET",
            "MONITOR",
            "EVAL return 0",
            "FUNCTION LIST",
            "AUTH password",
            "MIGRATE host 1 k 0 1",
            "MODULE LOAD x",
            "FLUSHALL",
        ] {
            assert_eq!(
                redis_verdict(&tokens(command)),
                Verdict::Refused,
                "{command}"
            );
        }
    }
}

#[cfg(test)]
mod private_database_tests {
    use super::*;

    #[test]
    fn blank_and_padded_names_count_as_private() {
        for name in ["", "  ", " admin", "Admin ", "adm\0in", "a.b", "a$b"] {
            assert!(private_database(name), "{name:?}");
        }
        assert!(!private_database("shop"));
    }
}
