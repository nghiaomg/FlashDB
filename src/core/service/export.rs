//! Writing every row of a read to a file, past what the screen has loaded.

use super::cancel::with_cancellation;
use super::query::open_read_only;
use super::{Backend, active_connection, effective_config, fail};
use crate::core::engine::drivers::Conn;
use crate::core::export::{FileFormat, RowWriter};
use crate::core::model::driver::Driver;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The session a read of a table runs on. PostgreSQL and MySQL get a read-only
/// session of their own, so an open transaction on the tab is not part of the
/// read. The other engines use the connection that is open, since DuckDB opens
/// its file only once.
async fn read_session(
    backend: &Backend,
    connection_id: &str,
    shared: Arc<Conn>,
) -> Result<Arc<Conn>, String> {
    let own =
        matches!(shared.driver(), Driver::Postgres | Driver::MySql) && !shared.in_transaction();
    if !own {
        return Ok(shared);
    }
    let Some(mut config) = effective_config(backend, connection_id).await else {
        return Err("Connection profile not found".to_string());
    };
    // A long export outlives the limit meant for a query on screen.
    config.statement_timeout.get_or_insert(0);
    open_read_only(&config).await.map(Arc::new)
}

/// The session a whole-database dump reads its tables on.
pub async fn dump_session(backend: &Backend, connection_id: &str) -> Result<Arc<Conn>, String> {
    let shared = active_connection(backend, connection_id)
        .await
        .map_err(|reply| {
            reply["error"]
                .as_str()
                .unwrap_or("unknown error")
                .to_string()
        })?;
    read_session(backend, connection_id, shared).await
}

/// Runs the read `statement` again and writes all its rows to `path`.
/// `written` counts the rows as they go, and [`super::query_cancel`] with `key`
/// stops it, leaving no file.
#[allow(clippy::too_many_arguments)]
pub async fn query_export(
    backend: &Backend,
    key: &str,
    connection_id: &str,
    statement: &str,
    path: PathBuf,
    format: FileFormat,
    written: Arc<AtomicU64>,
) -> Value {
    let shared = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let work = async {
        let conn = match read_session(backend, connection_id, shared).await {
            Ok(conn) => conn,
            Err(error) => return fail(error),
        };
        let writer = match RowWriter::create(&path, format, written) {
            Ok(writer) => writer,
            Err(error) => return fail(error),
        };
        let _stop = StopOnDrop(writer.stopper());
        match conn.export_rows(statement, writer).await {
            Ok(rows) => json!({ "ok": true, "rows": rows }),
            Err(error) => fail(error),
        }
    };
    with_cancellation(backend, key, work).await
}
