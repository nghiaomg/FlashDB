//! The calls the views make, answering in one JSON shape: the shared state and
//! connecting and disconnecting.

#[cfg(test)]
mod attack_tests;
mod cancel;
mod documents;
mod export;
mod query;
#[cfg(test)]
mod read_only_tests;
mod schema;

pub use cancel::*;
pub use documents::*;
pub use export::*;
pub use query::*;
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
