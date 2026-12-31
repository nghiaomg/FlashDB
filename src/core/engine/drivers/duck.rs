//! DuckDB: opening the file and running on a blocking thread.

use super::stop::{Canceller, on_local_db};
use super::{ConnKind, driver_error};
use crate::core::export::RowWriter;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::query::{Field, QueryOutput};
use serde_json::{Map, Value};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex as StdMutex};

pub(super) fn open_duckdb(config: &ConnectionConfig) -> Result<(ConnKind, Canceller), String> {
    let connection = match crate::core::engine::duckdb::duckdb_target(&config.database)? {
        crate::core::engine::duckdb::DuckDbTarget::Memory => duckdb::Connection::open_in_memory(),
        crate::core::engine::duckdb::DuckDbTarget::File(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(driver_error)?;
            }
            duckdb::Connection::open(&path)
        }
    }
    .map_err(driver_error)?;
    let canceller = Canceller::DuckDb(connection.interrupt_handle());
    Ok((
        ConnKind::DuckDb(Arc::new(StdMutex::new(connection))),
        canceller,
    ))
}

/// [`open_duckdb`] for a reader other than the user: the file has to be there
/// and is opened read-only, and SQL reaches no other file or host.
pub(super) fn open_duckdb_for_reading(
    config: &ConnectionConfig,
) -> Result<(ConnKind, Canceller), String> {
    let settings = duckdb::Config::default()
        .enable_external_access(false)
        .and_then(|settings| settings.enable_autoload_extension(false))
        .map_err(driver_error)?;
    let connection = match crate::core::engine::duckdb::duckdb_target(&config.database)? {
        crate::core::engine::duckdb::DuckDbTarget::Memory => {
            duckdb::Connection::open_in_memory_with_flags(settings)
        }
        crate::core::engine::duckdb::DuckDbTarget::File(path) => {
            if !path.is_file() {
                return Err("The DuckDB file is not there".to_string());
            }
            let settings = settings
                .access_mode(duckdb::AccessMode::ReadOnly)
                .map_err(driver_error)?;
            duckdb::Connection::open_with_flags(&path, settings)
        }
    }
    .map_err(driver_error)?;
    let canceller = Canceller::DuckDb(connection.interrupt_handle());
    Ok((
        ConnKind::DuckDb(Arc::new(StdMutex::new(connection))),
        canceller,
    ))
}

pub(super) async fn run_duckdb_async(
    connection: Arc<StdMutex<duckdb::Connection>>,
    canceller: &Canceller,
    sql: String,
) -> Result<QueryOutput, String> {
    on_local_db(connection, canceller, move |conn, run| {
        let statements = crate::core::sql::split::split_sql_statements(Driver::DuckDb, &sql);
        let outputs = statements
            .iter()
            .map(|statement| run.statement(|| run_duckdb_statement(conn, statement)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(QueryOutput::last_row_output(outputs))
    })
    .await
}

pub(super) async fn duckdb_transaction(
    connection: Arc<StdMutex<duckdb::Connection>>,
    statements: Vec<String>,
) -> Result<Vec<u64>, String> {
    tokio::task::spawn_blocking(move || {
        let guard = connection.lock().map_err(|e| driver_error(e.to_string()))?;
        guard
            .execute_batch("BEGIN TRANSACTION")
            .map_err(driver_error)?;
        let mut counts = Vec::new();
        for statement in &statements {
            match run_duckdb_statement(&guard, statement) {
                Ok(out) => counts.push(out.affected),
                Err(err) => {
                    let _ = guard.execute_batch("ROLLBACK");
                    return Err(err);
                }
            }
        }
        if let Err(err) = guard.execute_batch("COMMIT") {
            let _ = guard.execute_batch("ROLLBACK");
            return Err(err.to_string());
        }
        Ok(counts)
    })
    .await
    .map_err(driver_error)?
}

pub(super) fn run_duckdb(conn: &duckdb::Connection, sql: &str) -> Result<QueryOutput, String> {
    let statements = crate::core::sql::split::split_sql_statements(Driver::DuckDb, sql);
    let outputs = run_duckdb_all(conn, &statements)?;
    Ok(QueryOutput::last_row_output(outputs))
}

pub(super) fn run_duckdb_all(
    conn: &duckdb::Connection,
    statements: &[String],
) -> Result<Vec<QueryOutput>, String> {
    statements
        .iter()
        .map(|statement| run_duckdb_statement(conn, statement))
        .collect()
}

pub(super) fn run_duckdb_statement(
    conn: &duckdb::Connection,
    statement: &str,
) -> Result<QueryOutput, String> {
    let keyword = crate::core::sql::split::leading_keyword(statement).unwrap_or_default();
    let row_returning = matches!(
        keyword.as_str(),
        "SELECT"
            | "WITH"
            | "FROM"
            | "PIVOT"
            | "PIVOT_WIDER"
            | "PIVOT_LONGER"
            | "UNPIVOT"
            | "CALL"
            | "SHOW"
            | "PRAGMA"
            | "EXPLAIN"
            | "DESCRIBE"
            | "VALUES"
            | "TABLE"
            | "SUMMARIZE"
    );
    if row_returning {
        let mut prepared = conn.prepare(statement).map_err(driver_error)?;
        let mut rows = prepared.query([]).map_err(driver_error)?;
        let columns: Vec<String> = rows
            .as_ref()
            .map(|stmt| stmt.column_names())
            .unwrap_or_default();
        let mut out_rows = Vec::new();
        while let Some(row) = rows.next().map_err(driver_error)? {
            out_rows.push(duckdb_row(row, &columns)?);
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
    } else {
        let mut prepared = conn.prepare(statement).map_err(driver_error)?;
        let affected = prepared.execute([]).map_err(driver_error)? as u64;
        Ok(QueryOutput {
            fields: Vec::new(),
            rows: Vec::new(),
            affected,
            command: keyword,
        })
    }
}

fn duckdb_row(row: &duckdb::Row<'_>, columns: &[String]) -> Result<Map<String, Value>, String> {
    let mut map = Map::new();
    for (index, name) in columns.iter().enumerate() {
        // duckdb-rs panics on a type it cannot read, TIME_NS for one, also
        // inside a list or a struct. A panic that got out would leave the
        // connection's lock poisoned.
        let value = catch_unwind(AssertUnwindSafe(|| {
            row.get_ref(index).map(|value| decode_duckdb_value(&value))
        }))
        .map_err(|_| unreadable(name, &row.as_ref().column_type(index)))?
        .map_err(driver_error)?;
        map.insert(name.clone(), value);
    }
    Ok(map)
}

/// What is said of a column whose values cannot be read. As with DuckDB's own
/// errors, the chat's model is told only the words before the first colon.
fn unreadable(column: &str, data_type: &impl std::fmt::Display) -> String {
    let column = format!("\"{}\"", column.replace('"', "\"\""));
    format!(
        "Unsupported Type Error: FlashDB cannot read the type of column {column} ({data_type}). \
         Select it as text instead: {column}::VARCHAR"
    )
}

/// Hands every row of one statement to `writer`.
pub(super) fn export_duckdb(
    conn: &duckdb::Connection,
    statement: &str,
    writer: &mut RowWriter,
) -> Result<(), String> {
    let mut prepared = conn.prepare(statement).map_err(driver_error)?;
    let mut rows = prepared.query([]).map_err(driver_error)?;
    let columns: Vec<String> = rows
        .as_ref()
        .map(|stmt| stmt.column_names())
        .unwrap_or_default();
    writer.columns(columns.clone())?;
    while let Some(row) = rows.next().map_err(driver_error)? {
        writer.row(&duckdb_row(row, &columns)?)?;
    }
    Ok(())
}

fn decode_duckdb_value(value: &duckdb::types::ValueRef<'_>) -> Value {
    use duckdb::types::ValueRef;
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Boolean(v) => Value::Bool(*v),
        ValueRef::TinyInt(v) => Value::from(*v as i64),
        ValueRef::SmallInt(v) => Value::from(*v as i64),
        ValueRef::Int(v) => Value::from(*v as i64),
        ValueRef::UTinyInt(v) => Value::from(*v as u64),
        ValueRef::USmallInt(v) => Value::from(*v as u64),
        ValueRef::UInt(v) => Value::from(*v as u64),
        ValueRef::BigInt(v) => Value::String(v.to_string()),
        ValueRef::HugeInt(v) => Value::String(v.to_string()),
        ValueRef::UBigInt(v) => Value::String(v.to_string()),
        ValueRef::UHugeInt(v) => Value::String(v.to_string()),
        ValueRef::Float(v) => serde_json::Number::from_f64(*v as f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Double(v) => serde_json::Number::from_f64(*v)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Decimal(v) => Value::String(v.to_string()),
        ValueRef::Timestamp(unit, v) => Value::String(
            crate::core::pg_values::format_timestamp_micros(unit_micros(*unit, *v)),
        ),
        ValueRef::Time64(unit, v) => Value::String(crate::core::pg_values::format_time_micros(
            unit_micros(*unit, *v),
        )),
        ValueRef::Date32(v) => Value::String(crate::core::pg_values::format_date_days(*v)),
        ValueRef::Interval {
            months,
            days,
            nanos,
        } => crate::core::pg_values::interval_json(*months as i64, *days as i64, *nanos / 1000),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).to_string()),
        ValueRef::Blob(bytes) => Value::String(crate::core::pg_values::hex_bytes(bytes)),
        ValueRef::Geometry(bytes) => Value::String(crate::core::pg_values::hex_bytes(bytes)),
        ValueRef::List(..)
        | ValueRef::Array(..)
        | ValueRef::Struct(..)
        | ValueRef::Map(..)
        | ValueRef::Union(..)
        | ValueRef::Enum(..) => decode_duckdb_owned(value.to_owned()),
        other => Value::String(format!("{other:?}")),
    }
}

/// A value and whatever it holds, as JSON. A union is its member's value.
fn decode_duckdb_owned(value: duckdb::types::Value) -> Value {
    use duckdb::types::{Value as Duck, ValueRef};
    match value {
        Duck::List(items) | Duck::Array(items) => {
            Value::Array(items.into_iter().map(decode_duckdb_owned).collect())
        }
        Duck::Struct(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| (name.clone(), decode_duckdb_owned(value.clone())))
                .collect(),
        ),
        // A JSON name is text, whatever the type of the map's keys.
        Duck::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| {
                    let key = match decode_duckdb_owned(key.clone()) {
                        Value::String(text) => text,
                        other => other.to_string(),
                    };
                    (key, decode_duckdb_owned(value.clone()))
                })
                .collect(),
        ),
        Duck::Union(member) => decode_duckdb_owned(*member),
        Duck::Enum(name) => Value::String(name),
        // What is left holds no other value.
        scalar => decode_duckdb_value(&ValueRef::from(&scalar)),
    }
}

fn unit_micros(unit: duckdb::types::TimeUnit, value: i64) -> i64 {
    match unit {
        duckdb::types::TimeUnit::Second => value.saturating_mul(1_000_000),
        duckdb::types::TimeUnit::Millisecond => value.saturating_mul(1_000),
        duckdb::types::TimeUnit::Microsecond => value,
        duckdb::types::TimeUnit::Nanosecond => value / 1_000,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::engine::drivers::Conn;
    use crate::core::sql::sql_builders::{
        FieldRef, PendingCellEdit, build_delete_sql, build_row_updates,
    };
    use serde_json::json;

    #[test]
    fn intervals_are_locale_neutral_on_the_wire() {
        let value = decode_duckdb_value(&duckdb::types::ValueRef::Interval {
            months: 14,
            days: 3,
            nanos: 14_706_789_000_000,
        });
        assert_eq!(
            value,
            json!({"__interval": {"months": 14, "days": 3, "micros": 14_706_789_000i64}})
        );
        assert_eq!(
            decode_duckdb_value(&duckdb::types::ValueRef::Interval {
                months: -1,
                days: 0,
                nanos: -3_600_000_000_000,
            }),
            json!({"__interval": {"months": -1, "days": 0, "micros": -3_600_000_000i64}})
        );
    }

    #[tokio::test]
    async fn duckdb_session_end_to_end() {
        let config = ConnectionConfig {
            id: "test".to_string(),
            name: "test".to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();

        conn.run_query("CREATE TABLE items (id INTEGER PRIMARY KEY, name VARCHAR, span INTERVAL)")
            .await
            .unwrap();
        let insert = conn
            .run_query(
                "INSERT INTO items VALUES (1, 'alpha', INTERVAL 1 YEAR), (2, 'beta', INTERVAL 2 DAY)",
            )
            .await
            .unwrap();
        assert_eq!(insert.affected, 2);

        let out = conn
            .run_query("SELECT id, name, span FROM items ORDER BY id")
            .await
            .unwrap();
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[0]["id"], json!(1));
        assert_eq!(out.rows[0]["name"], json!("alpha"));
        assert_eq!(
            out.rows[0]["span"],
            json!({"__interval": {"months": 12, "days": 0, "micros": 0}})
        );
        assert_eq!(
            out.rows[1]["span"],
            json!({"__interval": {"months": 0, "days": 2, "micros": 0}})
        );

        let schemas = conn.schemas().await.unwrap();
        // Not once for every catalog that has a `main`.
        assert_eq!(schemas.iter().filter(|schema| *schema == "main").count(), 1);
        let tables = conn.tables("main").await.unwrap();
        assert!(
            tables
                .iter()
                .any(|table| table["table_name"] == json!("items"))
        );
        let columns = conn.columns("main", "items").await.unwrap();
        assert_eq!(columns.len(), 3);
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

        let rollback = conn
            .transaction(&[
                "INSERT INTO items VALUES (3, 'gamma', NULL)".to_string(),
                "SELECT * FROM missing_table".to_string(),
            ])
            .await;
        assert!(rollback.is_err());
        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 2);

        let counts = conn
            .transaction(&[
                "INSERT INTO items VALUES (3, 'gamma', NULL)".to_string(),
                "UPDATE items SET name = 'beta2' WHERE id = 2".to_string(),
            ])
            .await
            .unwrap();
        assert_eq!(counts, vec![1, 1]);
        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 3);

        let plan = conn.explain("SELECT * FROM items").await.unwrap();
        assert!(plan[0]["Plan"]["Node Type"].is_string());
    }

    #[test]
    fn a_statement_that_starts_without_select_still_gives_its_rows() {
        let conn = duckdb::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE u (a INTEGER, b INTEGER); INSERT INTO u VALUES (1, 2)")
            .unwrap();
        for sql in [
            "FROM u",
            "from u select a",
            "PIVOT u ON a USING sum(b)",
            "UNPIVOT u ON a, b",
            "CALL pragma_version()",
        ] {
            let output = run_duckdb_statement(&conn, sql).expect(sql);
            assert!(!output.fields.is_empty(), "{sql}");
            assert!(!output.rows.is_empty(), "{sql}");
        }
    }

    #[tokio::test]
    async fn a_type_the_reader_cannot_take_is_an_error_and_the_connection_goes_on() {
        let config = ConnectionConfig {
            id: "test".to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();
        let time = "'12:34:56.123456789'::TIME_NS";

        let error = conn
            .run_query(&format!("SELECT 1 AS id, {time} AS \"at\""))
            .await
            .unwrap_err();
        assert!(error.starts_with("Unsupported Type Error:"), "{error}");
        assert!(error.ends_with("\"at\"::VARCHAR"), "{error}");
        let next = conn.run_query("SELECT 1 AS one").await.unwrap();
        assert_eq!(next.rows[0]["one"], json!(1));

        // Inside a transaction of the app's own, which has to be rolled back.
        conn.run_query("CREATE TABLE t (opened TIME_NS)")
            .await
            .unwrap();
        let batch = [
            format!("INSERT INTO t VALUES ({time})"),
            "SELECT opened FROM t".to_string(),
        ];
        assert!(conn.transaction(&batch).await.is_err());
        let count = conn.run_query("SELECT count(*)::INTEGER AS n FROM t").await;
        assert_eq!(count.unwrap().rows[0]["n"], json!(0));

        // What the message says to do.
        let text = conn
            .run_query(&format!("SELECT {time}::VARCHAR AS t"))
            .await
            .unwrap();
        assert_eq!(text.rows[0]["t"], json!("12:34:56.123456789"));
    }

    #[tokio::test]
    async fn nested_values_are_json() {
        let config = ConnectionConfig {
            id: "test".to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();
        conn.run_query("CREATE TYPE mood AS ENUM ('sad', 'happy')")
            .await
            .unwrap();
        let out = conn
            .run_query(
                "SELECT [1, NULL, 3] AS list, \
                        [1.5, 2]::DECIMAL(4,2)[2] AS fixed, \
                        {'b': 'x', 'a': [DATE '2024-01-02']} AS record, \
                        MAP {2: {'n': 9223372036854775807}} AS map, \
                        union_value(word := 'x') AS either, \
                        'happy'::mood AS mood, \
                        ['sad'::mood, NULL] AS moods, \
                        []::INTEGER[] AS empty, \
                        NULL::INTEGER[] AS nothing",
            )
            .await
            .unwrap();
        let row = Value::Object(out.rows[0].clone());
        assert_eq!(
            row,
            json!({
                "list": [1, null, 3],
                "fixed": ["1.50", "2.00"],
                "record": {"b": "x", "a": ["2024-01-02"]},
                "map": {"2": {"n": "9223372036854775807"}},
                "either": "x",
                "mood": "happy",
                "moods": ["sad", null],
                "empty": [],
                "nothing": null,
            })
        );
        // The fields of a struct keep their order.
        assert!(row["record"].to_string().starts_with("{\"b\""));

        // A type that cannot be read is just as unreadable inside another.
        let time = "'12:34:56.123456789'::TIME_NS";
        for nested in [format!("[{time}]"), format!("{{'at': [{time}]}}")] {
            let error = conn
                .run_query(&format!("SELECT {nested} AS v"))
                .await
                .unwrap_err();
            assert!(error.starts_with("Unsupported Type Error:"), "{error}");
        }
        assert!(conn.run_query("SELECT 1").await.is_ok());
    }

    /// What the grid sends back for a row, to delete it or to copy it into
    /// another, when the table has columns that hold other values.
    #[tokio::test]
    async fn a_row_of_nested_values_can_be_written_back() {
        let config = ConnectionConfig {
            id: "test".to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();
        for sql in [
            "CREATE TYPE mood AS ENUM ('sad', 'happy')",
            "CREATE TABLE t (
                texts VARCHAR[], big BIGINT[], pair INTEGER[2], days DATE[],
                record STRUCT(a INTEGER, b VARCHAR, c DECIMAL(4,2)),
                words MAP(VARCHAR, INTEGER), numbers MAP(INTEGER, VARCHAR),
                either UNION(num INTEGER, word VARCHAR), moods mood[], nested STRUCT(x INTEGER[])[],
                span INTERVAL, spans INTERVAL[], times TIMESTAMP[], n INTEGER)",
            "INSERT INTO t VALUES
                (['it''s', 'a\"b', NULL], [9223372036854775807], [1, 2], [DATE '2024-01-02'],
                 {'a': 1, 'b': NULL, 'c': 1.5}, MAP {'k': 1}, MAP {2: 'x'},
                 union_value(word := 'w'), ['sad'], [{'x': [1]}],
                 INTERVAL '-1 month 2 days', [INTERVAL '3 seconds'],
                 ['2024-01-02 03:04:05.5'], 1),
                ([], [], [3, 4], [], {'a': 2, 'b': '{}', 'c': NULL}, MAP {}, MAP {},
                 union_value(num := 7), [], [], INTERVAL '-1 hour', [], [], 2)",
        ] {
            conn.run_query(sql).await.unwrap();
        }
        let read = "SELECT * FROM t ORDER BY n";
        let before = conn.run_query(read).await.unwrap();
        let columns: Vec<String> = before.fields.iter().map(|f| f.name.clone()).collect();
        let fields: Vec<FieldRef> = columns
            .iter()
            .map(|name| FieldRef {
                name,
                data_type_id: 0,
            })
            .collect();

        // With no primary key, every column has to match, and only the one row.
        for (ix, row) in before.rows.iter().enumerate() {
            let sql = build_delete_sql(Driver::DuckDb, "main", "t", row, &[], &fields).unwrap();
            let done = conn.run_query(&sql).await.expect(&sql);
            assert_eq!(done.affected, 1, "{sql}");
            let left = conn.run_query(read).await.unwrap();
            assert_eq!(left.rows.len(), before.rows.len() - ix - 1, "{sql}");
        }

        // And each value writes back as it was read.
        conn.run_query("INSERT INTO t (n) VALUES (1), (2)")
            .await
            .unwrap();
        for row in &before.rows {
            let edits: Vec<PendingCellEdit> = columns
                .iter()
                .filter(|column| *column != "n")
                .map(|column| PendingCellEdit {
                    pk_values: [("n".to_string(), row["n"].clone())].into_iter().collect(),
                    column: column.clone(),
                    new_value: row[column].clone(),
                    old_value: row[column].clone(),
                    data_type_id: 0,
                })
                .collect();
            for sql in
                build_row_updates(Driver::DuckDb, "main", "t", &edits, &["n".to_string()]).unwrap()
            {
                conn.run_query(&sql).await.expect(&sql);
            }
        }
        assert_eq!(conn.run_query(read).await.unwrap().rows, before.rows);
    }
}
