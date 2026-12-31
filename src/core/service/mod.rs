//! The calls the views make, answering in one JSON shape: the shared state and
//! connecting and disconnecting.

#[cfg(test)]
mod attack_tests;
pub mod backup;
#[cfg(test)]
mod backup_tests;
mod cancel;
pub mod debugger;
#[cfg(test)]
mod debugger_tests;
mod documents;
mod export;
#[cfg(test)]
mod perf_tests;
mod query;
#[cfg(test)]
mod read_only_tests;
mod redis_ops;
mod schema;
#[cfg(test)]
mod session_tests;

pub use cancel::*;
pub use documents::*;
pub use export::*;
pub use query::*;
pub use redis_ops::*;
pub use schema::*;

use crate::core::engine::drivers::Conn;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::query::QueryOutput;
use crate::core::storage::prefs;
use crate::core::storage::store::Store;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Instant;
use tokio::sync::{Mutex, oneshot};

/// Process-wide state: the persistent store plus one live session per profile.
pub struct Backend {
    pub store: Store,
    conns: Mutex<HashMap<String, Arc<Conn>>>,
    /// Cancel senders of the runs that can be stopped, by run key: (generation, sender).
    cancellations: Mutex<HashMap<String, (u64, oneshot::Sender<()>)>>,
    cancel_seq: AtomicU64,
    /// The database a connection was switched to on its server, by connection id.
    /// The profile keeps the database it was saved with.
    picked_databases: Mutex<HashMap<String, String>>,
    /// The PL/pgSQL debugging runs in progress, by id.
    debuggers: Mutex<HashMap<u64, Arc<debugger::Debugger>>>,
    debugger_seq: AtomicU64,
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

const NO_CONNECTION: &str = "No active connection. Connect first.";
/// Keeps a query tab's session apart from its connection's id.
const SESSION_SEP: char = '\u{1f}';
/// How often a dropped connection is reopened before it is given up.
const RECONNECT_TRIES: u32 = 3;
const RECONNECT_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// The session one query tab of a PostgreSQL or MySQL connection runs on, so
/// a slow statement in one tab does not hold the others, and a `BEGIN` in one
/// tab does not take the others into its transaction.
pub fn tab_session(connection_id: &str, tab_id: u64) -> String {
    format!("{connection_id}{SESSION_SEP}tab{tab_id}")
}

/// The connection a session belongs to: the id itself for the shared session.
pub fn connection_of(session: &str) -> &str {
    session.split(SESSION_SEP).next().unwrap_or(session)
}

async fn active_connection(backend: &Backend, connection_id: &str) -> Result<Arc<Conn>, Value> {
    if let Some(conn) = backend.conns.lock().await.get(connection_id).cloned() {
        return Ok(conn);
    }
    if connection_of(connection_id) == connection_id {
        return Err(fail(NO_CONNECTION));
    }
    open_tab_session(backend, connection_id).await.map_err(fail)
}

/// Opens the session of a query tab, the first time the tab runs a statement.
async fn open_tab_session(backend: &Backend, session: &str) -> Result<Arc<Conn>, String> {
    let base = connection_of(session);
    if !backend.conns.lock().await.contains_key(base) {
        return Err(NO_CONNECTION.to_string());
    }
    let conn = Arc::new(open_session(backend, base).await?);
    let mut conns = backend.conns.lock().await;
    // Another statement of the same tab may have opened it meanwhile.
    Ok(conns.entry(session.to_string()).or_insert(conn).clone())
}

/// Closes the session of a query tab that was closed.
pub async fn tab_session_close(backend: &Backend, session: &str) -> bool {
    let removed = backend.conns.lock().await.remove(session);
    drop(removed);
    true
}

/// Opens a session for a stored profile, read-only when the profile is.
async fn open_session(backend: &Backend, id: &str) -> Result<Conn, String> {
    let config = effective_config(backend, id)
        .await
        .ok_or("Connection profile not found")?;
    let mut conn = Conn::open(&config).await?;
    let read_only = prefs::connections(&backend.store)
        .iter()
        .any(|profile| profile.config.id == id && profile.is_read_only());
    if read_only {
        conn.make_read_only().await?;
    }
    Ok(conn)
}

fn stored_config(backend: &Backend, id: &str) -> Option<ConnectionConfig> {
    let id = connection_of(id);
    prefs::connections(&backend.store)
        .into_iter()
        .map(|profile| profile.config)
        .find(|config| config.id == id)
}

/// The config a connection uses now: the saved profile, pointed at the
/// database the user switched to. Every session of the profile is opened from it.
async fn effective_config(backend: &Backend, id: &str) -> Option<ConnectionConfig> {
    let mut config = stored_config(backend, id)?;
    if let Some(database) = backend.picked_databases.lock().await.get(connection_of(id)) {
        config.database = database.clone();
    }
    Some(config)
}

/// Opens a session for a stored profile and makes it the active connection.
pub async fn connection_connect(backend: &Backend, id: &str) -> Value {
    let conn = match open_session(backend, id).await {
        Ok(conn) => conn,
        Err(error) => return fail(error),
    };
    let asked = Instant::now();
    let version = match conn.server_version().await {
        Ok(version) => version,
        Err(error) => return fail(error),
    };
    let latency = asked.elapsed().as_millis() as u64;

    {
        // The sessions of the query tabs belonged to the session replaced.
        let mut connections = backend.conns.lock().await;
        connections.retain(|key, _| connection_of(key) != id);
        connections.insert(id.to_string(), Arc::new(conn));
    }
    if let Err(error) = backend.store.set("activeConnectionId", json!(id)) {
        return fail(error);
    }
    json!({ "ok": true, "latencyMs": latency, "serverVersion": version })
}

pub async fn connection_disconnect(backend: &Backend, id: &str) -> bool {
    backend.picked_databases.lock().await.remove(id);
    let removed = drop_sessions(backend, id).await;
    drop(removed);
    if backend.store.get("activeConnectionId").as_str() == Some(id) {
        return backend.store.set("activeConnectionId", Value::Null).is_ok();
    }
    true
}

/// Takes out the shared session of a connection and every tab's session.
async fn drop_sessions(backend: &Backend, id: &str) -> Vec<Arc<Conn>> {
    let mut conns = backend.conns.lock().await;
    let keys: Vec<String> = conns
        .keys()
        .filter(|key| connection_of(key) == id)
        .cloned()
        .collect();
    keys.iter().filter_map(|key| conns.remove(key)).collect()
}

/// The databases the server of a connection holds, and the one it uses now.
pub async fn connection_databases(backend: &Backend, id: &str) -> Value {
    let conn = match active_connection(backend, id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let databases = match conn.databases().await {
        Ok(databases) => databases,
        Err(error) => return fail(error),
    };
    let current = current_database(backend, id).await;
    json!({ "ok": true, "databases": databases, "current": current })
}

/// Points a connection at another database on the same server. The session
/// of every tab of that connection is replaced, and the profile is unchanged.
pub async fn connection_switch_database(backend: &Backend, id: &str, database: &str) -> Value {
    let database = database.trim();
    if database.is_empty() {
        return fail("Pick a database to switch to");
    }
    let before = backend
        .picked_databases
        .lock()
        .await
        .insert(id.to_string(), database.to_string());
    let conn = match open_session(backend, id).await {
        Ok(conn) => conn,
        Err(error) => {
            let mut picked = backend.picked_databases.lock().await;
            match before {
                Some(previous) => picked.insert(id.to_string(), previous),
                None => picked.remove(id),
            };
            return fail(error);
        }
    };
    {
        let mut connections = backend.conns.lock().await;
        connections.retain(|key, _| connection_of(key) != id);
        connections.insert(id.to_string(), Arc::new(conn));
    }
    json!({ "ok": true, "current": database })
}

/// The database a connection uses now: the one it was switched to, or the saved one.
async fn current_database(backend: &Backend, id: &str) -> Option<String> {
    if let Some(database) = backend.picked_databases.lock().await.get(id) {
        return Some(database.clone());
    }
    stored_config(backend, id).map(|config| config.database)
}

/// Checks that a connection still answers: its tabs' sessions first, then
/// the shared one. One that does not is reopened a few times, and reported
/// as lost when it cannot be. A connection the backend no longer holds is
/// reported lost too, so the app does not keep showing it as open.
pub async fn connection_keepalive(backend: &Backend, id: &str) -> Value {
    let sessions: Vec<(String, Arc<Conn>)> = backend
        .conns
        .lock()
        .await
        .iter()
        .filter(|(key, _)| connection_of(key) == id)
        .map(|(key, conn)| (key.clone(), conn.clone()))
        .collect();
    if sessions.is_empty() {
        return json!({ "ok": true, "alive": false, "reopened": false });
    }
    let mut shared_alive = true;
    for (key, conn) in sessions {
        if conn.probe().await.is_err() {
            backend.conns.lock().await.remove(&key);
            shared_alive &= key != id;
        }
    }
    if shared_alive {
        return json!({ "ok": true, "alive": true, "reopened": false });
    }
    drop(drop_sessions(backend, id).await);
    for attempt in 0..RECONNECT_TRIES {
        if attempt > 0 {
            tokio::time::sleep(RECONNECT_EVERY).await;
        }
        if let Ok(conn) = open_session(backend, id).await {
            backend
                .conns
                .lock()
                .await
                .insert(id.to_string(), Arc::new(conn));
            return json!({ "ok": true, "alive": true, "reopened": true });
        }
    }
    json!({ "ok": true, "alive": false, "reopened": false })
}

impl Backend {
    pub fn new(store: Store) -> Backend {
        Backend {
            store,
            conns: Mutex::new(HashMap::new()),
            cancellations: Mutex::default(),
            cancel_seq: AtomicU64::new(0),
            picked_databases: Mutex::default(),
            debuggers: Mutex::default(),
            debugger_seq: AtomicU64::new(0),
        }
    }
}
