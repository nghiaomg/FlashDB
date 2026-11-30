use crate::db::{ConnectionConfig, QueryOutput};
use crate::drivers::Conn;
use crate::native_ops::{self, CliResult, NativeCliRequest, ScheduledTask};
use crate::AppState;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Manager, State};
use tokio::sync::oneshot;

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

/// Only these top-level persisted keys may be read, written or deleted from the renderer.
const ALLOWED_STORE_KEYS: [&str; 4] = [
    "connections",
    "activeConnectionId",
    "snippets",
    "preferences",
];

fn is_allowed_store_key(key: &str) -> bool {
    let root = key.split('.').next().unwrap_or_default();
    !root.is_empty() && ALLOWED_STORE_KEYS.contains(&root)
}

/// Passwords are never sent to the renderer; the wire shape stays identical with an empty value.
fn redact_connections(connections: &Value) -> Value {
    let Some(items) = connections.as_array() else {
        return Value::Array(Vec::new());
    };
    Value::Array(
        items
            .iter()
            .map(|item| {
                let mut item = item.clone();
                if let Some(map) = item.as_object_mut() {
                    map.insert("password".to_string(), Value::String(String::new()));
                }
                item
            })
            .collect(),
    )
}

/// An edited profile carries a redacted password; restore the stored one for the same id.
fn preserve_connection_passwords(incoming: &Value, stored: &Value) -> Value {
    let (Some(items), Some(existing)) = (incoming.as_array(), stored.as_array()) else {
        return incoming.clone();
    };
    Value::Array(
        items
            .iter()
            .map(|item| {
                let mut item = item.clone();
                let Some(map) = item.as_object_mut() else {
                    return item;
                };
                let id = map.get("id").and_then(Value::as_str);
                let blank = map
                    .get("password")
                    .and_then(Value::as_str)
                    .map_or(true, str::is_empty);
                if let (Some(id), true) = (id, blank) {
                    let previous = existing
                        .iter()
                        .find(|old| old["id"].as_str() == Some(id))
                        .and_then(|old| old["password"].as_str())
                        .filter(|password| !password.is_empty());
                    if let Some(password) = previous {
                        map.insert("password".to_string(), Value::String(password.to_string()));
                    }
                }
                item
            })
            .collect(),
    )
}

fn stored_password(state: &AppState, id: &str) -> Option<String> {
    state
        .store
        .get("connections")
        .as_array()?
        .iter()
        .find(|item| item["id"].as_str() == Some(id))?["password"]
        .as_str()
        .filter(|password| !password.is_empty())
        .map(str::to_string)
}

fn store_get_from_state(state: &AppState, key: &str) -> Value {
    if !is_allowed_store_key(key) {
        return Value::Null;
    }
    let value = state.store.get(key);
    if key == "connections" {
        redact_connections(&value)
    } else {
        value
    }
}

fn store_set_on_state(state: &AppState, key: &str, value: Value) -> Result<(), String> {
    if !is_allowed_store_key(key) {
        return Err(format!("store key is not allowed: {key}"));
    }
    let value = if key == "connections" {
        preserve_connection_passwords(&value, &state.store.get("connections"))
    } else {
        value
    };
    state.store.set(key, value)
}

fn store_delete_from_state(state: &AppState, key: &str) -> Result<(), String> {
    if !is_allowed_store_key(key) {
        return Err(format!("store key is not allowed: {key}"));
    }
    state.store.delete(key)
}

fn connection_list_from_state(state: &AppState) -> Value {
    redact_connections(&state.store.get("connections"))
}

#[tauri::command]
pub fn store_get(state: State<'_, AppState>, key: String) -> Value {
    store_get_from_state(&state, &key)
}

#[tauri::command]
pub fn store_set(state: State<'_, AppState>, key: String, value: Value) -> Result<bool, String> {
    store_set_on_state(&state, &key, value)?;
    Ok(true)
}

#[tauri::command]
pub fn store_delete(state: State<'_, AppState>, key: String) -> Result<bool, String> {
    store_delete_from_state(&state, &key)?;
    Ok(true)
}

#[tauri::command]
pub async fn connection_test(
    state: State<'_, AppState>,
    mut config: ConnectionConfig,
) -> Result<Value, Value> {
    // Editing an existing profile sends a redacted password; use the persisted one for the test.
    if config.password.is_empty() && !config.id.is_empty() {
        if let Some(password) = stored_password(&state, &config.id) {
            config.password = password;
        }
    }
    match Conn::open(&config).await {
        Ok(conn) => match conn.server_version().await {
            Ok(version) => Ok(json!({ "ok": true, "serverVersion": version })),
            Err(error) => Ok(fail(error)),
        },
        Err(error) => Ok(fail(error)),
    }
}

#[tauri::command]
pub async fn connection_connect(state: State<'_, AppState>, id: String) -> Result<Value, String> {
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
    state.store.set("activeConnectionId", json!(id.clone()))?;
    Ok(json!({ "ok": true, "serverVersion": version }))
}

#[tauri::command]
pub async fn connection_disconnect(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    let removed = state.conns.lock().await.remove(&id);
    drop(removed);
    if state.store.get("activeConnectionId").as_str() == Some(id.as_str()) {
        state.store.set("activeConnectionId", Value::Null)?;
    }
    Ok(true)
}

#[tauri::command]
pub fn connection_list(state: State<'_, AppState>) -> Value {
    connection_list_from_state(&state)
}

#[tauri::command]
pub fn connection_active(state: State<'_, AppState>) -> Value {
    state.store.get("activeConnectionId")
}

async fn register_cancel(state: &AppState, connection_id: &str) -> (u64, oneshot::Receiver<()>) {
    let (tx, rx) = oneshot::channel();
    let token = state.cancel_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let mut map = state.cancellations.lock().await;
    if let Some((_, previous)) = map.insert(connection_id.to_string(), (token, tx)) {
        // A second query for the same connection supersedes the first one.
        let _ = previous.send(());
    }
    (token, rx)
}

async fn clear_cancel(state: &AppState, connection_id: &str, token: u64) {
    let mut map = state.cancellations.lock().await;
    if map.get(connection_id).map(|(current, _)| *current == token) == Some(true) {
        map.remove(connection_id);
    }
}

async fn query_cancel_from_state(state: &AppState, connection_id: Option<String>) -> bool {
    let Some(id) = connection_id else {
        return false;
    };
    let handle = state.cancellations.lock().await.remove(&id);
    match handle {
        Some((_, tx)) => tx.send(()).is_ok(),
        None => false,
    }
}

async fn with_cancellation<F, Fut>(
    state: &AppState,
    connection_id: &str,
    work: F,
) -> Result<Value, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Value, String>>,
{
    let (token, cancel) = register_cancel(state, connection_id).await;
    let result = tokio::select! {
        result = work() => result,
        _ = cancel => Ok(fail("Query canceled")),
    };
    clear_cancel(state, connection_id, token).await;
    result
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
    let conn_for_work = conn.clone();
    let sql_for_work = sql.clone();
    with_cancellation(&state, &connection_id, || async move {
        match conn_for_work.run_query(&sql_for_work).await {
            Ok(out) => Ok(ok_query(out, start.elapsed().as_millis())),
            Err(error) => Ok(fail(error)),
        }
    })
    .await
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
    let conn_for_work = conn.clone();
    let statements_for_work = statements.clone();
    with_cancellation(&state, &connection_id, || async move {
        let mut results = Vec::new();
        for statement in statements_for_work {
            match conn_for_work.run_query(&statement).await {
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
    })
    .await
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
pub async fn query_cancel(
    state: State<'_, AppState>,
    connection_id: Option<String>,
) -> Result<bool, String> {
    Ok(query_cancel_from_state(&state, connection_id).await)
}

#[tauri::command]
pub async fn run_native_db_cli(request: NativeCliRequest) -> Result<CliResult, String> {
    native_ops::run_native_db_cli(request).await
}

#[tauri::command]
pub async fn register_running_query(
    state: State<'_, AppState>,
    query_id: String,
    connection_id: String,
    backend_pid: Option<i32>,
) -> Result<bool, String> {
    state
        .active_queries
        .register(query_id, connection_id, backend_pid)
        .await?;
    Ok(true)
}

#[tauri::command]
pub async fn cancel_running_query(
    state: State<'_, AppState>,
    query_id: String,
) -> Result<bool, String> {
    Ok(state.active_queries.cancel(&query_id).await)
}

#[tauri::command]
pub async fn list_running_queries(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    Ok(state.active_queries.ids().await)
}

#[tauri::command]
pub fn upsert_scheduled_task(
    state: State<'_, AppState>,
    task: ScheduledTask,
) -> Result<bool, String> {
    native_ops::upsert_scheduled_task(&state.store, task)?;
    Ok(true)
}

#[tauri::command]
pub fn list_scheduled_tasks(state: State<'_, AppState>) -> Vec<ScheduledTask> {
    native_ops::list_scheduled_tasks(&state.store)
}

#[tauri::command]
pub fn list_due_scheduled_tasks(state: State<'_, AppState>, now_ms: i64) -> Vec<ScheduledTask> {
    native_ops::due_scheduled_tasks(&state.store, now_ms)
}

#[tauri::command]
pub fn mark_scheduled_task_run(
    state: State<'_, AppState>,
    id: String,
    now_ms: i64,
) -> Result<bool, String> {
    native_ops::mark_task_run(&state.store, &id, now_ms)
}

#[tauri::command]
pub fn remove_scheduled_task(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    native_ops::remove_scheduled_task(&state.store, &id)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_state(tag: &str) -> (AppState, std::path::PathBuf) {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "flashdb-m4-cmd-{}-{}-{}.json",
            tag,
            std::process::id(),
            stamp
        ));
        let _ = std::fs::remove_file(&path);
        (
            AppState {
                store: Store::open(path.clone()).unwrap(),
                conns: Default::default(),
                cancellations: Default::default(),
                cancel_seq: Default::default(),
                active_queries: Arc::new(crate::native_ops::ActiveQueryRegistry::new()),
            },
            path,
        )
    }

    fn profile(id: &str, password: &str) -> Value {
        json!({
            "id": id,
            "name": id,
            "driver": "postgres",
            "host": "localhost",
            "port": 5432,
            "database": "postgres",
            "user": "postgres",
            "password": password,
            "env": "local"
        })
    }

    #[test]
    fn unknown_store_keys_are_rejected() {
        let (state, path) = test_state("allowlist");
        assert!(store_set_on_state(&state, "secrets", json!({ "token": "leak" })).is_err());
        assert!(store_delete_from_state(&state, "secrets").is_err());
        assert_eq!(state.store.get("secrets"), Value::Null);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn allowed_keys_and_nested_preferences_remain_writable() {
        let (state, path) = test_state("allowed");
        assert!(store_set_on_state(&state, "preferences.theme", json!("dark")).is_ok());
        assert!(store_set_on_state(&state, "snippets", json!([])).is_ok());
        assert!(store_set_on_state(&state, "activeConnectionId", json!("c1")).is_ok());
        assert!(store_set_on_state(&state, "connections", json!([])).is_ok());
        assert_eq!(state.store.get("preferences.theme"), json!("dark"));
        assert!(store_delete_from_state(&state, "activeConnectionId").is_ok());
        assert_eq!(state.store.get("activeConnectionId"), Value::Null);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn connection_list_never_returns_cleartext_password() {
        let (state, path) = test_state("list");
        state
            .store
            .set("connections", json!([profile("c1", "super-secret")]))
            .unwrap();
        let listed = connection_list_from_state(&state).to_string();
        assert!(
            !listed.contains("super-secret"),
            "connection_list leaked: {listed}"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn store_get_connections_never_returns_cleartext_password() {
        let (state, path) = test_state("get");
        state
            .store
            .set("connections", json!([profile("c1", "super-secret")]))
            .unwrap();
        let fetched = store_get_from_state(&state, "connections").to_string();
        assert!(
            !fetched.contains("super-secret"),
            "store_get leaked: {fetched}"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn editing_connection_without_password_preserves_stored_password() {
        let (state, path) = test_state("preserve");
        state
            .store
            .set("connections", json!([profile("c1", "super-secret")]))
            .unwrap();
        let edited = profile("c1", "");
        assert!(store_set_on_state(&state, "connections", json!([edited])).is_ok());
        let saved = state.store.get("connections");
        assert_eq!(saved[0]["password"], json!("super-secret"));
        let listed = connection_list_from_state(&state).to_string();
        assert!(!listed.contains("super-secret"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn new_password_overrides_stored_password() {
        let (state, path) = test_state("override");
        state
            .store
            .set("connections", json!([profile("c1", "old-secret")]))
            .unwrap();
        assert!(
            store_set_on_state(&state, "connections", json!([profile("c1", "new-secret")])).is_ok()
        );
        assert_eq!(
            state.store.get("connections")[0]["password"],
            json!("new-secret")
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn malformed_or_missing_inputs_are_safe() {
        let (state, path) = test_state("edge");
        assert!(!is_allowed_store_key(""));
        assert!(!is_allowed_store_key(".connections"));
        assert!(!is_allowed_store_key("credentials.token"));
        assert!(store_set_on_state(&state, "other.foo", json!("x")).is_err());
        assert_eq!(store_get_from_state(&state, "connections"), json!([]));
        assert_eq!(
            redact_connections(&Value::Null),
            json!([]),
            "missing connection list must not expose data"
        );
        assert_eq!(
            preserve_connection_passwords(&Value::Null, &Value::Null),
            Value::Null
        );
        assert_eq!(stored_password(&state, "missing-id"), None);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn store_set_propagates_disk_errors_through_command_layer() {
        let (_state, path) = test_state("cmd-write-error");
        std::fs::write(&path, "blocker").expect("blocker fixture");
        let store = Store::open(path.join("flashdb.json")).expect("test store");
        let error_state = AppState {
            store,
            conns: Default::default(),
            cancellations: Default::default(),
            cancel_seq: Default::default(),
            active_queries: Arc::new(crate::native_ops::ActiveQueryRegistry::new()),
        };
        let result = store_set_on_state(&error_state, "preferences.theme", json!("dark"));
        assert!(
            result.is_err(),
            "store_set must not report success on I/O failure"
        );
        assert!(result
            .unwrap_err()
            .contains("failed to create store directory"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn query_cancel_reports_false_when_idle() {
        let (state, path) = test_state("cancel-idle");
        assert!(!query_cancel_from_state(&state, None).await);
        assert!(!query_cancel_from_state(&state, Some("c1".into())).await);
        assert!(!query_cancel_from_state(&state, Some("".into())).await);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn query_cancel_signals_in_flight_query_and_is_not_repeatable() {
        let (state, path) = test_state("cancel-live");
        let (token, rx) = register_cancel(&state, "c1").await;
        let task = tokio::spawn(async move {
            tokio::select! {
                _ = rx => "cancelled",
                _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => "finished",
            }
        });
        tokio::task::yield_now().await;
        assert!(query_cancel_from_state(&state, Some("c1".into())).await);
        assert_eq!(task.await.unwrap(), "cancelled");
        assert!(
            !query_cancel_from_state(&state, Some("c1".into())).await,
            "duplicate cancel"
        );
        clear_cancel(&state, "c1", token).await;
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn cancellation_registry_handles_concurrent_connections_and_stale_tokens() {
        let (state, path) = test_state("cancel-concurrent");
        let (old_token, _old_rx) = register_cancel(&state, "c1").await;
        let (_new_token, new_rx) = register_cancel(&state, "c1").await;
        let (_other_token, mut other_rx) = register_cancel(&state, "c2").await;
        clear_cancel(&state, "c1", old_token).await;
        assert!(
            query_cancel_from_state(&state, Some("c1".into())).await,
            "new handle must survive stale cleanup"
        );
        let _ = new_rx.await;
        assert!(
            matches!(
                other_rx.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ),
            "cancelling c1 must not affect c2"
        );
        assert!(query_cancel_from_state(&state, Some("c2".into())).await);
        assert!(other_rx.await.is_ok());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn with_cancellation_aborts_pending_work_and_clears_registry() {
        let (state, path) = test_state("cancel-wrapper");
        let work = || async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            Ok::<Value, String>(json!({ "ok": true }))
        };
        let (result, _cancelled) = tokio::join!(with_cancellation(&state, "c1", work), async {
            loop {
                if query_cancel_from_state(&state, Some("c1".into())).await {
                    break true;
                }
                tokio::task::yield_now().await;
            }
        });
        assert_eq!(
            result.unwrap(),
            json!({ "ok": false, "error": "Query canceled" })
        );
        assert!(state.cancellations.lock().await.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn with_cancellation_returns_work_result_when_not_cancelled() {
        let (state, path) = test_state("cancel-noop");
        let result = with_cancellation(&state, "c1", || async {
            Ok::<Value, String>(json!({ "ok": true }))
        })
        .await;
        assert_eq!(result.unwrap(), json!({ "ok": true }));
        assert!(state.cancellations.lock().await.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn stored_password_lookup_uses_exact_id() {
        let (state, path) = test_state("lookup");
        state
            .store
            .set("connections", json!([profile("c1", "stored-secret")]))
            .unwrap();
        assert_eq!(
            stored_password(&state, "c1"),
            Some("stored-secret".to_string())
        );
        assert_eq!(stored_password(&state, "c2"), None);
        let _ = std::fs::remove_file(path);
    }
}
