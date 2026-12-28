//! SQLite: opening the file and running on a blocking thread, as DuckDB does.
//! A SQLite file is one database, whose tables all live in the `main` schema.

use super::stop::{Canceller, on_local_db};
use super::{ConnKind, driver_error};
use crate::core::engine::duckdb::{DuckDbTarget as SqliteTarget, duckdb_target as sqlite_target};
use crate::core::export::RowWriter;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::query::{Field, QueryOutput};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex as StdMutex};

// The path rules are the local-file rules DuckDB uses: a full path is the
// user's own file, and a relative one stays under the working directory.

/// Opens the database a connection names. A file that is not there is created.
pub(super) fn open_sqlite(config: &ConnectionConfig) -> Result<(ConnKind, Canceller), String> {
    let connection = match sqlite_target(&config.database)? {
        SqliteTarget::Memory => Connection::open_in_memory(),
        SqliteTarget::File(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent).map_err(driver_error)?;
            }
            Connection::open(&path)
        }
    }
    .map_err(driver_error)?;
    Ok(session(connection))
}

/// [`open_sqlite`] for a reader other than the user: the file has to be there
/// and is opened read-only.
pub(super) fn open_sqlite_for_reading(
    config: &ConnectionConfig,
) -> Result<(ConnKind, Canceller), String> {
    let connection = match sqlite_target(&config.database)? {
        SqliteTarget::Memory => Connection::open_in_memory(),
        SqliteTarget::File(path) => {
            if !path.is_file() {
                return Err("The SQLite file is not there".to_string());
            }
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        }
    }
    .map_err(driver_error)?;
    Ok(session(connection))
}

fn session(connection: Connection) -> (ConnKind, Canceller) {
    let canceller = Canceller::Sqlite(Arc::new(connection.get_interrupt_handle()));
    (
        ConnKind::Sqlite(Arc::new(StdMutex::new(connection))),
        canceller,
    )
}

/// Each statement of a script, in order. The last one that returns rows is the result.
pub(super) async fn run_sqlite_script(
    connection: Arc<StdMutex<Connection>>,
    canceller: &Canceller,
    statements: Vec<String>,
) -> Result<Vec<QueryOutput>, String> {
    on_local_db(connection, canceller, move |conn, run| {
        statements
            .iter()
            .map(|statement| run.statement(|| run_sqlite_statement(conn, statement)))
            .collect()
    })
    .await
}

/// Runs the statements in one transaction of their own, which is rolled back
/// when one of them fails.
pub(super) async fn sqlite_transaction(
    connection: Arc<StdMutex<Connection>>,
    statements: Vec<String>,
) -> Result<Vec<u64>, String> {
    tokio::task::spawn_blocking(move || {
        let guard = connection.lock().map_err(|e| driver_error(e.to_string()))?;
        guard.execute_batch("BEGIN").map_err(driver_error)?;
        let mut counts = Vec::new();
        for statement in &statements {
            match run_sqlite_statement(&guard, statement) {
                Ok(out) => counts.push(out.affected),
                Err(err) => {
                    let _ = guard.execute_batch("ROLLBACK");
                    return Err(err);
                }
            }
        }
        if let Err(err) = guard.execute_batch("COMMIT") {
            let _ = guard.execute_batch("ROLLBACK");
            return Err(driver_error(err));
        }
        Ok(counts)
    })
    .await
    .map_err(driver_error)?
}

/// A statement that returns columns gives its rows; any other reports how many
/// rows it changed.
pub(super) fn run_sqlite_statement(
    conn: &Connection,
    statement: &str,
) -> Result<QueryOutput, String> {
    let keyword = crate::core::sql::split::leading_keyword(statement).unwrap_or_default();
    let mut prepared = conn.prepare(statement).map_err(driver_error)?;
    if prepared.column_count() == 0 {
        let affected = prepared.execute([]).map_err(driver_error)? as u64;
        return Ok(QueryOutput {
            fields: Vec::new(),
            rows: Vec::new(),
            affected,
            command: keyword,
        });
    }
    let columns: Vec<String> = prepared.column_names().map(str::to_string).collect();
    let mut rows = prepared.query([]).map_err(driver_error)?;
    let mut out_rows = Vec::new();
    while let Some(row) = rows.next().map_err(driver_error)? {
        out_rows.push(sqlite_row(row, &columns)?);
    }
    let fields = columns
        .into_iter()
        .map(|name| Field {
            name,
            data_type_id: 0,
        })
        .collect();
    Ok(QueryOutput {
        fields,
        rows: out_rows,
        affected: 0,
        command: keyword,
    })
}

/// Hands every row of one statement to `writer`.
pub(super) fn export_sqlite(
    conn: &Connection,
    statement: &str,
    writer: &mut RowWriter,
) -> Result<(), String> {
    let mut prepared = conn.prepare(statement).map_err(driver_error)?;
    if prepared.column_count() == 0 {
        prepared.execute([]).map_err(driver_error)?;
        return writer.columns(Vec::new());
    }
    let columns: Vec<String> = prepared.column_names().map(str::to_string).collect();
    writer.columns(columns.clone())?;
    let mut rows = prepared.query([]).map_err(driver_error)?;
    while let Some(row) = rows.next().map_err(driver_error)? {
        writer.row(&sqlite_row(row, &columns)?)?;
    }
    Ok(())
}

fn sqlite_row(row: &rusqlite::Row<'_>, columns: &[String]) -> Result<Map<String, Value>, String> {
    let mut map = Map::new();
    for (index, name) in columns.iter().enumerate() {
        let value = row.get_ref(index).map_err(driver_error)?;
        map.insert(name.clone(), decode_sqlite_value(value));
    }
    Ok(map)
}

fn decode_sqlite_value(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        // Past 2^53 a JSON number loses digits, so the text keeps them, as for BIGINT.
        ValueRef::Integer(v) if v.unsigned_abs() > (1u64 << 53) => Value::String(v.to_string()),
        ValueRef::Integer(v) => Value::from(v),
        ValueRef::Real(v) => serde_json::Number::from_f64(v)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).to_string()),
        ValueRef::Blob(bytes) => Value::String(crate::core::pg_values::hex_bytes(bytes)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::driver::Driver;

    #[test]
    fn big_integers_keep_their_digits_as_text() {
        assert_eq!(decode_sqlite_value(ValueRef::Integer(42)), Value::from(42));
        assert_eq!(
            decode_sqlite_value(ValueRef::Integer(i64::MAX)),
            Value::String("9223372036854775807".to_string())
        );
        assert_eq!(decode_sqlite_value(ValueRef::Null), Value::Null);
        assert_eq!(
            decode_sqlite_value(ValueRef::Real(f64::NAN)),
            Value::Null,
            "a value JSON cannot hold"
        );
    }

    #[tokio::test]
    async fn a_sqlite_file_runs_reads_and_lists_like_the_other_engines() {
        use crate::core::engine::drivers::Conn;
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("flashdb-sqlite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = ConnectionConfig {
            id: "sqlite".to_string(),
            name: "sqlite".to_string(),
            driver: Driver::Sqlite,
            database: dir.join("shop.db").display().to_string(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();

        conn.run_query(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL)",
        )
        .await
        .unwrap();
        conn.run_query("CREATE INDEX items_name ON items (name)")
            .await
            .unwrap();
        conn.run_query("CREATE VIEW cheap AS SELECT name FROM items WHERE price < 5")
            .await
            .unwrap();
        conn.run_query("CREATE TRIGGER items_price AFTER INSERT ON items BEGIN SELECT 1; END")
            .await
            .unwrap();
        let insert = conn
            .run_query("INSERT INTO items VALUES (1, 'alpha', 2.5), (2, 'beta', 9.0)")
            .await
            .unwrap();
        assert_eq!(insert.affected, 2);

        let out = conn
            .run_query("SELECT id, name, price, NULL AS gone FROM items ORDER BY id")
            .await
            .unwrap();
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[0]["name"], json!("alpha"));
        assert_eq!(out.rows[0]["price"], json!(2.5));
        assert_eq!(out.rows[1]["gone"], json!(null));
        assert_eq!(out.fields.len(), 4);

        assert_eq!(conn.schemas().await.unwrap(), vec!["main".to_string()]);
        let tables = conn.tables("main").await.unwrap();
        assert!(
            tables.iter().any(
                |t| t["table_name"] == json!("items") && t["table_type"] == json!("BASE TABLE")
            )
        );
        assert!(
            tables
                .iter()
                .any(|t| t["table_name"] == json!("cheap") && t["table_type"] == json!("VIEW"))
        );
        assert!(tables.iter().all(|t| {
            !t["table_name"]
                .as_str()
                .unwrap_or("")
                .starts_with("sqlite_")
        }));
        assert!(conn.tables("other").await.unwrap().is_empty());

        let columns = conn.columns("main", "items").await.unwrap();
        assert_eq!(columns.len(), 3);
        assert_eq!(columns[1]["column_name"], json!("name"));
        assert_eq!(columns[1]["is_nullable"], json!("NO"));
        assert_eq!(columns[0]["ordinal_position"], json!(1));

        let keys = conn.primary_keys("main", "items").await.unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0]["column_name"], json!("id"));

        let indexes = conn.indexes("main", "items").await.unwrap();
        assert!(indexes.iter().any(|i| i["indexname"] == json!("items_name")
            && i["indexdef"].as_str().unwrap().contains("(name)")));

        let triggers = conn.triggers("main").await.unwrap();
        assert!(
            triggers
                .iter()
                .any(|t| t["name"] == json!("items_price") && t["table_name"] == json!("items"))
        );

        let view = conn
            .object_source("view", "main", "cheap", "cheap")
            .await
            .unwrap();
        assert!(view.to_uppercase().starts_with("CREATE VIEW"));
        let table = conn.object_source("table", "main", "items", "items").await;
        assert!(table.is_err(), "tables are described by their own CREATE");

        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 2);
        let preview = conn
            .preview(
                "main",
                "items",
                1,
                1,
                Some("id"),
                "ASC",
                None,
                None,
                None,
                &[],
            )
            .await
            .unwrap();
        assert_eq!(preview.rows.len(), 1);
        assert_eq!(preview.rows[0]["name"], json!("beta"));

        // A batch that fails leaves nothing behind.
        let rollback = conn
            .transaction(&[
                "INSERT INTO items VALUES (3, 'gamma', 1.0)".to_string(),
                "SELECT * FROM missing_table".to_string(),
            ])
            .await;
        assert!(rollback.is_err());
        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 2);
        let counts = conn
            .transaction(&[
                "INSERT INTO items VALUES (3, 'gamma', 1.0)".to_string(),
                "UPDATE items SET price = 2.0 WHERE id = 1".to_string(),
            ])
            .await
            .unwrap();
        assert_eq!(counts, vec![1, 1]);

        let plan = conn
            .explain("SELECT * FROM items WHERE id = 1")
            .await
            .unwrap();
        assert!(plan[0]["Plan"]["Node Type"].is_string());
        assert!(
            conn.server_version()
                .await
                .unwrap()
                .unwrap()
                .starts_with('3')
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_read_only_sqlite_session_refuses_writes_at_the_database() {
        use crate::core::engine::drivers::Conn;
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("flashdb-sqlite-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ro.db");
        let config = ConnectionConfig {
            id: "ro".to_string(),
            driver: Driver::Sqlite,
            database: path.display().to_string(),
            ..Default::default()
        };
        let writer = Conn::open(&config).await.unwrap();
        writer
            .run_query("CREATE TABLE t (n INTEGER)")
            .await
            .unwrap();
        writer.run_query("INSERT INTO t VALUES (1)").await.unwrap();

        let mut reader = Conn::open_for_reading(&config).await.unwrap();
        let read = reader.run_query("SELECT n FROM t").await.unwrap();
        assert_eq!(read.rows[0]["n"], json!(1));
        assert!(reader.run_query("INSERT INTO t VALUES (2)").await.is_err());
        assert!(reader.run_query("DROP TABLE t").await.is_err());
        reader.make_read_only().await.unwrap();
        assert!(reader.run_script("INSERT INTO t VALUES (3)").await.is_err());
        assert_eq!(reader.count("main", "t", None, None).await.unwrap(), 1);
        drop(reader);
        drop(writer);

        let missing = ConnectionConfig {
            database: dir.join("never.db").display().to_string(),
            ..config
        };
        assert!(
            Conn::open_for_reading(&missing).await.is_err(),
            "a reader does not create a file"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
