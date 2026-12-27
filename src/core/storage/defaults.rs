//! The settings file of a first start.

use serde_json::{Value, json};

pub fn default_preferences() -> Value {
    json!({
        "theme": "light",
        "language": "en",
        "queryHistory": [],
        "deleteHistory": [],
        "renameHistory": [],
        "sidebarWidth": 280,
        "sidebarHeight": 220
    })
}

pub fn default_root() -> Value {
    json!({
        "connections": [],
        "activeConnectionId": null,
        "snippets": default_snippets(),
        "preferences": default_preferences()
    })
}

pub fn default_snippets() -> Value {
    let now = 1_700_000_000_000i64;
    json!([
        {
            "id": "snip-default-tables-size",
            "name": "Top 20 largest tables",
            "folder": "schema",
            "sql": "-- Top 20 largest tables by total size\nSELECT\n  schemaname AS schema,\n  relname AS table_name,\n  pg_size_pretty(pg_total_relation_size(relid)) AS total_size,\n  pg_size_pretty(pg_relation_size(relid)) AS table_size,\n  pg_size_pretty(pg_indexes_size(relid)) AS index_size,\n  n_live_tup AS row_estimate\nFROM pg_stat_user_tables\nORDER BY pg_total_relation_size(relid) DESC\nLIMIT 20;",
            "description": "Quickly find heavy tables in a database.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-active-queries",
            "name": "Currently running queries",
            "folder": "monitor",
            "sql": "-- Currently running queries (with duration in seconds)\nSELECT\n  pid,\n  now() - pg_stat_activity.query_start AS duration,\n  state,\n  wait_event_type,\n  wait_event,\n  query\nFROM pg_stat_activity\nWHERE (now() - pg_stat_activity.query_start) > interval '1 second'\n  AND state IS NOT NULL\n  AND datname = current_database()\nORDER BY duration DESC;",
            "description": "Inspect long-running queries blocking your app.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-kill",
            "name": "Kill query by pid",
            "folder": "monitor",
            "sql": "-- Replace <pid> with the target process id\nSELECT pg_cancel_backend(<pid>);\n-- Forceful termination if cancel does not work:\n-- SELECT pg_terminate_backend(<pid>);",
            "description": "Cancel a running query without restarting the server.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-explain",
            "name": "EXPLAIN ANALYZE wrapper",
            "folder": "debug",
            "sql": "-- Paste your query below\nEXPLAIN (ANALYZE, BUFFERS, VERBOSE, FORMAT TEXT)\nSELECT 1;",
            "description": "Standard EXPLAIN ANALYZE for performance debugging.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-locks",
            "name": "Active locks",
            "folder": "monitor",
            "sql": "-- Lock contention\nSELECT\n  blocked_locks.pid AS blocked_pid,\n  blocked_activity.usename AS blocked_user,\n  blocking_locks.pid AS blocking_pid,\n  blocking_activity.usename AS blocking_user,\n  blocked_activity.query AS blocked_statement,\n  blocking_activity.query AS blocking_statement,\n  blocked_activity.application_name AS blocked_application\nFROM pg_catalog.pg_locks blocked_locks\nJOIN pg_catalog.pg_stat_activity blocked_activity\n  ON blocked_activity.pid = blocked_locks.pid\nJOIN pg_catalog.pg_locks blocking_locks\n  ON blocking_locks.locktype = blocked_locks.locktype\n AND blocking_locks.database IS NOT DISTINCT FROM blocked_locks.database\n AND blocking_locks.relation IS NOT DISTINCT FROM blocked_locks.relation\n AND blocking_locks.page IS NOT DISTINCT FROM blocked_locks.page\n AND blocking_locks.tuple IS NOT DISTINCT FROM blocked_locks.tuple\n AND blocking_locks.virtualxid IS NOT DISTINCT FROM blocked_locks.virtualxid\n AND blocking_locks.transactionid IS NOT DISTINCT FROM blocked_locks.transactionid\n AND blocking_locks.classid IS NOT DISTINCT FROM blocked_locks.classid\n AND blocking_locks.objid IS NOT DISTINCT FROM blocked_locks.objid\n AND blocking_locks.objsubid IS NOT DISTINCT FROM blocked_locks.objsubid\n AND blocking_locks.pid != blocked_locks.pid\nJOIN pg_catalog.pg_stat_activity blocking_activity\n  ON blocking_activity.pid = blocking_locks.pid\nWHERE NOT blocked_locks.granted;",
            "description": "Find which query is blocking another.",
            "createdAt": now,
            "updatedAt": now
        }
    ])
}
