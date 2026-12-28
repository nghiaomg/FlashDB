//! Session list and kill commands for the server monitor. Port of
//! `src/lib/serverMonitor.ts`.

use crate::core::model::driver::Driver;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerSession {
    pub id: String,
    pub user: String,
    pub database: String,
    pub state: String,
    pub command: String,
    pub seconds: Option<i64>,
    /// Sessions holding a lock this one waits for (PostgreSQL only).
    pub blocked_by: Vec<String>,
}

/// The statement listing client sessions, for the engines that have one.
pub fn activity_query(driver: Driver) -> Option<&'static str> {
    match driver {
        Driver::Postgres => Some(
            "SELECT pid::text AS id, usename AS \"user\", datname AS database, state, \
             left(query, 500) AS command, \
             extract(epoch from (now() - query_start))::bigint AS duration_sec, \
             pg_blocking_pids(pid)::text AS blocked_by FROM pg_stat_activity \
             WHERE backend_type = 'client backend' AND pid <> pg_backend_pid() \
             ORDER BY duration_sec DESC NULLS LAST LIMIT 500;",
        ),
        Driver::MySql => Some(
            "SELECT id AS `id`, user AS `user`, db AS `database`, state AS `state`, \
             left(info, 500) AS `command`, time AS `duration_sec` \
             FROM information_schema.processlist ORDER BY time DESC LIMIT 500;",
        ),
        Driver::Redis => Some("CLIENT LIST"),
        Driver::DuckDb | Driver::Sqlite | Driver::ClickHouse | Driver::MongoDb => None,
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

fn text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// Session ids out of `{1,2}`, `[1,2]` or a JSON array.
fn blockers(value: Option<&Value>) -> Vec<String> {
    text(value)
        .split(|c: char| !c.is_ascii_digit())
        .filter(|id| valid_id(id))
        .map(str::to_string)
        .collect()
}

pub fn parse_sessions(driver: Driver, rows: &[Map<String, Value>]) -> Vec<ServerSession> {
    if driver == Driver::Redis {
        return parse_client_list(rows);
    }
    rows.iter()
        .filter_map(|row| {
            let id = text(row.get("id")).trim().to_string();
            (!id.is_empty()).then(|| ServerSession {
                id,
                user: text(row.get("user")),
                database: text(row.get("database")),
                state: text(row.get("state")),
                command: text(row.get("command")),
                seconds: text(row.get("duration_sec")).parse().ok(),
                blocked_by: blockers(row.get("blocked_by")),
            })
        })
        .collect()
}

/// `CLIENT LIST` answers lines of `key=value` pairs.
fn parse_client_list(rows: &[Map<String, Value>]) -> Vec<ServerSession> {
    let replies: Vec<String> = rows.iter().map(|row| text(row.values().next())).collect();
    replies
        .iter()
        .flat_map(|reply| reply.lines())
        .filter_map(|line| {
            let field = |name: &str| {
                line.split_whitespace()
                    .filter_map(|token| token.split_once('='))
                    .find(|(key, _)| *key == name)
                    .map_or_else(String::new, |(_, value)| value.to_string())
            };
            let id = field("id");
            valid_id(&id).then(|| ServerSession {
                id,
                user: field("name"),
                database: field("db"),
                state: field("flags"),
                command: field("cmd"),
                seconds: field("idle").parse().ok(),
                blocked_by: Vec::new(),
            })
        })
        .collect()
}

/// The command stopping a session's statement, or ending the session when
/// `terminate` is set. `None` for ids that are not plain numbers.
pub fn kill_command(driver: Driver, id: &str, terminate: bool) -> Option<String> {
    if !valid_id(id) {
        return None;
    }
    match driver {
        Driver::Postgres => Some(format!(
            "SELECT pg_{}_backend({id});",
            if terminate { "terminate" } else { "cancel" }
        )),
        Driver::MySql => Some(format!(
            "KILL {} {id};",
            if terminate { "CONNECTION" } else { "QUERY" }
        )),
        // Redis can only close the connection.
        Driver::Redis => Some(format!("CLIENT KILL ID {id}")),
        Driver::DuckDb | Driver::Sqlite | Driver::ClickHouse | Driver::MongoDb => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(value: Value) -> Vec<Map<String, Value>> {
        serde_json::from_value(value).expect("rows")
    }

    #[test]
    fn reads_sessions_and_their_blockers() {
        let sessions = parse_sessions(
            Driver::Postgres,
            &rows(json!([
                {"id": "12", "user": "app", "duration_sec": "7", "blocked_by": "{3,4}"},
                {"id": "", "user": "ghost"},
                {"id": "13", "blocked_by": "{}"}
            ])),
        );
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].blocked_by, ["3", "4"]);
        assert_eq!(sessions[0].seconds, Some(7));
        assert!(sessions[1].blocked_by.is_empty());
    }

    #[test]
    fn reads_redis_client_lines() {
        let reply = "id=5 name=worker db=0 idle=3 cmd=get\nid=x cmd=bad\n";
        let sessions = parse_sessions(Driver::Redis, &rows(json!([{"value": reply}])));
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            (sessions[0].id.as_str(), sessions[0].seconds),
            ("5", Some(3))
        );
    }

    #[test]
    fn kill_commands_reject_anything_but_a_number() {
        assert_eq!(
            kill_command(Driver::Postgres, "1); DROP TABLE t;--", true),
            None
        );
        assert_eq!(
            kill_command(Driver::Postgres, "42", true).as_deref(),
            Some("SELECT pg_terminate_backend(42);")
        );
        assert_eq!(
            kill_command(Driver::MySql, "42", false).as_deref(),
            Some("KILL QUERY 42;")
        );
        assert_eq!(kill_command(Driver::DuckDb, "1", false), None);
    }
}

/// Needs a PostgreSQL server: set `FLASHDB_TEST_PG` to its host (password
/// `test`, database `shop`) and run with `--ignored`.
#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::core::engine::drivers::Conn;
    use crate::core::model::driver::ConnectionConfig;

    #[tokio::test]
    #[ignore = "needs a PostgreSQL server"]
    async fn lists_a_blocked_session_and_ends_it() {
        let config = ConnectionConfig {
            host: std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG"),
            user: "postgres".to_string(),
            password: "test".to_string(),
            database: "shop".to_string(),
            ..ConnectionConfig::default()
        };
        let open = || async { Conn::open(&config).await.expect("connect") };
        let (holder, waiter, monitor) = (open().await, open().await, open().await);
        holder
            .run_query("SELECT pg_advisory_lock(4242)")
            .await
            .expect("lock");
        let blocked =
            tokio::spawn(async move { waiter.run_query("SELECT pg_advisory_lock(4242)").await });
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;

        let sql = activity_query(Driver::Postgres).expect("query");
        let out = monitor.run_query(sql).await.expect("activity");
        let rows: Vec<_> = out
            .rows
            .iter()
            .filter_map(|row| serde_json::to_value(row).ok()?.as_object().cloned())
            .collect();
        let sessions = parse_sessions(Driver::Postgres, &rows);
        let waiting = sessions
            .iter()
            .find(|session| !session.blocked_by.is_empty())
            .expect("a blocked session");
        assert!(sessions.iter().any(|s| s.id == waiting.blocked_by[0]));
        assert!(waiting.command.contains("pg_advisory_lock"));

        let kill = kill_command(Driver::Postgres, &waiting.id, false).expect("command");
        monitor.run_query(&kill).await.expect("cancel");
        assert!(blocked.await.expect("join").is_err());
    }
}
