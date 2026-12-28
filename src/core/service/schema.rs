//! Listing schemas and tables and reading a table's rows.

use super::{Backend, active_connection, fail, ok_rows};
use serde_json::{Value, json};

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
    /// The primary key, ordered by after `order_by`.
    pub tie_breakers: Vec<String>,
}

/// The statement behind a preview without its page: what exporting a table runs.
pub async fn schema_export_sql(
    backend: &Backend,
    connection_id: &str,
    request: &PreviewRequest,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let sql = conn.preview_sql(
        &request.schema,
        &request.table,
        request.order_by.as_deref(),
        request.order_dir.as_deref().unwrap_or("ASC"),
        request.where_clause.as_deref(),
        request.select_fields.as_deref(),
        request.join_clause.as_deref(),
        &request.tie_breakers,
    );
    match sql {
        Ok(sql) => json!({ "ok": true, "sql": sql }),
        Err(error) => fail(error),
    }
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
            &request.tie_breakers,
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

pub async fn schema_routines(backend: &Backend, connection_id: &str, schema: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.routines(schema).await {
        Ok(rows) => ok_rows(rows),
        Err(error) => fail(error),
    }
}

pub async fn schema_triggers(backend: &Backend, connection_id: &str, schema: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.triggers(schema).await {
        Ok(rows) => ok_rows(rows),
        Err(error) => fail(error),
    }
}

pub async fn schema_source(
    backend: &Backend,
    connection_id: &str,
    kind: &str,
    schema: &str,
    table: &str,
    name: &str,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.object_source(kind, schema, table, name).await {
        Ok(sql) => json!({ "ok": true, "sql": sql }),
        Err(error) => fail(error),
    }
}
