//! Writing every row of a read to a file, past what the screen has loaded.

use super::cancel::with_cancellation;
use super::query::open_read_only;
use super::{Backend, PreviewRequest, active_connection, effective_config, fail};
use crate::core::engine::drivers::Conn;
use crate::core::export::{FileFormat, RowWriter};
use crate::core::grid_filter::GridView;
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

/// The rows an export writes: the statement that reads them, and for a whole
/// table the request it was built from, which lets its rows be counted first.
#[derive(Debug, Clone)]
pub struct ExportRows {
    pub statement: String,
    pub table: Option<PreviewRequest>,
    /// What the grid shows, when the file should hold only that.
    pub view: Option<GridView>,
    /// Whether sensitive columns are written masked, as the grid shows them.
    pub mask: bool,
}

impl ExportRows {
    /// The rows one read statement yields. Their total is not known up front.
    pub fn query(statement: impl Into<String>) -> Self {
        Self {
            statement: statement.into(),
            table: None,
            view: None,
            mask: false,
        }
    }

    /// Every row of a table as its request selects them: `statement` reads
    /// them and the request counts them.
    pub fn table(statement: impl Into<String>, table: PreviewRequest) -> Self {
        Self {
            statement: statement.into(),
            table: Some(table),
            view: None,
            mask: false,
        }
    }

    /// Writes only the rows and columns `view` keeps: those the grid shows.
    pub fn with_view(mut self, view: GridView) -> Self {
        self.view = Some(view);
        self
    }

    /// Writes sensitive columns masked, as the grid shows them.
    pub fn with_masking(mut self, mask: bool) -> Self {
        self.mask = mask;
        self
    }
}

/// What a running export reports. `written` counts the rows read as they go,
/// kept or not, and `total` holds the rows the read selects once they are
/// counted, 0 until then.
#[derive(Debug, Clone, Default)]
pub struct ExportProgress {
    pub written: Arc<AtomicU64>,
    pub total: Arc<AtomicU64>,
}

/// Runs the read of `rows` again and writes all its rows to `path`.
/// `progress` follows it, and [`super::query_cancel`] with `key` stops it,
/// leaving no file.
pub async fn query_export(
    backend: &Backend,
    key: &str,
    connection_id: &str,
    rows: &ExportRows,
    path: PathBuf,
    format: FileFormat,
    progress: &ExportProgress,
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
        if let Some(request) = &rows.table {
            // Counted before the first row, so the bar can show how far along
            // the write is. A count that fails leaves the bar with no total.
            if let Ok(total) = conn
                .count(
                    &request.schema,
                    &request.table,
                    request.where_clause.as_deref(),
                    request.join_clause.as_deref(),
                )
                .await
            {
                progress
                    .total
                    .store(u64::try_from(total).unwrap_or(0), Ordering::Relaxed);
            }
        }
        let writer = match RowWriter::create(&path, format, progress.written.clone()) {
            Ok(writer) => writer,
            Err(error) => return fail(error),
        };
        let writer = match &rows.view {
            Some(view) => writer.with_view(view.clone()),
            None => writer,
        };
        let writer = if rows.mask {
            writer.with_masking()
        } else {
            writer
        };
        let _stop = StopOnDrop(writer.stopper());
        match conn.export_rows(&rows.statement, writer).await {
            Ok(count) => json!({ "ok": true, "rows": count }),
            Err(error) => fail(error),
        }
    };
    with_cancellation(backend, key, work).await
}
