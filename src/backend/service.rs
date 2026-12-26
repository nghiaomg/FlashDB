//! The backend service: every operation the UI can request, as plain async
//! functions. Each returns the same JSON reply shape the former Tauri IPC
//! commands returned (`{ ok, … }`), so the UI logic that consumes those replies
//! stays unchanged.

use crate::backend::db::{ConnectionConfig, QueryOutput};
use crate::backend::drivers::Conn;
use crate::backend::store::Store;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;

/// Process-wide state: the persistent store plus one live session per profile.
pub struct Backend {
    pub store: Store,
    conns: Mutex<HashMap<String, Arc<Conn>>>,
}

impl Backend {
    pub fn new(store: Store) -> Backend {
        Backend {
            store,
            conns: Mutex::new(HashMap::new()),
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

/// The stored profile list (an empty list when none is stored yet).
pub fn connection_list(backend: &Backend) -> Value {
    let connections = backend.store.get("connections");
    if connections.is_array() {
        connections
    } else {
        Value::Array(Vec::new())
    }
}

pub fn connection_active(backend: &Backend) -> Value {
    backend.store.get("activeConnectionId")
}

pub async fn connection_test(config: ConnectionConfig) -> Value {
    match Conn::open(&config).await {
        Ok(conn) => match conn.server_version().await {
            Ok(version) => json!({ "ok": true, "serverVersion": version }),
            Err(error) => fail(error),
        },
        Err(error) => fail(error),
    }
}

/// Opens a session for a stored profile and makes it the active connection.
pub async fn connection_connect(backend: &Backend, id: &str) -> Value {
    let connections = backend.store.get("connections");
    let config = connections
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"].as_str() == Some(id)))
        .and_then(|item| serde_json::from_value::<ConnectionConfig>(item.clone()).ok());
    let Some(config) = config else {
        return fail("Connection profile not found");
    };

    let conn = match Conn::open(&config).await {
        Ok(conn) => conn,
        Err(error) => return fail(error),
    };
    let version = match conn.server_version().await {
        Ok(version) => version,
        Err(error) => return fail(error),
    };

    {
        let mut connections = backend.conns.lock().await;
        let old = connections.insert(id.to_string(), Arc::new(conn));
        drop(old);
    }
    backend.store.set("activeConnectionId", json!(id));
    json!({ "ok": true, "serverVersion": version })
}

pub async fn connection_disconnect(backend: &Backend, id: &str) -> bool {
    let removed = backend.conns.lock().await.remove(id);
    drop(removed);
    if backend.store.get("activeConnectionId").as_str() == Some(id) {
        backend.store.set("activeConnectionId", Value::Null);
    }
    true
}

pub async fn query_run(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    match conn.run_query(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    }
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

pub async fn query_run_batch(
    backend: &Backend,
    connection_id: &str,
    statements: &[String],
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let mut results = Vec::new();
    for statement in statements {
        match conn.run_query(statement).await {
            Ok(out) => {
                let row_count = if out.fields.is_empty() {
                    out.affected
                } else {
                    out.rows.len() as u64
                };
                results.push(json!({
                    "ok": true,
                    "sql": statement,
                    "rows": out.rows,
                    "fields": out.fields,
                    "rowCount": row_count
                }));
            }
            Err(error) => {
                results.push(json!({ "ok": false, "sql": statement, "error": error.clone() }));
                return json!({ "ok": false, "results": results, "error": error });
            }
        }
    }
    json!({ "ok": true, "results": results })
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
    match conn.transaction(statements).await {
        Ok(affected_counts) => json!({ "ok": true, "affectedCounts": affected_counts }),
        Err(error) => fail(error),
    }
}

pub async fn schema_databases(backend: &Backend, connection_id: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.databases().await {
        Ok(rows) => json!({ "ok": true, "rows": rows }),
        Err(error) => fail(error),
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
