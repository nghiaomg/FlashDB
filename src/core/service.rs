//! The backend service: every operation the UI can request, as plain async
//! functions. Each returns the same JSON reply shape the former Tauri IPC
//! commands returned (`{ ok, … }`), so the UI logic that consumes those replies
//! stays unchanged.

use crate::core::engine::drivers::Conn;
use crate::core::model::activity;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use crate::core::security::read_only;
use crate::core::security::secrets::Secrets;
use crate::core::sql::dry_run;
use crate::core::storage::prefs;
use crate::core::storage::store::Store;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use tokio::sync::{Mutex, oneshot};

/// Process-wide state: the persistent store plus one live session per profile.
pub struct Backend {
    pub store: Store,
    conns: Mutex<HashMap<String, Arc<Conn>>>,
    /// Cancel senders of the runs that can be stopped, by run key: (generation, sender).
    cancellations: Mutex<HashMap<String, (u64, oneshot::Sender<()>)>>,
    cancel_seq: AtomicU64,
}

impl Backend {
    pub fn new(store: Store) -> Backend {
        Backend {
            store,
            conns: Mutex::new(HashMap::new()),
            cancellations: Mutex::default(),
            cancel_seq: AtomicU64::new(0),
        }
    }
}

fn fail(error: impl Into<String>) -> Value {
    json!({ "ok": false, "error": error.into() })
}

fn ok_query(out: QueryOutput, elapsed_ms: u128) -> Value {
    let row_count = if out.fields.is_empty() {
        out.affected
    } else {
        out.rows.len() as u64
    };
    json!({
        "ok": true,
        "rows": out.rows,
        "fields": out.fields,
        "rowCount": row_count,
        "elapsedMs": elapsed_ms as u64,
        "command": out.command
    })
}

fn ok_rows(rows: Vec<serde_json::Map<String, Value>>) -> Value {
    json!({ "ok": true, "rows": rows })
}

async fn active_connection(backend: &Backend, connection_id: &str) -> Result<Arc<Conn>, Value> {
    backend
        .conns
        .lock()
        .await
        .get(connection_id)
        .cloned()
        .ok_or_else(|| fail("No active connection. Connect first."))
}

fn stored_config(backend: &Backend, id: &str) -> Option<ConnectionConfig> {
    prefs::connections(&backend.store)
        .into_iter()
        .map(|profile| profile.config)
        .find(|config| config.id == id)
}

/// Opens a session for a stored profile and makes it the active connection.
pub async fn connection_connect(backend: &Backend, id: &str) -> Value {
    let Some(config) = stored_config(backend, id) else {
        return fail("Connection profile not found");
    };

    let mut conn = match Conn::open(&config).await {
        Ok(conn) => conn,
        Err(error) => return fail(error),
    };
    let asked = Instant::now();
    let version = match conn.server_version().await {
        Ok(version) => version,
        Err(error) => return fail(error),
    };
    let latency = asked.elapsed().as_millis() as u64;
    let read_only = prefs::connections(&backend.store)
        .iter()
        .any(|profile| profile.config.id == id && profile.is_read_only());
    if read_only && let Err(error) = conn.make_read_only().await {
        return fail(error);
    }

    {
        let mut connections = backend.conns.lock().await;
        let old = connections.insert(id.to_string(), Arc::new(conn));
        drop(old);
    }
    if let Err(error) = backend.store.set("activeConnectionId", json!(id)) {
        return fail(error);
    }
    json!({ "ok": true, "latencyMs": latency, "serverVersion": version })
}

pub async fn connection_disconnect(backend: &Backend, id: &str) -> bool {
    let removed = backend.conns.lock().await.remove(id);
    drop(removed);
    if backend.store.get("activeConnectionId").as_str() == Some(id) {
        return backend.store.set("activeConnectionId", Value::Null).is_ok();
    }
    true
}

async fn register_cancel(backend: &Backend, key: &str) -> (u64, oneshot::Receiver<()>) {
    let (sender, receiver) = oneshot::channel();
    let token = backend.cancel_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let mut pending = backend.cancellations.lock().await;
    if let Some((_, previous)) = pending.insert(key.to_string(), (token, sender)) {
        // A second run under the same key supersedes the first one.
        let _ = previous.send(());
    }
    (token, receiver)
}

async fn clear_cancel(backend: &Backend, key: &str, token: u64) {
    let mut pending = backend.cancellations.lock().await;
    if pending.get(key).map(|(current, _)| *current) == Some(token) {
        pending.remove(key);
    }
}

/// Stops the run started under `key`. False when none is.
pub async fn query_cancel(backend: &Backend, key: &str) -> bool {
    let pending = backend.cancellations.lock().await.remove(key);
    pending.is_some_and(|(_, sender)| sender.send(()).is_ok())
}

/// Runs `work` until it finishes or [`query_cancel`] is called for the connection.
async fn with_cancellation(
    backend: &Backend,
    key: &str,
    work: impl Future<Output = Value>,
) -> Value {
    let (token, cancel) = register_cancel(backend, key).await;
    let reply = tokio::select! {
        reply = work => reply,
        _ = cancel => fail("Query canceled"),
    };
    clear_cancel(backend, key, token).await;
    reply
}

pub async fn query_run(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    let mut reply = match conn.run_query(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    };
    reply["inTransaction"] = json!(conn.in_transaction());
    reply
}

/// [`query_run`] for the editor: every statement's result, in `results`, with
/// unbounded reads cut to their first page.
pub async fn query_script(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    let mut reply = match conn.run_script(sql).await {
        Ok(results) => {
            let elapsed = start.elapsed().as_millis();
            let results: Vec<Value> = results
                .into_iter()
                .map(|result| {
                    let mut value = ok_query(result.output, elapsed);
                    value["statement"] = json!(result.statement);
                    value["more"] = json!(result.more);
                    value
                })
                .collect();
            json!({ "ok": true, "elapsedMs": elapsed as u64, "results": results })
        }
        Err(error) => fail(error),
    };
    reply["inTransaction"] = json!(conn.in_transaction());
    reply
}

/// The next rows of a statement [`query_script`] cut short.
pub async fn query_page(
    backend: &Backend,
    connection_id: &str,
    statement: &str,
    offset: usize,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    match conn.run_page(statement, offset).await {
        Ok((output, more)) => {
            let mut reply = ok_query(output, start.elapsed().as_millis());
            reply["more"] = json!(more);
            reply
        }
        Err(error) => fail(error),
    }
}

/// Tries one `INSERT`, `UPDATE` or `DELETE` and undoes it. `rows` are the rows
/// it would change, new values shown as `old → new` in the `changed` columns.
/// `skipped` says the statement does what undoing cannot take back.
pub async fn query_dry_run(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let mut conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    if let Err(error) = conn.check_dry_run(sql) {
        return fail(error);
    }
    let Some(plan) = dry_run::plan(conn.driver(), sql) else {
        return fail("This statement cannot be tried out");
    };
    if read_only::irreversible(conn.driver(), sql) {
        return json!({ "ok": true, "affected": null, "skipped": true });
    }
    // A session of its own: no other tab's statement lands in the transaction.
    if conn.driver() != Driver::DuckDb {
        let Some(config) = stored_config(backend, connection_id) else {
            return fail("Connection profile not found");
        };
        // It reads the statement the way the tab's session would.
        let settings = match conn.session_settings().await {
            Ok(settings) => settings,
            Err(error) => return fail(error),
        };
        let own = match Conn::open(&config).await {
            Ok(own) => own,
            Err(error) => return fail(error),
        };
        for setting in settings {
            if let Err(error) = own.run_query(&setting).await {
                return fail(error);
            }
        }
        conn = Arc::new(own);
    }
    let outcome = match conn.dry_run(&plan).await {
        Ok(outcome) => outcome,
        Err(error) => return fail(error),
    };
    let mut reply = json!({ "ok": true, "affected": outcome.affected });
    if let Some(mut output) = outcome.rows {
        output.rows.truncate(dry_run::PREVIEW_ROWS);
        let names: Vec<String> = output.fields.iter().map(|f| f.name.clone()).collect();
        let order = dry_run::merge(&names, &mut output.rows, &plan.changed);
        output.fields = order
            .iter()
            .filter_map(|name| output.fields.iter().find(|f| &f.name == name).cloned())
            .collect();
        reply["fields"] = json!(output.fields);
        reply["rows"] = json!(output.rows);
        reply["changed"] = json!(plan.changed);
    }
    reply
}

/// A read-only session of its own for a stored profile.
async fn open_read_only(config: &ConnectionConfig) -> Result<Conn, String> {
    let mut conn = Conn::open(config).await?;
    conn.make_read_only().await?;
    Ok(conn)
}

/// [`query_run`] for a script nobody has reviewed: the database refuses writes.
pub async fn query_read_only(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let mut conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    // A DuckDB file opens once; the others get a session no other tab uses.
    if matches!(conn.driver(), Driver::Postgres | Driver::MySql) {
        let Some(config) = stored_config(backend, connection_id) else {
            return fail("Connection profile not found");
        };
        conn = match open_read_only(&config).await {
            Ok(own) => Arc::new(own),
            Err(error) => return fail(error),
        };
    }
    let start = Instant::now();
    match conn.run_read_only(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    }
}

/// [`query_read_only`] on a connection opened for this call and dropped after
/// it, for profiles the app need not be connected to.
pub async fn query_once_read_only(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let Some(config) = stored_config(backend, connection_id) else {
        return fail("Connection profile not found");
    };
    let conn = match open_read_only(&config).await {
        Ok(conn) => conn,
        Err(error) => return fail(error),
    };
    let start = Instant::now();
    let reply = match conn.run_read_only(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    };
    record_reply(backend, connection_id, sql, start, &reply);
    reply
}

const MONGO_CHANGES: [&str; 11] = [
    "insert",
    "update",
    "delete",
    "findAndModify",
    "create",
    "drop",
    "createIndexes",
    "dropIndexes",
    "collMod",
    "dropDatabase",
    "renameCollection",
];

/// A MongoDB command; `documents` holds the reply in Extended JSON.
pub async fn mongo_command(
    backend: &Backend,
    connection_id: &str,
    database: &str,
    command: Value,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    // The command's name is its first key; only changes are worth a line.
    let changes = command
        .as_object()
        .and_then(|map| map.keys().next())
        .is_some_and(|name| MONGO_CHANGES.contains(&name.as_str()));
    let text = changes.then(|| command.to_string());
    let result = conn.mongo_command(database, command).await;
    if let Some(text) = text {
        let error = result.as_ref().err().map(String::as_str);
        record(backend, connection_id, &text, start, None, error);
    }
    match result {
        Ok(documents) => json!({ "ok": true, "documents": documents }),
        Err(error) => fail(error),
    }
}

pub async fn dump(
    backend: &Backend,
    connection_id: &str,
    database: &str,
) -> Result<Vec<Value>, String> {
    match active_connection(backend, connection_id).await {
        Ok(conn) => conn.dump(database).await,
        Err(error) => Err(error["error"].as_str().unwrap_or_default().to_string()),
    }
}

pub async fn restore_dump(
    backend: &Backend,
    connection_id: &str,
    database: &str,
    objects: &[Value],
    overwrite: bool,
) -> Result<(u64, u64), String> {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Err(error["error"].as_str().unwrap_or_default().to_string()),
    };
    let start = Instant::now();
    let result = conn.restore_dump(database, objects, overwrite).await;
    record(
        backend,
        connection_id,
        &format!("RESTORE backup of {} objects", objects.len()),
        start,
        result.as_ref().ok().map(|(written, _)| *written),
        result.as_ref().err().map(String::as_str),
    );
    result
}

pub async fn query_explain(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.explain(sql).await {
        Ok(plan) => json!({ "ok": true, "plan": plan }),
        Err(error) => fail(error),
    }
}

/// [`query_run`] or [`query_explain`] that [`query_cancel`] can stop. The key
/// names one editor: other queries on the same connection are left alone.
pub async fn run_cancellable(
    backend: &Backend,
    key: &str,
    connection_id: &str,
    sql: &str,
    explain: bool,
) -> Value {
    let start = Instant::now();
    let reply = with_cancellation(backend, key, async {
        if explain {
            query_explain(backend, connection_id, sql).await
        } else {
            query_run(backend, connection_id, sql).await
        }
    })
    .await;
    if !explain {
        record_reply(backend, connection_id, sql, start, &reply);
    }
    reply
}

/// [`run_cancellable`] through [`query_script`].
pub async fn script_cancellable(
    backend: &Backend,
    key: &str,
    connection_id: &str,
    sql: &str,
) -> Value {
    let start = Instant::now();
    let work = query_script(backend, connection_id, sql);
    let reply = with_cancellation(backend, key, work).await;
    record_reply(backend, connection_id, sql, start, &reply);
    reply
}

/// [`query_run`] for a statement a form wrote, which belongs in the log.
pub async fn query_run_logged(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let start = Instant::now();
    let reply = query_run(backend, connection_id, sql).await;
    record_reply(backend, connection_id, sql, start, &reply);
    reply
}

fn record_reply(backend: &Backend, id: &str, sql: &str, start: Instant, reply: &Value) {
    let error =
        (reply["ok"].as_bool() != Some(true)).then(|| reply["error"].as_str().unwrap_or_default());
    let rows = reply["rowCount"].as_u64();
    record(backend, id, sql, start, rows, error);
}

/// Adds one line to the activity log, with passwords masked.
pub fn record(
    backend: &Backend,
    connection_id: &str,
    statement: &str,
    start: Instant,
    rows: Option<u64>,
    error: Option<&str>,
) {
    let profiles = prefs::connections(&backend.store);
    let secrets = Secrets::collect(profiles.iter().map(|profile| &profile.config), "");
    let connection = profiles
        .iter()
        .find(|profile| profile.config.id == connection_id)
        .map(|profile| profile.config.name.clone())
        .unwrap_or_default();
    let statement = activity::sanitize(&secrets.redact(statement));
    let error = error.map(|error| activity::sanitize_error(&secrets.redact(error), &statement));
    prefs::push_activity(
        &backend.store,
        activity::Entry {
            ts: chrono::Utc::now().timestamp_millis(),
            connection,
            statement,
            duration_ms: start.elapsed().as_millis() as u64,
            rows,
            error,
        },
    );
}

pub async fn query_transaction(
    backend: &Backend,
    connection_id: &str,
    statements: &[String],
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    let script = statements.join(";\n");
    match conn.transaction(statements).await {
        Ok(affected_counts) => {
            let rows = affected_counts.iter().sum();
            record(backend, connection_id, &script, start, Some(rows), None);
            json!({ "ok": true, "affectedCounts": affected_counts })
        }
        Err(error) => {
            record(backend, connection_id, &script, start, None, Some(&error));
            fail(error)
        }
    }
}

pub async fn schema_schemas(backend: &Backend, connection_id: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.schemas().await {
        Ok(rows) => json!({ "ok": true, "rows": rows }),
        Err(error) => fail(error),
    }
}

pub async fn schema_tables(backend: &Backend, connection_id: &str, schema: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.tables(schema).await {
        Ok(rows) => ok_rows(rows),
        Err(error) => fail(error),
    }
}

pub async fn schema_columns(
    backend: &Backend,
    connection_id: &str,
    schema: &str,
    table: &str,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.columns(schema, table).await {
        Ok(rows) => ok_rows(rows),
        Err(error) => fail(error),
    }
}

pub async fn schema_indexes(
    backend: &Backend,
    connection_id: &str,
    schema: &str,
    table: &str,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.indexes(schema, table).await {
        Ok(rows) => ok_rows(rows),
        Err(error) => fail(error),
    }
}

pub async fn schema_primary_keys(
    backend: &Backend,
    connection_id: &str,
    schema: &str,
    table: &str,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.primary_keys(schema, table).await {
        Ok(rows) => ok_rows(rows),
        Err(error) => fail(error),
    }
}

pub async fn schema_count(
    backend: &Backend,
    connection_id: &str,
    schema: &str,
    table: &str,
    where_clause: Option<&str>,
    join_clause: Option<&str>,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.count(schema, table, where_clause, join_clause).await {
        Ok(total) => json!({ "ok": true, "total": total }),
        Err(error) => fail(error),
    }
}

/// Parameters of a data-grid preview (`SELECT … LIMIT … OFFSET …`).
#[derive(Debug, Clone, Default)]
pub struct PreviewRequest {
    pub schema: String,
    pub table: String,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub order_by: Option<String>,
    pub order_dir: Option<String>,
    pub where_clause: Option<String>,
    pub select_fields: Option<Vec<String>>,
    pub join_clause: Option<String>,
}

pub async fn schema_preview(
    backend: &Backend,
    connection_id: &str,
    request: &PreviewRequest,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let limit = request.limit.unwrap_or(50);
    let offset = request.offset.unwrap_or(0);
    let order_dir = request
        .order_dir
        .clone()
        .unwrap_or_else(|| "ASC".to_string());
    match conn
        .preview(
            &request.schema,
            &request.table,
            limit,
            offset,
            request.order_by.as_deref(),
            &order_dir,
            request.where_clause.as_deref(),
            request.select_fields.as_deref(),
            request.join_clause.as_deref(),
        )
        .await
    {
        Ok(out) => {
            let row_count = out.rows.len() as u64;
            json!({
                "ok": true,
                "rows": out.rows,
                "fields": out.fields,
                "rowCount": row_count
            })
        }
        Err(error) => fail(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend() -> Backend {
        let path = std::env::temp_dir().join(format!("flashdb-cancel-{}.json", std::process::id()));
        Backend::new(Store::open(path).expect("test store"))
    }

    #[tokio::test]
    async fn cancel_stops_only_the_connection_it_names_and_only_once() {
        let backend = backend();
        assert!(!query_cancel(&backend, "a").await);

        let slow = with_cancellation(&backend, "a", std::future::pending());
        let cancel = async {
            assert!(!query_cancel(&backend, "b").await);
            assert!(query_cancel(&backend, "a").await);
            assert!(!query_cancel(&backend, "a").await);
        };
        let (reply, ()) = tokio::join!(slow, cancel);
        assert_eq!(reply, fail("Query canceled"));

        let done = with_cancellation(&backend, "a", async { json!(1) }).await;
        assert_eq!(done, json!(1));
        assert!(backend.cancellations.lock().await.is_empty());
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;
    use crate::core::model::driver::ConnectionConfig;
    use crate::core::model::profile::{Environment, Profile};

    /// A production profile connects read-only, and the database agrees.
    #[tokio::test]
    #[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
    async fn production_connections_refuse_writes() {
        let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
        let path = std::env::temp_dir().join(format!("flashdb-ro-{}.json", std::process::id()));
        let backend = Backend::new(Store::open(path.clone()).unwrap());
        let profile = Profile {
            config: ConnectionConfig {
                id: "ro".into(),
                driver: Driver::Postgres,
                host,
                port: 5432,
                database: "shop".into(),
                user: "postgres".into(),
                password: "test".into(),
                ..ConnectionConfig::default()
            },
            env: Environment::Prod,
            ..Profile::default()
        };
        prefs::set_connections(&backend.store, &[profile]);
        assert_eq!(connection_connect(&backend, "ro").await["ok"], true);

        let read = query_run(&backend, "ro", "SELECT 1 AS one").await;
        assert_eq!(read["ok"], true, "{read}");
        for sql in [
            "CREATE TABLE ro_probe (id int)",
            "SELECT 1; DELETE FROM users",
        ] {
            let reply = query_run(&backend, "ro", sql).await;
            assert_eq!(
                reply["error"],
                crate::core::security::read_only::REFUSED,
                "{sql}"
            );
        }
        let reply = query_transaction(&backend, "ro", &["DELETE FROM users".to_string()]).await;
        assert_eq!(reply["error"], crate::core::security::read_only::REFUSED);
        // Large objects are written by functions, which are refused too.
        let reply = query_run(&backend, "ro", "SELECT lo_create(0)").await;
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(
            reply["error"].as_str().unwrap().contains("read-only"),
            "{reply}"
        );
        let _ = std::fs::remove_file(path);
    }

    /// A script's own `BEGIN` stays open until a later run ends it.
    #[tokio::test]
    #[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
    async fn an_open_transaction_is_reported_and_protected() {
        let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
        let path = std::env::temp_dir().join(format!("flashdb-tx-{}.json", std::process::id()));
        let backend = Backend::new(Store::open(path.clone()).unwrap());
        let profile = Profile {
            config: ConnectionConfig {
                id: "tx".into(),
                driver: Driver::Postgres,
                host,
                port: 5432,
                database: "shop".into(),
                user: "postgres".into(),
                password: "test".into(),
                ..ConnectionConfig::default()
            },
            ..Profile::default()
        };
        prefs::set_connections(&backend.store, &[profile]);
        assert_eq!(connection_connect(&backend, "tx").await["ok"], true);

        let begun = query_run(&backend, "tx", "BEGIN").await;
        assert_eq!(begun["inTransaction"], true, "{begun}");
        // A form's own batch would commit what the user has not.
        let batch = query_transaction(&backend, "tx", &["SELECT 1".to_string()]).await;
        assert_eq!(
            batch["error"],
            crate::core::engine::drivers::OPEN_TRANSACTION
        );
        let ended = query_run(&backend, "tx", "ROLLBACK").await;
        assert_eq!(ended["inTransaction"], false, "{ended}");
        let _ = std::fs::remove_file(path);
    }

    /// Every statement answers, and a long read arrives a page at a time.
    #[tokio::test]
    #[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
    async fn a_script_keeps_every_result_and_pages_long_reads() {
        let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
        let path = std::env::temp_dir().join(format!("flashdb-page-{}.json", std::process::id()));
        let backend = Backend::new(Store::open(path.clone()).unwrap());
        let profile = Profile {
            config: ConnectionConfig {
                id: "page".into(),
                driver: Driver::Postgres,
                host,
                port: 5432,
                database: "shop".into(),
                user: "postgres".into(),
                password: "test".into(),
                ..ConnectionConfig::default()
            },
            ..Profile::default()
        };
        prefs::set_connections(&backend.store, &[profile]);
        assert_eq!(connection_connect(&backend, "page").await["ok"], true);

        let series = "SELECT n FROM generate_series(1, 2500) n";
        let reply = query_script(&backend, "page", &format!("SELECT 1; {series};")).await;
        let results = reply["results"].as_array().expect("results");
        assert_eq!(results.len(), 2, "{reply}");
        assert_eq!(results[0]["more"], false);
        assert_eq!(results[1]["rowCount"], 1000);
        assert_eq!(results[1]["more"], true);

        let statement = results[1]["statement"].as_str().unwrap().to_string();
        let last = query_page(&backend, "page", &statement, 2000).await;
        assert_eq!(last["rowCount"], 500, "{last}");
        assert_eq!(last["more"], false);
        let _ = std::fs::remove_file(path);
    }

    /// The preview shows old and new values, and nothing is written.
    #[tokio::test]
    async fn a_dry_run_previews_and_writes_nothing() {
        let directory = std::env::temp_dir().join(format!("flashdb-dry-{}", std::process::id()));
        let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
        let profile = Profile {
            config: ConnectionConfig {
                id: "dry".into(),
                driver: Driver::DuckDb,
                database: ":memory:".into(),
                ..ConnectionConfig::default()
            },
            ..Profile::default()
        };
        prefs::set_connections(&backend.store, &[profile]);
        let opened = connection_connect(&backend, "dry").await;
        assert_eq!(opened["ok"], true, "{opened}");
        for sql in [
            "CREATE TABLE posts (id INTEGER, publish BOOLEAN)",
            "INSERT INTO posts VALUES (1, false), (2, true)",
        ] {
            assert_eq!(query_run(&backend, "dry", sql).await["ok"], true);
        }

        let reply = query_dry_run(&backend, "dry", "UPDATE posts SET publish = true").await;
        assert_eq!(reply["affected"], 2, "{reply}");
        assert_eq!(reply["rows"][0]["publish"], "false → true");
        let after = query_run(&backend, "dry", "SELECT publish FROM posts ORDER BY id").await;
        assert_eq!(after["rows"][0]["publish"], false, "{after}");
        let _ = std::fs::remove_dir_all(directory);
    }

    /// MySQL rolls back InnoDB only: any other table is never touched.
    #[tokio::test]
    #[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
    async fn a_mysql_dry_run_leaves_every_table_as_it_was() {
        let host = std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL");
        let path = std::env::temp_dir().join(format!("flashdb-drym-{}.json", std::process::id()));
        let backend = Backend::new(Store::open(path.clone()).unwrap());
        let profile = Profile {
            config: ConnectionConfig {
                id: "my".into(),
                driver: Driver::MySql,
                host,
                port: 3306,
                database: "shop".into(),
                user: "flash".into(),
                password: "test".into(),
                ..ConnectionConfig::default()
            },
            ..Profile::default()
        };
        prefs::set_connections(&backend.store, &[profile]);
        assert_eq!(connection_connect(&backend, "my").await["ok"], true);

        for (engine, affected) in [("InnoDB", json!(1)), ("MyISAM", Value::Null)] {
            for sql in [
                "DROP TABLE IF EXISTS dry_run",
                &format!("CREATE TABLE dry_run (id INT, n INT) ENGINE={engine}"),
                "INSERT INTO dry_run VALUES (1, 1)",
            ] {
                let reply = query_run(&backend, "my", sql).await;
                assert_eq!(reply["ok"], true, "{reply}");
            }
            let reply = query_dry_run(&backend, "my", "UPDATE dry_run SET n = 2").await;
            assert_eq!(reply["affected"], affected, "{reply}");
            assert_eq!(reply["rows"][0]["n"], "1 → 2", "{reply}");
            let after = query_run(&backend, "my", "SELECT n FROM dry_run").await;
            assert_eq!(after["rows"][0]["n"].to_string().trim_matches('"'), "1");
        }
        query_run(&backend, "my", "DROP TABLE dry_run").await;
        let _ = std::fs::remove_file(path);
    }
}

/// Ways found to write through a read-only connection, or to run what only
/// looked commented out or only explained.
#[cfg(test)]
mod attack_tests {
    use super::*;
    use crate::core::model::driver::ConnectionConfig;
    use crate::core::model::profile::{Environment, Profile};
    use crate::core::security::read_only::REFUSED;

    async fn connect(tag: &str, driver: Driver, env: Environment) -> Backend {
        let (variable, port, user, database) = match driver {
            Driver::Postgres => ("FLASHDB_TEST_PG", 5432, "postgres", "shop"),
            Driver::MySql => ("FLASHDB_TEST_MYSQL", 3306, "flash", "shop"),
            _ => ("", 0, "", ":memory:"),
        };
        let path =
            std::env::temp_dir().join(format!("flashdb-atk-{tag}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let backend = Backend::new(Store::open(path).unwrap());
        let profile = Profile {
            config: ConnectionConfig {
                id: "a".into(),
                driver,
                host: std::env::var(variable).unwrap_or_default(),
                port,
                user: user.into(),
                password: "test".into(),
                database: database.into(),
                ..ConnectionConfig::default()
            },
            env,
            ..Profile::default()
        };
        prefs::set_connections(&backend.store, &[profile]);
        let reply = connection_connect(&backend, "a").await;
        assert_eq!(reply["ok"], true, "{reply}");
        backend
    }

    async fn run(backend: &Backend, sql: &str) -> Value {
        let reply = query_run(backend, "a", sql).await;
        assert_eq!(reply["ok"], true, "{sql}: {reply}");
        reply
    }

    async fn count(backend: &Backend, table: &str) -> String {
        let reply = run(backend, &format!("SELECT count(*) AS c FROM {table}")).await;
        reply["rows"][0]["c"]
            .to_string()
            .trim_matches('"')
            .to_string()
    }

    #[tokio::test]
    async fn explain_runs_nothing_behind_it() {
        let backend = connect("duck", Driver::DuckDb, Environment::Dev).await;
        run(&backend, "CREATE TABLE t (n INTEGER)").await;
        run(&backend, "INSERT INTO t VALUES (1)").await;
        let reply = query_explain(&backend, "a", "SELECT 1; DELETE FROM t").await;
        assert_eq!(reply["error"], crate::core::engine::drivers::EXPLAIN_ONE);
        run(&backend, "SELECT 1 /* /* */ ; DELETE FROM t; */").await;
        assert_eq!(count(&backend, "t").await, "1");
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
    async fn postgres_production_cannot_be_talked_into_writing() {
        let admin = connect("pg-admin", Driver::Postgres, Environment::Dev).await;
        run(&admin, "DROP TABLE IF EXISTS atk").await;
        run(&admin, "CREATE TABLE atk (n int)").await;
        run(
            &admin,
            "CREATE OR REPLACE FUNCTION atk_unlock() RETURNS text LANGUAGE sql AS \
             $$ SELECT set_config('default_transaction_read_only', 'off', false) $$",
        )
        .await;
        run(
            &admin,
            "CREATE OR REPLACE FUNCTION atk_write() RETURNS void LANGUAGE sql AS \
             $$ INSERT INTO atk VALUES (1) $$",
        )
        .await;
        let prod = connect("pg-prod", Driver::Postgres, Environment::Prod).await;

        for sql in [
            r#"SELECT "set_config"('default_transaction_read_only', 'off', false)"#,
            "SELECT $q$'$q$, set_config('default_transaction_read_only','off',false), '1'",
            "SELECT 1 /* /* */ ' */ , set_config('default_transaction_read_only','off',false) --'",
            "SELECT lo_from_bytea(0, 'x')",
            "SELECT pg_terminate_backend(-1)",
        ] {
            let reply = query_run(&prod, "a", sql).await;
            assert_eq!(reply["error"], REFUSED, "{sql}");
        }
        // Past the name check, the session still gives nothing away.
        run(&prod, "SELECT atk_unlock()").await;
        for sql in ["SELECT atk_write()", "BEGIN; SELECT atk_write()"] {
            let reply = query_script(&prod, "a", sql).await;
            assert_eq!(reply["ok"], false, "{sql}: {reply}");
            assert_eq!(reply["inTransaction"], false, "{reply}");
        }
        for sql in [
            "COMMIT; CREATE TABLE atk_made (n int)",
            "SELECT 1; COMMIT; CREATE TABLE atk_made (n int)",
            "END; CREATE TABLE atk_made (n int)",
        ] {
            let reply = query_read_only(&prod, "a", sql).await;
            assert_eq!(reply["error"], REFUSED, "{sql}");
            let reply = query_once_read_only(&admin, "a", sql).await;
            assert_eq!(reply["error"], REFUSED, "{sql}");
        }
        assert_eq!(count(&admin, "atk").await, "0");

        // The real error, not "current transaction is aborted".
        run(&admin, "BEGIN").await;
        let reply = query_run(&admin, "a", "SELECT nope FROM atk").await;
        assert!(reply["error"].as_str().unwrap().contains("nope"), "{reply}");
        run(&admin, "ROLLBACK").await;

        run(&admin, "DROP FUNCTION atk_unlock(), atk_write()").await;
        run(&admin, "DROP TABLE atk").await;
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
    async fn a_preview_sees_what_the_tab_sees_and_keeps_what_it_cannot_undo() {
        let backend = connect("pg-preview", Driver::Postgres, Environment::Dev).await;
        run(&backend, "DROP SCHEMA IF EXISTS atk_side CASCADE").await;
        run(&backend, "DROP TABLE IF EXISTS atk_view").await;
        run(&backend, "CREATE TABLE atk_view (n int)").await;
        run(&backend, "CREATE SCHEMA atk_side").await;
        run(&backend, "CREATE TABLE atk_side.atk_view (n int)").await;
        run(&backend, "INSERT INTO atk_side.atk_view VALUES (1), (2)").await;
        run(&backend, "SET search_path = atk_side").await;

        let reply = query_dry_run(&backend, "a", "UPDATE atk_view SET n = 9").await;
        assert_eq!(reply["affected"], 2, "{reply}");

        let reply = query_dry_run(
            &backend,
            "a",
            "DELETE FROM atk_view WHERE pg_terminate_backend(-1)",
        )
        .await;
        assert_eq!(reply["skipped"], true, "{reply}");

        run(&backend, "RESET search_path").await;
        run(&backend, "DROP SCHEMA atk_side CASCADE").await;
        run(&backend, "DROP TABLE atk_view").await;
    }

    #[tokio::test]
    #[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
    async fn mysql_production_cannot_be_talked_into_writing() {
        let admin = connect("my-admin", Driver::MySql, Environment::Dev).await;
        run(&admin, "DROP TABLE IF EXISTS atk").await;
        run(&admin, "CREATE TABLE atk (n int)").await;
        run(&admin, "INSERT INTO atk VALUES (100)").await;
        // What is commented out stays so.
        run(&admin, "SELECT 1 # ; DELETE FROM atk").await;
        assert_eq!(count(&admin, "atk").await, "1");

        let prod = connect("my-prod", Driver::MySql, Environment::Prod).await;
        for sql in [
            "SELECT 1--1; SET SESSION TRANSACTION READ WRITE",
            "SELECT 1--1; INSERT INTO atk VALUES (1)",
            "/*! SET SESSION TRANSACTION READ WRITE */",
            "/*! INSERT INTO atk VALUES (2) */",
            r#"SELECT "a\"", 1; SET SESSION TRANSACTION READ WRITE; SELECT """#,
        ] {
            let reply = query_run(&prod, "a", sql).await;
            assert_eq!(reply["error"], REFUSED, "{sql}");
        }
        for sql in [
            "SELECT * FROM atk",
            "SHOW TABLES",
            "DESCRIBE atk",
            "EXPLAIN SELECT * FROM atk",
            "BEGIN; SELECT 1; COMMIT",
        ] {
            run(&prod, sql).await;
        }
        let reply = query_read_only(&admin, "a", "SELECT count(*) AS c FROM atk").await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(count(&admin, "atk").await, "1");
        run(&admin, "DROP TABLE atk").await;
    }
}
