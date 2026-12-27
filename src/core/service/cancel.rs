//! Stopping a query that is running.

use super::query::{query_explain, query_read_only, query_run, query_script, record_reply};
use super::{Backend, fail};
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio::sync::oneshot;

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
pub(super) async fn with_cancellation(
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

/// [`query_read_only`] that [`query_cancel`] can stop, for a script nobody
/// has reviewed. It is noted in the activity log like any other run.
pub async fn read_only_cancellable(
    backend: &Backend,
    key: &str,
    connection_id: &str,
    sql: &str,
) -> Value {
    let start = Instant::now();
    let work = query_read_only(backend, connection_id, sql);
    let reply = with_cancellation(backend, key, work).await;
    record_reply(backend, connection_id, sql, start, &reply);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::storage::store::Store;
    use serde_json::json;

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
