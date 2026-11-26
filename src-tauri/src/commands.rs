use crate::db::{ConnectionConfig, QueryOutput};
use crate::drivers::Conn;
use crate::AppState;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Manager, State};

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

async fn active_connection(state: &AppState, connection_id: &str) -> Result<Arc<Conn>, Value> {
    state
        .conns
        .lock()
        .await
        .get(connection_id)
        .cloned()
        .ok_or_else(|| fail("No active connection. Connect first."))
}

fn main_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.get_webview_window("main")
}

#[tauri::command]
pub fn store_get(state: State<'_, AppState>, key: String) -> Value {
    state.store.get(&key)
}

#[tauri::command]
pub fn store_set(state: State<'_, AppState>, key: String, value: Value) -> bool {
    state.store.set(&key, value);
    true
}

#[tauri::command]
pub fn store_delete(state: State<'_, AppState>, key: String) -> bool {
    state.store.delete(&key);
    true
}

#[tauri::command]
pub async fn connection_test(config: ConnectionConfig) -> Value {
    match Conn::open(&config).await {
        Ok(conn) => match conn.server_version().await {
            Ok(version) => json!({ "ok": true, "serverVersion": version }),
            Err(error) => fail(error),
        },
        Err(error) => fail(error),
    }
}

#[tauri::command]
pub async fn connection_connect(
    state: State<'_, AppState>,
    id: String,
) -> Result<Value, String> {
    let connections = state.store.get("connections");
    let config = connections
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["id"].as_str() == Some(id.as_str()))
        })
        .and_then(|item| serde_json::from_value::<ConnectionConfig>(item.clone()).ok());
    let Some(config) = config else {
        return Ok(fail("Connection profile not found"));
    };

    let conn = match Conn::open(&config).await {
        Ok(conn) => conn,
        Err(error) => return Ok(fail(error)),
    };
    let version = match conn.server_version().await {
        Ok(version) => version,
        Err(error) => return Ok(fail(error)),
    };

    {
        let mut connections = state.conns.lock().await;
        let old = connections.insert(id.clone(), Arc::new(conn));
        drop(old);
    }
    state.store.set("activeConnectionId", json!(id.clone()));
    Ok(json!({ "ok": true, "serverVersion": version }))
}

#[tauri::command]
pub async fn connection_disconnect(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let removed = state.conns.lock().await.remove(&id);
    drop(removed);
    if state.store.get("activeConnectionId").as_str() == Some(id.as_str()) {
        state.store.set("activeConnectionId", Value::Null);
    }
    Ok(true)
}

#[tauri::command]
pub fn connection_list(state: State<'_, AppState>) -> Value {
    let connections = state.store.get("connections");
    if connections.is_array() {
        connections
    } else {
        Value::Array(Vec::new())
    }
}

#[tauri::command]
pub fn connection_active(state: State<'_, AppState>) -> Value {
    state.store.get("activeConnectionId")
}

#[tauri::command]
pub async fn query_run(
    state: State<'_, AppState>,
    connection_id: String,
    sql: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    let start = Instant::now();
    match conn.run_query(&sql).await {
        Ok(out) => Ok(ok_query(out, start.elapsed().as_millis())),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn query_explain(
    state: State<'_, AppState>,
    connection_id: String,
    sql: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.explain(&sql).await {
        Ok(plan) => Ok(json!({ "ok": true, "plan": plan })),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn query_run_batch(
    state: State<'_, AppState>,
    connection_id: String,
    statements: Vec<String>,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    let mut results = Vec::new();
    for statement in statements {
        match conn.run_query(&statement).await {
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
                return Ok(json!({ "ok": false, "results": results, "error": error }));
            }
        }
    }
    Ok(json!({ "ok": true, "results": results }))
}

#[tauri::command]
pub async fn query_transaction(
    state: State<'_, AppState>,
    connection_id: String,
    statements: Vec<String>,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.transaction(&statements).await {
        Ok(affected_counts) => Ok(json!({ "ok": true, "affectedCounts": affected_counts })),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub fn query_cancel(_connection_id: Option<String>) -> bool {
    true
}

#[tauri::command]
pub async fn schema_databases(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.databases().await {
        Ok(rows) => Ok(json!({ "ok": true, "rows": rows })),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn schema_schemas(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.schemas().await {
        Ok(rows) => Ok(json!({ "ok": true, "rows": rows })),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn schema_tables(
    state: State<'_, AppState>,
    connection_id: String,
    schema: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.tables(&schema).await {
        Ok(rows) => Ok(ok_rows(rows)),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn schema_columns(
    state: State<'_, AppState>,
    connection_id: String,
    schema: String,
    table: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.columns(&schema, &table).await {
        Ok(rows) => Ok(ok_rows(rows)),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn schema_indexes(
    state: State<'_, AppState>,
    connection_id: String,
    schema: String,
    table: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.indexes(&schema, &table).await {
        Ok(rows) => Ok(ok_rows(rows)),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn schema_primary_keys(
    state: State<'_, AppState>,
    connection_id: String,
    schema: String,
    table: String,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn.primary_keys(&schema, &table).await {
        Ok(rows) => Ok(ok_rows(rows)),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn schema_count(
    state: State<'_, AppState>,
    connection_id: String,
    schema: String,
    table: String,
    where_clause: Option<String>,
    join_clause: Option<String>,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    match conn
        .count(
            &schema,
            &table,
            where_clause.as_deref(),
            join_clause.as_deref(),
        )
        .await
    {
        Ok(total) => Ok(json!({ "ok": true, "total": total })),
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn schema_preview(
    state: State<'_, AppState>,
    connection_id: String,
    schema: String,
    table: String,
    limit: Option<i64>,
    offset: Option<i64>,
    order_by: Option<String>,
    order_dir: Option<String>,
    where_clause: Option<String>,
    select_fields: Option<Vec<String>>,
    join_clause: Option<String>,
) -> Result<Value, String> {
    let conn = match active_connection(&state, &connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Ok(error),
    };
    let limit = limit.unwrap_or(50);
    let offset = offset.unwrap_or(0);
    let order_dir = order_dir.unwrap_or_else(|| "ASC".to_string());
    match conn
        .preview(
            &schema,
            &table,
            limit,
            offset,
            order_by.as_deref(),
            &order_dir,
            where_clause.as_deref(),
            select_fields.as_deref(),
            join_clause.as_deref(),
        )
        .await
    {
        Ok(out) => {
            let row_count = out.rows.len() as u64;
            Ok(json!({
                "ok": true,
                "rows": out.rows,
                "fields": out.fields,
                "rowCount": row_count
            }))
        }
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub fn save_text_file(app: AppHandle, file_name: String, content: String) -> Value {
    use tauri_plugin_dialog::DialogExt;
    let chosen = app
        .dialog()
        .file()
        .set_file_name(&file_name)
        .blocking_save_file();
    match chosen {
        None => json!({ "ok": false, "canceled": true }),
        Some(path) => match path.into_path() {
            Ok(path) => match std::fs::write(&path, content) {
                Ok(_) => json!({ "ok": true, "path": path.to_string_lossy() }),
                Err(error) => fail(error.to_string()),
            },
            Err(error) => fail(error.to_string()),
        },
    }
}

#[tauri::command]
pub fn window_minimize(app: AppHandle) -> bool {
    main_window(&app)
        .map(|window| window.minimize().is_ok())
        .unwrap_or(false)
}

#[tauri::command]
pub fn window_maximize(app: AppHandle) -> bool {
    if let Some(window) = main_window(&app) {
        if window.is_maximized().unwrap_or(false) {
            let _ = window.unmaximize();
        } else {
            let _ = window.maximize();
        }
        return window.is_maximized().unwrap_or(false);
    }
    false
}

#[tauri::command]
pub fn window_close(app: AppHandle) -> bool {
    main_window(&app)
        .map(|window| window.close().is_ok())
        .unwrap_or(false)
}

#[tauri::command]
pub fn window_is_maximized(app: AppHandle) -> bool {
    main_window(&app)
        .and_then(|window| window.is_maximized().ok())
        .unwrap_or(false)
}

#[tauri::command]
pub fn window_show(app: AppHandle) -> bool {
    main_window(&app)
        .map(|window| {
            let _ = window.show();
            let _ = window.set_focus();
            true
        })
        .unwrap_or(false)
}

#[tauri::command]
pub fn window_set_background(app: AppHandle, color: String) -> bool {
    let Some(hex) = color.trim().strip_prefix('#') else {
        return false;
    };
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    let parse = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
    let (Some(red), Some(green), Some(blue)) = (parse(0), parse(2), parse(4)) else {
        return false;
    };
    if let Some(window) = main_window(&app) {
        let _ = window.set_background_color(Some(tauri::window::Color(red, green, blue, 255)));
    }
    true
}

#[tauri::command]
pub fn window_get_initial_theme(state: State<'_, AppState>) -> String {
    state
        .store
        .get("preferences.theme")
        .as_str()
        .unwrap_or("light")
        .to_string()
}
