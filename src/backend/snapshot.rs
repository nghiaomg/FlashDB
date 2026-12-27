//! Reads the tables of a SQL database with their keys, indexes and row
//! estimates, for the ER diagram and the schema check.

use crate::backend::service::{self, Backend};
use crate::core::model::driver::Driver;
use crate::domain::dialect::string_literal;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignKey {
    pub column: String,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_column: String,
}

#[derive(Clone, Debug, Default)]
pub struct TableInfo {
    pub schema: String,
    pub name: String,
    /// `(name, data type)` in table order.
    pub columns: Vec<(String, String)>,
    pub primary_key: Vec<String>,
    /// The first column of every index.
    pub indexed: Vec<String>,
    pub foreign_keys: Vec<ForeignKey>,
    /// The engine's estimate; `None` when the table was never analyzed.
    pub rows: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    pub tables: Vec<TableInfo>,
    /// Set when there were more tables than asked for.
    pub truncated: bool,
}

const POSTGRES_KEYS: &str = "SELECT n.nspname AS \"schema\", c.relname AS \"table\", \
    a.attname AS \"column\", fn.nspname AS ref_schema, f.relname AS ref_table, \
    fa.attname AS ref_column FROM pg_constraint k \
    JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
    JOIN pg_class f ON f.oid = k.confrelid JOIN pg_namespace fn ON fn.oid = f.relnamespace \
    CROSS JOIN LATERAL unnest(k.conkey, k.confkey) WITH ORDINALITY AS pair(col, refcol, ord) \
    JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = pair.col \
    JOIN pg_attribute fa ON fa.attrelid = f.oid AND fa.attnum = pair.refcol \
    WHERE k.contype = 'f' ORDER BY 1, 2, pair.ord";

const MYSQL_KEYS: &str = "SELECT table_schema AS `schema`, table_name AS `table`, \
    column_name AS `column`, referenced_table_schema AS `ref_schema`, \
    referenced_table_name AS `ref_table`, referenced_column_name AS `ref_column` \
    FROM information_schema.key_column_usage WHERE referenced_table_name IS NOT NULL";

const POSTGRES_ROWS: &str = "SELECT n.nspname AS \"schema\", c.relname AS \"table\", \
    c.reltuples::bigint AS estimate FROM pg_class c \
    JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p')";

const MYSQL_ROWS: &str = "SELECT table_schema AS `schema`, table_name AS `table`, \
    table_rows AS `estimate` FROM information_schema.tables";

fn rows(reply: Value) -> Result<Vec<Value>, String> {
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply["rows"].as_array().cloned().unwrap_or_default())
    } else {
        Err(reply["error"]
            .as_str()
            .unwrap_or("unknown error")
            .to_string())
    }
}

fn text(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_string()
}

/// The first column named in `CREATE INDEX … (a, b)`, without quotes.
pub fn first_index_column(definition: &str) -> Option<String> {
    let (_, list) = definition.split_once('(')?;
    let first = list.split([',', ')']).next()?;
    let name = first.split_whitespace().next()?.trim_matches(['"', '`']);
    (!name.is_empty()).then(|| name.to_string())
}

/// The foreign keys of one table; none for engines that are not asked.
pub async fn foreign_keys(
    backend: &Backend,
    connection_id: &str,
    driver: Driver,
    schema: &str,
    table: &str,
) -> Vec<ForeignKey> {
    let (keys, quote) = match driver {
        Driver::Postgres => (POSTGRES_KEYS, '"'),
        Driver::MySql => (MYSQL_KEYS, '`'),
        _ => return Vec::new(),
    };
    let sql = format!(
        "SELECT * FROM ({keys}) k WHERE {quote}schema{quote} = {} AND {quote}table{quote} = {}",
        string_literal(driver, schema),
        string_literal(driver, table),
    );
    let reply = service::query_run(backend, connection_id, &sql).await;
    rows(reply)
        .unwrap_or_default()
        .iter()
        .map(foreign_key)
        .collect()
}

fn foreign_key(row: &Value) -> ForeignKey {
    ForeignKey {
        column: text(row, "column"),
        ref_schema: text(row, "ref_schema"),
        ref_table: text(row, "ref_table"),
        ref_column: text(row, "ref_column"),
    }
}

/// Loads at most `limit` base tables; views are left out.
pub async fn load(
    backend: &Backend,
    connection_id: &str,
    driver: Driver,
    limit: usize,
) -> Result<Snapshot, String> {
    let mut snapshot = Snapshot::default();
    let schemas = service::schema_schemas(backend, connection_id).await;
    // DuckDB names `main` once per attached catalog.
    let schemas: BTreeSet<String> = rows(schemas)?
        .iter()
        .filter_map(|schema| schema.as_str().map(str::to_string))
        .collect();
    'schemas: for schema in schemas {
        for row in rows(service::schema_tables(backend, connection_id, &schema).await)? {
            if text(&row, "table_type").contains("VIEW") {
                continue;
            }
            if snapshot.tables.len() == limit {
                snapshot.truncated = true;
                break 'schemas;
            }
            snapshot.tables.push(TableInfo {
                schema: schema.clone(),
                name: text(&row, "table_name"),
                ..TableInfo::default()
            });
        }
    }

    for table in &mut snapshot.tables {
        let (schema, name) = (table.schema.clone(), table.name.clone());
        let columns = service::schema_columns(backend, connection_id, &schema, &name).await;
        table.columns = rows(columns)?
            .iter()
            .map(|row| (text(row, "column_name"), text(row, "data_type")))
            .collect();
        let keys = service::schema_primary_keys(backend, connection_id, &schema, &name).await;
        table.primary_key = rows(keys)?
            .iter()
            .filter_map(|row| row.as_str().or_else(|| row["column_name"].as_str()))
            .map(str::to_string)
            .collect();
        let indexes = service::schema_indexes(backend, connection_id, &schema, &name).await;
        table.indexed = rows(indexes)?
            .iter()
            .filter_map(|row| first_index_column(&text(row, "indexdef")))
            .collect();
    }

    let (keys, estimates) = match driver {
        Driver::Postgres => (POSTGRES_KEYS, POSTGRES_ROWS),
        Driver::MySql => (MYSQL_KEYS, MYSQL_ROWS),
        _ => return Ok(snapshot),
    };
    let keys = rows(service::query_run(backend, connection_id, keys).await)?;
    let estimates = rows(service::query_run(backend, connection_id, estimates).await)?;
    for table in &mut snapshot.tables {
        let mine = |row: &&Value| {
            row["schema"].as_str() == Some(table.schema.as_str())
                && row["table"].as_str() == Some(table.name.as_str())
        };
        table.foreign_keys = keys.iter().filter(mine).map(foreign_key).collect();
        table.rows = estimates
            .iter()
            .find(mine)
            .and_then(|row| {
                let value = &row["estimate"];
                value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
            })
            // PostgreSQL answers -1 before the first ANALYZE.
            .filter(|estimate| *estimate >= 0);
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::store::Store;
    use crate::core::model::driver::ConnectionConfig;

    #[test]
    fn index_definitions_give_their_first_column() {
        let definition = "CREATE UNIQUE INDEX i ON public.t USING btree (\"A b\", c)";
        assert_eq!(first_index_column(definition).as_deref(), Some("A"));
        assert_eq!(
            first_index_column("CREATE INDEX i ON t (user_id DESC)").as_deref(),
            Some("user_id")
        );
        assert_eq!(first_index_column("nothing"), None);
    }

    /// Set `FLASHDB_TEST_PG` to a server (password `test`, database `shop`).
    #[tokio::test]
    #[ignore = "needs a PostgreSQL server"]
    async fn reads_keys_and_indexes_from_postgres() {
        let path = std::env::temp_dir().join(format!("flashdb-snap-{}.json", std::process::id()));
        let backend = Backend::new(Store::open(path).expect("store"));
        let config = ConnectionConfig {
            id: "snap".to_string(),
            host: std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG"),
            user: "postgres".to_string(),
            password: "test".to_string(),
            database: "shop".to_string(),
            ..ConnectionConfig::default()
        };
        backend
            .store
            .set("connections", serde_json::json!([config]))
            .expect("save profile");
        let reply = service::connection_connect(&backend, "snap").await;
        assert_eq!(reply["ok"], true, "{reply}");
        for sql in [
            "DROP SCHEMA IF EXISTS snap CASCADE",
            "CREATE SCHEMA snap",
            "CREATE TABLE snap.users (id int PRIMARY KEY)",
            "CREATE TABLE snap.orders (user_id int REFERENCES snap.users (id), total real)",
            "CREATE VIEW snap.v AS SELECT 1",
        ] {
            let reply = service::query_run(&backend, "snap", sql).await;
            assert_eq!(reply["ok"], true, "{reply}");
        }
        let snapshot = load(&backend, "snap", Driver::Postgres, 100)
            .await
            .expect("snapshot");
        let keys = foreign_keys(&backend, "snap", Driver::Postgres, "snap", "orders").await;
        assert_eq!(keys.len(), 1, "{keys:?}");
        assert_eq!(
            (keys[0].ref_table.as_str(), keys[0].ref_column.as_str()),
            ("users", "id")
        );
        let table = |name: &str| {
            snapshot
                .tables
                .iter()
                .find(|table| table.schema == "snap" && table.name == name)
        };
        assert!(table("v").is_none());
        let users = table("users").expect("users");
        assert_eq!(users.primary_key, ["id"]);
        assert_eq!(users.indexed, ["id"]);
        let orders = table("orders").expect("orders");
        assert_eq!(orders.foreign_keys.len(), 1);
        assert_eq!(orders.foreign_keys[0].ref_table, "users");
        assert!(orders.indexed.is_empty());
        service::query_run(&backend, "snap", "DROP SCHEMA snap CASCADE").await;
    }
}
