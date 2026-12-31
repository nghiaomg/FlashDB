//! Logical backup and restore of SQL databases, and full dumps through the
//! PostgreSQL client tools. The table definitions come from the engine itself,
//! so types, defaults and constraints survive. Replaces `src/lib/backup.ts`.

use crate::core::export::{RowSink, RowWriter};
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::snapshot::TableInfo;
use crate::core::service::{self, Backend};
use crate::core::snapshot;
use crate::core::sql::dialect::{quote_ident, quote_qualified, string_literal};
use crate::core::sql::split::split_sql_statements;
use crate::core::sql::sql_builders::value_to_sql_literal;
use crate::features::transfer::backup_file::{self, Problem};
use crate::features::transfer::native_ops::{NativeCliRequest, run_native_db_cli};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Full,
    SchemaOnly,
    DataOnly,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub mode: Mode,
    /// `DROP TABLE` first. Ignored for data only, which would lose the tables.
    pub drop_first: bool,
}

/// Rows per `INSERT`.
const BATCH: usize = 100;
const MAX_TABLES: usize = 2000;

#[derive(Debug, Default, Clone)]
struct Column {
    name: String,
    /// Full definition after the name; only filled for PostgreSQL.
    definition: String,
    json: bool,
    array: bool,
    /// MySQL bytes, read and written as hex: as text they are mangled.
    bytes: bool,
    /// MySQL `BIT`, read and written as a number.
    bits: bool,
    /// Fed by a sequence, which must be moved past the restored rows.
    sequence: bool,
}

#[derive(Debug, Default)]
struct Table {
    info: TableInfo,
    columns: Vec<Column>,
    /// The engine's own `CREATE TABLE`, where it has one.
    create: String,
    /// Constraints and indexes, added after the rows.
    after: Vec<String>,
    /// PostgreSQL foreign keys, added after every table has its rows.
    foreign: Vec<String>,
}

async fn query(backend: &Backend, id: &str, sql: &str) -> Result<Vec<Map<String, Value>>, String> {
    let reply = service::query_run(backend, id, sql).await;
    if reply["ok"].as_bool() != Some(true) {
        return Err(reply["error"]
            .as_str()
            .unwrap_or("unknown error")
            .to_string());
    }
    Ok(reply["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row.as_object().cloned())
        .collect())
}

fn text(row: &Map<String, Value>, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `CREATE TABLE` of a table as the engine writes it: from PostgreSQL's
/// catalogue, or `SHOW CREATE TABLE` for MySQL.
pub async fn table_create(
    backend: &Backend,
    id: &str,
    driver: Driver,
    schema: &str,
    name: &str,
) -> Result<String, String> {
    let mut table = Table {
        info: TableInfo {
            schema: schema.to_string(),
            name: name.to_string(),
            ..TableInfo::default()
        },
        ..Table::default()
    };
    match driver {
        Driver::Postgres => describe_postgres(backend, id, &mut table).await?,
        Driver::MySql => describe(backend, id, driver, &mut table).await?,
        _ => return Err("This engine has no CREATE TABLE statement".to_string()),
    }
    Ok(table.create)
}

async fn describe_postgres(backend: &Backend, id: &str, table: &mut Table) -> Result<(), String> {
    let driver = Driver::Postgres;
    let name = quote_qualified(driver, &table.info.schema, &table.info.name);
    let oid = format!("{}::regclass", string_literal(driver, &name));
    let kind = query(
        backend,
        id,
        &format!(
            "SELECT (relkind = 'p' OR relispartition OR relhassubclass)::text AS parted \
             FROM pg_class WHERE oid = {oid}"
        ),
    )
    .await?;
    if kind.iter().any(|row| text(row, "parted") == "true") {
        return Err(format!(
            "{name} is partitioned or inherited; use pg_dump for this database"
        ));
    }
    let columns = query(
        backend,
        id,
        &format!(
            "SELECT a.attname AS name, format_type(a.atttypid, a.atttypmod) AS type, \
             a.attnotnull::text AS required, a.attidentity::text AS identity, \
             a.attgenerated::text AS computed, pg_get_expr(d.adbin, d.adrelid) AS fallback \
             FROM pg_attribute a LEFT JOIN pg_attrdef d \
             ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = {oid} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
        ),
    )
    .await?;
    for row in &columns {
        let kind = text(row, "type");
        let fallback = text(row, "fallback");
        let identity = !text(row, "identity").is_empty();
        let computed = !text(row, "computed").is_empty();
        let serial = fallback.starts_with("nextval(");
        let mut definition = match kind.as_str() {
            "integer" if serial => "serial".to_string(),
            "bigint" if serial => "bigserial".to_string(),
            "smallint" if serial => "smallserial".to_string(),
            _ => kind.clone(),
        };
        if identity {
            definition.push_str(" GENERATED BY DEFAULT AS IDENTITY");
        } else if computed {
            definition.push_str(&format!(" GENERATED ALWAYS AS ({fallback}) STORED"));
        } else if !serial && !fallback.is_empty() {
            definition.push_str(&format!(" DEFAULT {fallback}"));
        }
        if text(row, "required") == "true" {
            definition.push_str(" NOT NULL");
        }
        // Generated columns are computed again, never inserted.
        if computed {
            table.create.push_str(&format!(
                "{} {definition}, ",
                quote_ident(driver, &text(row, "name"))
            ));
            continue;
        }
        table.columns.push(Column {
            name: text(row, "name"),
            definition,
            json: matches!(kind.as_str(), "json" | "jsonb"),
            array: kind.ends_with("[]"),
            sequence: identity || serial,
            ..Column::default()
        });
    }
    let constraints = query(
        backend,
        id,
        &format!(
            "SELECT conname AS name, contype::text AS kind, pg_get_constraintdef(oid) AS body \
             FROM pg_constraint WHERE conrelid = {oid} AND contype IN ('p','u','c','f','x') \
             ORDER BY contype <> 'p', conname"
        ),
    )
    .await?;
    for row in &constraints {
        let statement = format!(
            "ALTER TABLE {name} ADD CONSTRAINT {} {};",
            quote_ident(driver, &text(row, "name")),
            text(row, "body")
        );
        if text(row, "kind") == "f" {
            table.foreign.push(statement);
        } else {
            table.after.push(statement);
        }
    }
    let indexes = query(
        backend,
        id,
        &format!(
            "SELECT pg_get_indexdef(i.indexrelid) AS body FROM pg_index i \
             WHERE i.indrelid = {oid} AND NOT EXISTS \
             (SELECT 1 FROM pg_constraint c WHERE c.conindid = i.indexrelid \
              AND c.conrelid = i.indrelid)"
        ),
    )
    .await?;
    table
        .after
        .extend(indexes.iter().map(|row| format!("{};", text(row, "body"))));
    Ok(())
}

async fn describe(
    backend: &Backend,
    id: &str,
    driver: Driver,
    table: &mut Table,
) -> Result<(), String> {
    let name = quote_qualified(driver, &table.info.schema, &table.info.name);
    let plain = |info: &TableInfo| -> Vec<Column> {
        info.columns
            .iter()
            .map(|(name, _)| Column {
                name: name.clone(),
                ..Column::default()
            })
            .collect()
    };
    match driver {
        Driver::Postgres => return describe_postgres(backend, id, table).await,
        Driver::MySql => {
            let rows = query(backend, id, &format!("SHOW CREATE TABLE {name}")).await?;
            let create = rows
                .first()
                .map(|row| text(row, "Create Table"))
                .unwrap_or_default();
            table.create = format!("{create};");
            table.columns = plain(&table.info);
            let computed = query(
                backend,
                id,
                &format!(
                    "SELECT column_name AS name FROM information_schema.columns \
                     WHERE table_schema = {} AND table_name = {} \
                     AND generation_expression <> ''",
                    string_literal(driver, &table.info.schema),
                    string_literal(driver, &table.info.name)
                ),
            )
            .await?;
            let computed: Vec<String> = computed.iter().map(|row| text(row, "name")).collect();
            table.columns.retain(|c| !computed.contains(&c.name));
            for column in &mut table.columns {
                let kind = table
                    .info
                    .columns
                    .iter()
                    .find(|(name, _)| *name == column.name)
                    .map(|(_, kind)| kind.to_ascii_lowercase())
                    .unwrap_or_default();
                column.bits = kind == "bit";
                column.bytes = [
                    "binary",
                    "blob",
                    "geometry",
                    "point",
                    "linestring",
                    "polygon",
                ]
                .iter()
                .any(|part| kind.contains(part));
            }
        }
        Driver::DuckDb => {
            let rows = query(
                backend,
                id,
                &format!(
                    "SELECT sql FROM duckdb_tables() WHERE schema_name = {} AND table_name = {}",
                    string_literal(driver, &table.info.schema),
                    string_literal(driver, &table.info.name)
                ),
            )
            .await?;
            table.create = rows.first().map(|row| text(row, "sql")).unwrap_or_default();
            table.columns = plain(&table.info);
        }
        Driver::ClickHouse => {
            let rows = query(backend, id, &format!("SHOW CREATE TABLE {name}")).await?;
            let create = rows
                .first()
                .map(|row| text(row, "statement"))
                .unwrap_or_default();
            table.create = format!("{create};");
            table.columns = plain(&table.info);
        }
        Driver::Sqlite => {
            let rows = query(
                backend,
                id,
                &format!(
                    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = {}",
                    string_literal(driver, &table.info.name)
                ),
            )
            .await?;
            table.create = rows.first().map(|row| text(row, "sql")).unwrap_or_default();
            table.columns = plain(&table.info);
        }
        Driver::MongoDb | Driver::Redis => return Err("backup needs a SQL database".to_string()),
    }
    Ok(())
}

/// A PostgreSQL array in its text form, `{1,"a b",NULL}`.
fn array_text(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(array_text).collect();
            format!("{{{}}}", items.join(","))
        }
        other => {
            let raw = match other {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
        }
    }
}

fn literal(driver: Driver, column: &Column, value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        value if column.json => string_literal(driver, &value.to_string()),
        Value::String(hex) if column.bytes => format!("x'{hex}'"),
        Value::String(number) if column.bits => number.clone(),
        value @ Value::Array(_) if column.array => string_literal(driver, &array_text(value)),
        value => value_to_sql_literal(driver, value, None),
    }
}

/// MySQL definitions name no database, so neither may the rows.
fn target(driver: Driver, info: &TableInfo) -> String {
    if driver == Driver::MySql {
        quote_ident(driver, &info.name)
    } else {
        quote_qualified(driver, &info.schema, &info.name)
    }
}

/// Referenced tables before the tables pointing at them. Tables in a cycle
/// keep their order at the end.
fn dependency_order(mut tables: Vec<Table>) -> Vec<Table> {
    let mut ordered: Vec<Table> = Vec::with_capacity(tables.len());
    while !tables.is_empty() {
        let ready = tables.iter().position(|table| {
            table.info.foreign_keys.iter().all(|key| {
                (key.ref_schema == table.info.schema && key.ref_table == table.info.name)
                    || !tables.iter().any(|other| {
                        other.info.schema == key.ref_schema && other.info.name == key.ref_table
                    })
            })
        });
        ordered.push(tables.remove(ready.unwrap_or(0)));
    }
    ordered
}

/// The SQL of a dump, written as its rows are read. An INSERT goes in as soon
/// as its batch is full, so no table is held in memory.
struct Script {
    /// The checksum header, then every statement.
    text: String,
    /// The statements written, so that a dump with none is still one line.
    lines: usize,
    /// The start of each INSERT of the table being read.
    head: String,
    /// Rows in the INSERT being written; it is open while this is not zero.
    batch: usize,
    /// Rows of the table being read.
    rows: usize,
}

impl Script {
    fn new() -> Script {
        Script {
            text: backup_file::sql_header(),
            lines: 0,
            head: String::new(),
            batch: 0,
            rows: 0,
        }
    }

    fn line(&mut self, statement: &str) {
        self.text.push_str(statement);
        self.text.push('\n');
        self.lines += 1;
    }

    /// Starts the rows of a table, each INSERT beginning with `head`.
    fn begin_rows(&mut self, head: String) {
        self.head = head;
        self.batch = 0;
        self.rows = 0;
    }

    /// Adds a row, given as its parenthesised values.
    fn add_row(&mut self, values: &str) {
        if self.batch == 0 {
            self.text.push_str(&self.head);
        } else {
            self.text.push_str(", ");
        }
        self.text.push_str(values);
        self.batch += 1;
        self.rows += 1;
        if self.batch == BATCH {
            self.close_insert();
        }
    }

    fn close_insert(&mut self) {
        if self.batch > 0 {
            self.text.push_str(";\n");
            self.lines += 1;
            self.batch = 0;
        }
    }

    /// Ends the rows of a table. Its sequences are moved past the rows only
    /// when it had some. Returns how many rows it had.
    fn end_rows(&mut self, sequences: &[String]) -> usize {
        self.close_insert();
        if self.rows > 0 {
            for statement in sequences {
                self.line(statement);
            }
        }
        self.rows
    }

    /// The text of the dump. A dump with no statements is one line break.
    fn finish(&mut self) -> String {
        if self.lines == 0 {
            self.text.push('\n');
        }
        std::mem::take(&mut self.text)
    }
}

fn lock(script: &Mutex<Script>) -> MutexGuard<'_, Script> {
    script.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The statements before the tables: MySQL's foreign key checks, the drops
/// and the schemas.
fn opening(driver: Driver, options: Options, tables: &[Table]) -> Vec<String> {
    let mut lines = Vec::new();
    let schema = options.mode != Mode::DataOnly;
    if driver == Driver::MySql {
        lines.push("SET FOREIGN_KEY_CHECKS = 0;".to_string());
    }
    if schema && options.drop_first {
        for table in tables.iter().rev() {
            lines.push(format!(
                "DROP TABLE IF EXISTS {};",
                target(driver, &table.info)
            ));
        }
    }
    if schema && driver != Driver::MySql {
        let mut schemas: Vec<&str> = tables.iter().map(|t| t.info.schema.as_str()).collect();
        schemas.sort_unstable();
        schemas.dedup();
        for name in schemas
            .into_iter()
            .filter(|s| !matches!(*s, "public" | "main"))
        {
            lines.push(format!(
                "CREATE SCHEMA IF NOT EXISTS {};",
                quote_ident(driver, name)
            ));
        }
    }
    lines
}

/// The statements after the rows: constraints and indexes, then the foreign
/// keys, once every table has its rows.
fn closing(driver: Driver, options: Options, tables: &[Table]) -> Vec<String> {
    let mut lines = Vec::new();
    if options.mode != Mode::DataOnly {
        lines.extend(tables.iter().flat_map(|t| t.after.iter().cloned()));
        lines.extend(tables.iter().flat_map(|t| t.foreign.iter().cloned()));
    }
    if driver == Driver::MySql {
        lines.push("SET FOREIGN_KEY_CHECKS = 1;".to_string());
    }
    lines
}

/// The `CREATE TABLE` statement of a table, as the engine writes it.
fn definition(driver: Driver, table: &Table) -> String {
    if driver != Driver::Postgres {
        return table.create.clone();
    }
    let mut parts: Vec<String> = table
        .columns
        .iter()
        .map(|c| format!("{} {}", quote_ident(driver, &c.name), c.definition))
        .collect();
    // Generated columns were collected apart.
    if !table.create.is_empty() {
        parts.push(table.create.trim_end_matches(", ").to_string());
    }
    format!(
        "CREATE TABLE {} ({});",
        target(driver, &table.info),
        parts.join(", ")
    )
}

/// The start of a table's INSERT statements.
fn insert_head(driver: Driver, table: &Table) -> String {
    let names: Vec<String> = table
        .columns
        .iter()
        .map(|c| quote_ident(driver, &c.name))
        .collect();
    // Identity columns declared ALWAYS take explicit values only so.
    let overriding = if driver == Driver::Postgres && table.columns.iter().any(|c| c.sequence) {
        " OVERRIDING SYSTEM VALUE"
    } else {
        ""
    };
    format!(
        "INSERT INTO {} ({}){overriding} VALUES ",
        target(driver, &table.info),
        names.join(", ")
    )
}

/// The statements that move a table's sequences past its rows.
fn sequences(driver: Driver, table: &Table) -> Vec<String> {
    let name = target(driver, &table.info);
    table
        .columns
        .iter()
        .filter(|c| c.sequence)
        .map(|column| {
            let quoted = quote_ident(driver, &column.name);
            format!(
                "SELECT setval(pg_get_serial_sequence({}, {}), (SELECT max({quoted}) FROM {name}));",
                string_literal(driver, &name),
                string_literal(driver, &column.name)
            )
        })
        .collect()
}

/// The read of a table, its columns in the order of `table.columns`.
fn select(driver: Driver, table: &Table) -> String {
    let names: Vec<String> = table
        .columns
        .iter()
        .map(|c| {
            let name = quote_ident(driver, &c.name);
            if c.bytes {
                format!("HEX({name}) AS {name}")
            } else if c.bits {
                format!("{name} + 0 AS {name}")
            } else {
                name
            }
        })
        .collect();
    let from = quote_qualified(driver, &table.info.schema, &table.info.name);
    format!("SELECT {} FROM {from}", names.join(", "))
}

/// A row as its parenthesised values, in the order of the columns.
fn tuple(driver: Driver, columns: &[Column], cells: &[Value]) -> String {
    let values: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| literal(driver, column, cells.get(index).unwrap_or(&Value::Null)))
        .collect();
    format!("({})", values.join(", "))
}

/// Receives the rows of one table, as the reader gives them, into the script.
fn row_sink(driver: Driver, columns: Vec<Column>, script: Arc<Mutex<Script>>) -> RowSink {
    Box::new(move |cells: &[Value]| -> Result<(), String> {
        let values = tuple(driver, &columns, cells);
        lock(&script).add_row(&values);
        Ok(())
    })
}

pub struct Backup {
    pub sql: String,
    pub tables: usize,
    pub rows: usize,
}

/// Every table of the connection with all of its rows. Each table is read on
/// its own, so concurrent writes can leave them inconsistent with each other.
/// The rows are read on one session and go into the script as they arrive.
pub async fn export(
    backend: &Backend,
    connection_id: &str,
    config: &ConnectionConfig,
    options: Options,
) -> Result<Backup, String> {
    let driver = config.driver;
    let snapshot = snapshot::load(backend, connection_id, driver, MAX_TABLES).await?;
    if snapshot.truncated {
        return Err(format!(
            "more than {MAX_TABLES} tables; use the native tools"
        ));
    }
    let mut tables = Vec::new();
    for info in snapshot.tables {
        // A MySQL "schema" is a database: stay in the connected one.
        if driver == Driver::MySql && !config.database.is_empty() && info.schema != config.database
        {
            continue;
        }
        let mut table = Table {
            info,
            ..Table::default()
        };
        describe(backend, connection_id, driver, &mut table).await?;
        tables.push(table);
    }
    let tables = dependency_order(tables);
    let session = service::dump_session(backend, connection_id).await?;
    let script = Arc::new(Mutex::new(Script::new()));
    for statement in opening(driver, options, &tables) {
        lock(&script).line(&statement);
    }
    let mut rows = 0;
    for table in &tables {
        if options.mode != Mode::DataOnly {
            lock(&script).line(&definition(driver, table));
        }
        if options.mode != Mode::SchemaOnly {
            lock(&script).begin_rows(insert_head(driver, table));
            let sink = row_sink(driver, table.columns.clone(), script.clone());
            session
                .export_rows(&select(driver, table), RowWriter::sink(sink))
                .await?;
            rows += lock(&script).end_rows(&sequences(driver, table));
        }
    }
    for statement in closing(driver, options, &tables) {
        lock(&script).line(&statement);
    }
    let mut sql = lock(&script).finish();
    backup_file::seal_sql_in_place(&mut sql);
    Ok(Backup {
        sql,
        tables: tables.len(),
        rows,
    })
}

/// The engine name a JSON backup carries.
fn engine(driver: Driver) -> &'static str {
    match driver {
        Driver::Redis => "redis",
        _ => "mongodb",
    }
}

fn database(config: &ConnectionConfig) -> Result<&str, String> {
    if config.driver == Driver::MongoDb && config.database.is_empty() {
        return Err("Set a database on the connection first".to_string());
    }
    Ok(&config.database)
}

/// A MongoDB or Redis database as a JSON file; `rows` counts documents or keys.
pub async fn export_json(backend: &Backend, config: &ConnectionConfig) -> Result<Backup, String> {
    let objects = service::dump(backend, &config.id, database(config)?).await?;
    let (tables, rows) = match config.driver {
        Driver::Redis => (objects.len(), objects.len()),
        _ => (
            objects.len(),
            objects
                .iter()
                .filter_map(|o| o["documents"].as_array())
                .map(Vec::len)
                .sum(),
        ),
    };
    let created = chrono::Utc::now().timestamp_millis();
    Ok(Backup {
        sql: backup_file::snapshot(engine(config.driver), &config.database, created, objects),
        tables,
        rows,
    })
}

/// The objects of a JSON backup made from the same kind of database.
pub fn open_json(driver: Driver, text: &str) -> Result<Vec<Value>, Problem> {
    let (from, objects) = backup_file::open_snapshot(text)?;
    if from != engine(driver) {
        return Err(Problem::Engine);
    }
    if objects.is_empty() {
        return Err(Problem::Empty);
    }
    Ok(objects)
}

pub async fn restore_json(
    backend: &Backend,
    config: &ConnectionConfig,
    objects: &[Value],
    overwrite: bool,
) -> Result<(u64, u64), String> {
    service::restore_dump(backend, &config.id, database(config)?, objects, overwrite).await
}

/// The statements of a backup file, and whether any of them drops something.
pub fn plan_restore(driver: Driver, sql: &str) -> (Vec<String>, bool) {
    let statements = split_sql_statements(driver, sql);
    let drops = statements.iter().any(|statement| {
        statement
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case("drop") || word.eq_ignore_ascii_case("truncate"))
    });
    (statements, drops)
}

/// Runs the statements in one transaction and returns how many ran. MySQL
/// commits table changes at once, so a failure there can leave a partial
/// restore.
pub async fn restore(
    backend: &Backend,
    connection_id: &str,
    driver: Driver,
    statements: &[String],
) -> Result<usize, String> {
    let reply = service::query_transaction(backend, connection_id, statements).await;
    if reply["ok"].as_bool() == Some(true) {
        return Ok(statements.len());
    }
    if driver == Driver::MySql {
        // The script may have stopped before turning the checks back on.
        service::query_run(backend, connection_id, "SET FOREIGN_KEY_CHECKS = 1").await;
    }
    Err(reply["error"]
        .as_str()
        .unwrap_or("unknown error")
        .to_string())
}

fn cli(
    config: &ConnectionConfig,
    binary: &str,
    mut args: Vec<String>,
) -> Result<NativeCliRequest, String> {
    if config.driver != Driver::Postgres {
        return Err("pg_dump needs a PostgreSQL connection".to_string());
    }
    if config.ssh_enabled {
        return Err("the PostgreSQL tools cannot use the SSH tunnel".to_string());
    }
    let mut all = vec![
        "--no-password".to_string(),
        format!("--host={}", config.host),
        format!("--port={}", config.port),
        format!("--username={}", config.user),
    ];
    all.append(&mut args);
    let mut env = BTreeMap::new();
    // The database goes in PGDATABASE, which is read as a plain name. As a
    // positional or --dbname argument, a value such as "host=evil" would be
    // read as a connection string and send the password to another machine.
    if config.database.contains(['=', '\0', '\n']) || config.database.contains("://") {
        return Err("the database name cannot be used with the PostgreSQL tools".to_string());
    }
    env.insert("PGDATABASE".to_string(), config.database.clone());
    // pg_restore will not read the database from the environment: it needs
    // -d. The name has passed the check above, so it is a plain name here.
    if binary == "pg_restore" {
        all.push(format!("--dbname={}", config.database));
    }
    if config.ssl.as_ref().is_some_and(|ssl| ssl.is_enabled()) {
        let mode = if config.ssl_mode.is_empty() {
            "require"
        } else {
            config.ssl_mode.as_str()
        };
        env.insert("PGSSLMODE".to_string(), mode.to_string());
    }
    Ok(NativeCliRequest {
        binary: binary.to_string(),
        args: all,
        env,
        timeout_ms: Some(600_000),
        password: (!config.password.is_empty()).then(|| config.password.clone()),
    })
}

async fn run(request: NativeCliRequest) -> Result<(), String> {
    let result = run_native_db_cli(request).await?;
    if result.ok {
        Ok(())
    } else {
        Err(result.stderr.trim().to_string())
    }
}

/// A complete custom-format dump written by `pg_dump`.
pub async fn pg_dump(config: &ConnectionConfig, path: &str) -> Result<(), String> {
    let args = vec!["--format=custom".to_string(), format!("--file={path}")];
    run(cli(config, "pg_dump", args)?).await?;
    // pg_dump creates the file with the usual permissions; a dump holds the data.
    crate::core::security::files::restrict(std::path::Path::new(path))
        .map_err(|error| error.to_string())
}

/// Restores a `pg_dump` file in one transaction. `drop_first` removes the
/// objects the dump contains before creating them.
pub async fn pg_restore(
    config: &ConnectionConfig,
    path: &str,
    drop_first: bool,
) -> Result<(), String> {
    let mut args = vec!["--single-transaction".to_string()];
    if drop_first {
        args.extend(["--clean".to_string(), "--if-exists".to_string()]);
    }
    args.push(path.to_string());
    run(cli(config, "pg_restore", args)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::snapshot::ForeignKey;
    use crate::core::storage::store::Store;
    use serde_json::json;

    async fn connect(tag: &str, config: &ConnectionConfig) -> Backend {
        let path = std::env::temp_dir().join(format!("flashdb-{tag}-{}.json", std::process::id()));
        let backend = Backend::new(Store::open(path).expect("store"));
        backend
            .store
            .set("connections", json!([config]))
            .expect("save profile");
        let reply = service::connection_connect(&backend, &config.id).await;
        assert_eq!(reply["ok"], true, "{reply}");
        backend
    }

    async fn run_all(backend: &Backend, id: &str, statements: &[&str]) {
        for sql in statements {
            let reply = service::query_run(backend, id, sql).await;
            assert_eq!(reply["ok"], true, "{sql}: {reply}");
        }
    }

    fn table(name: &str, references: &[&str]) -> Table {
        Table {
            info: TableInfo {
                name: name.to_string(),
                foreign_keys: references
                    .iter()
                    .map(|target| ForeignKey {
                        ref_table: target.to_string(),
                        ..ForeignKey::default()
                    })
                    .collect(),
                ..TableInfo::default()
            },
            ..Table::default()
        }
    }

    #[test]
    fn referenced_tables_come_first_and_cycles_do_not_hang() {
        let ordered = dependency_order(vec![
            table("items", &["orders"]),
            table("orders", &["orders", "users"]),
            table("users", &[]),
            table("a", &["b"]),
            table("b", &["a"]),
        ]);
        let names: Vec<&str> = ordered.iter().map(|t| t.info.name.as_str()).collect();
        assert_eq!(names, ["users", "orders", "items", "a", "b"]);
    }

    #[test]
    fn arrays_and_json_are_written_for_their_columns() {
        let array = Column {
            array: true,
            ..Column::default()
        };
        assert_eq!(
            literal(Driver::Postgres, &array, &json!(["a b", null, "q\"'"])),
            r#"'{"a b",NULL,"q\"''"}'"#
        );
        let document = Column {
            json: true,
            ..Column::default()
        };
        assert_eq!(
            literal(Driver::Postgres, &document, &json!("x")),
            r#"'"x"'"#
        );
    }

    #[test]
    fn rows_fill_insert_batches_and_seal_as_one_text() {
        let mut script = Script::new();
        script.begin_rows("INSERT INTO t (id) VALUES ".to_string());
        for id in 0..=BATCH {
            script.add_row(&format!("({id})"));
        }
        let sequences = ["SELECT setval('t_id_seq', 101);".to_string()];
        assert_eq!(script.end_rows(&sequences), BATCH + 1);
        let mut sql = script.finish();
        backup_file::seal_sql_in_place(&mut sql);
        assert_eq!(backup_file::verify_sql(&sql), Some(true));
        let body: Vec<&str> = sql.lines().skip(1).collect();
        assert_eq!(body.len(), 3);
        assert!(body[0].starts_with("INSERT INTO t (id) VALUES (0), (1), "));
        assert!(body[0].ends_with("(99);"));
        assert_eq!(body[1], "INSERT INTO t (id) VALUES (100);");
        assert_eq!(body[2], "SELECT setval('t_id_seq', 101);");
    }

    #[test]
    fn a_dump_with_no_statements_is_one_line_break() {
        let mut sql = Script::new().finish();
        backup_file::seal_sql_in_place(&mut sql);
        assert_eq!(backup_file::verify_sql(&sql), Some(true));
        assert!(sql.ends_with("\n\n"));
    }

    #[test]
    fn restore_plans_flag_drops() {
        assert!(plan_restore(Driver::Postgres, "drop table t; select 1").1);
        assert!(!plan_restore(Driver::Postgres, "select dropped from t").1);
    }

    #[tokio::test]
    async fn duckdb_backup_restores_into_an_empty_database() {
        let config = |id: &str| ConnectionConfig {
            id: id.to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..ConnectionConfig::default()
        };
        let source = connect("duck-a", &config("a")).await;
        run_all(
            &source,
            "a",
            &[
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name VARCHAR DEFAULT 'x')",
                "INSERT INTO users VALUES (1, 'O''Neil'), (2, NULL), (3, 'C:\\')",
            ],
        )
        .await;
        let backup = export(&source, "a", &config("a"), Options::default())
            .await
            .expect("backup");
        assert_eq!((backup.tables, backup.rows), (1, 3));

        let copy = connect("duck-b", &config("b")).await;
        let (statements, drops) = plan_restore(Driver::DuckDb, &backup.sql);
        assert!(!drops);
        restore(&copy, "b", Driver::DuckDb, &statements)
            .await
            .expect("restore");
        let rows = query(&copy, "b", "SELECT id, name FROM users ORDER BY id")
            .await
            .expect("rows");
        assert_eq!(rows[0]["name"], "O'Neil");
        assert_eq!(rows[2]["name"], "C:\\");
    }

    /// Set `FLASHDB_TEST_PG` to a server (password `test`, database `shop`).
    #[tokio::test]
    #[ignore = "needs a PostgreSQL server and its client tools"]
    async fn postgres_round_trip_keeps_types_constraints_and_sequences() {
        let config = ConnectionConfig {
            id: "pg".to_string(),
            host: std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG"),
            user: "postgres".to_string(),
            password: "test".to_string(),
            database: "shop".to_string(),
            ..ConnectionConfig::default()
        };
        let admin = connect("pg-admin", &config).await;
        run_all(
            &admin,
            "pg",
            &[
                "DROP DATABASE IF EXISTS flashdb_copy",
                "CREATE DATABASE flashdb_copy",
            ],
        )
        .await;
        let mut from = config.clone();
        from.database = "flashdb_copy".to_string();
        let backend = connect("pg-backup", &from).await;
        run_all(
            &backend,
            "pg",
            &[
                "CREATE SCHEMA s",
                "CREATE TABLE s.users (id serial PRIMARY KEY, n bigint GENERATED ALWAYS AS IDENTITY, \
                 tags text[], doc jsonb, price numeric(10,2), raw bytea, at timestamptz DEFAULT now(), \
                 path text UNIQUE, twice int GENERATED ALWAYS AS (id * 2) STORED, CHECK (price > 0))",
                "CREATE TABLE s.orders (id int PRIMARY KEY, user_id int REFERENCES s.users (id))",
                "CREATE INDEX orders_user ON s.orders (user_id)",
                "INSERT INTO s.users (tags, doc, price, raw, path) VALUES \
                 ('{\"a b\",NULL}', '\"text\"', 9.50, '\\x00ff', 'C:\\')",
                "INSERT INTO s.orders VALUES (1, 1)",
            ],
        )
        .await;
        let options = Options {
            drop_first: true,
            ..Options::default()
        };
        let backup = export(&backend, "pg", &from, options)
            .await
            .expect("backup");
        let select = "SELECT id, n, tags, doc, price, raw, at, path, twice FROM s.users";
        let before = query(&backend, "pg", select).await.expect("before");

        // Over the same data: everything is dropped and created again.
        let (statements, drops) = plan_restore(Driver::Postgres, &backup.sql);
        assert!(drops);
        restore(&backend, "pg", Driver::Postgres, &statements)
            .await
            .unwrap_or_else(|error| panic!("{error}\n{}", backup.sql));
        assert_eq!(query(&backend, "pg", select).await.expect("after"), before);
        // The sequences moved on, and the constraints and indexes are back.
        run_all(
            &backend,
            "pg",
            &["INSERT INTO s.users (path) VALUES ('next')"],
        )
        .await;
        let again = export(&backend, "pg", &from, options).await.expect("again");
        for part in [
            "FOREIGN KEY (user_id) REFERENCES s.users(id)",
            "CREATE INDEX orders_user",
            "CHECK ",
            "UNIQUE (path)",
        ] {
            assert!(again.sql.contains(part), "{part} missing:\n{}", again.sql);
        }

        let dump = std::env::temp_dir().join(format!("flashdb-{}.dump", std::process::id()));
        let dump = dump.to_str().expect("utf-8 path");
        pg_dump(&from, dump).await.expect("pg_dump");
        pg_restore(&from, dump, true).await.expect("pg_restore");
        let _ = std::fs::remove_file(dump);
        drop(backend);
        run_all(&admin, "pg", &["DROP DATABASE flashdb_copy WITH (FORCE)"]).await;
    }

    /// Set `FLASHDB_TEST_MYSQL` to a server with user `flash`, password
    /// `test` and database `shop`.
    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn mysql_round_trip_keeps_rows_keys_and_indexes() {
        let config = ConnectionConfig {
            id: "my".to_string(),
            driver: Driver::MySql,
            host: std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL"),
            port: 3306,
            user: "flash".to_string(),
            password: "test".to_string(),
            database: "shop".to_string(),
            ..ConnectionConfig::default()
        };
        let backend = connect("mysql", &config).await;
        run_all(
            &backend,
            "my",
            &[
                "DROP TABLE IF EXISTS orders",
                "DROP TABLE IF EXISTS users",
                "CREATE TABLE users (id int AUTO_INCREMENT PRIMARY KEY, price decimal(10,2), \
                 raw varbinary(8), at datetime(3), doc json, path varchar(20) UNIQUE, \
                 flag bit(3), born date, spent time, twice decimal(10,2) AS (price * 2) STORED)",
                "CREATE TABLE orders (id int PRIMARY KEY, user_id int, \
                 FOREIGN KEY (user_id) REFERENCES users (id))",
                "INSERT INTO users (price, raw, at, doc, path, flag, born, spent) VALUES \
                 (9.50, x'00ff27', '2026-01-02 03:04:05.678', '{\"a\":\"b\"}', 'C:\\\\', \
                 b'101', '2026-01-02', '-12:30:00')",
                "INSERT INTO orders VALUES (1, 1)",
            ],
        )
        .await;
        let select = "SELECT id, price, hex(raw) AS raw, at, doc, path, flag + 0 AS flag, born, \
                      spent, twice FROM users";
        let before = query(&backend, "my", select).await.expect("before");

        let snapshot = snapshot::load(&backend, "my", Driver::MySql, 1000)
            .await
            .expect("snapshot");
        let orders = snapshot
            .tables
            .iter()
            .find(|t| t.schema == "shop" && t.name == "orders")
            .expect("orders");
        assert_eq!(orders.primary_key, ["id"]);
        assert_eq!(orders.foreign_keys.len(), 1);
        assert!(orders.indexed.iter().any(|c| c == "user_id"));

        let options = Options {
            drop_first: true,
            ..Options::default()
        };
        let backup = export(&backend, "my", &config, options)
            .await
            .expect("backup");
        let (statements, _) = plan_restore(Driver::MySql, &backup.sql);
        restore(&backend, "my", Driver::MySql, &statements)
            .await
            .unwrap_or_else(|error| panic!("{error}\n{}", backup.sql));
        let after = query(&backend, "my", select).await.expect("after");
        assert_eq!(after, before, "{}", backup.sql);
        run_all(&backend, "my", &["DROP TABLE orders", "DROP TABLE users"]).await;
    }

    /// The chat mode's unreviewed scripts must not be able to write. Runs
    /// against DuckDB always, and against the servers that are configured.
    #[tokio::test]
    async fn read_only_runs_cannot_write() {
        let mut servers = vec![ConnectionConfig {
            id: "ro".to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..ConnectionConfig::default()
        }];
        for (variable, driver, port, user) in [
            ("FLASHDB_TEST_PG", Driver::Postgres, 5432, "postgres"),
            ("FLASHDB_TEST_MYSQL", Driver::MySql, 3306, "flash"),
        ] {
            if let Ok(host) = std::env::var(variable) {
                servers.push(ConnectionConfig {
                    id: "ro".to_string(),
                    driver,
                    host,
                    port,
                    user: user.to_string(),
                    password: "test".to_string(),
                    database: "shop".to_string(),
                    ..ConnectionConfig::default()
                });
            }
        }
        for config in servers {
            let backend = connect("ro", &config).await;
            let store = serde_json::to_value([&config]).unwrap();
            backend.store.set("connections", store).unwrap();
            run_all(
                &backend,
                "ro",
                &[
                    "DROP TABLE IF EXISTS ro_probe",
                    "CREATE TABLE ro_probe (n int)",
                ],
            )
            .await;
            let read = service::query_read_only(&backend, "ro", "SELECT 1 AS n").await;
            assert_eq!(read["ok"], true, "{read}");
            let write =
                service::query_read_only(&backend, "ro", "INSERT INTO ro_probe VALUES (1)").await;
            assert_eq!(write["ok"], false, "{:?} wrote", config.driver);
            let rows = query(&backend, "ro", "SELECT * FROM ro_probe").await;
            assert!(rows.expect("probe").is_empty());
            run_all(&backend, "ro", &["DROP TABLE ro_probe"]).await;
        }
    }

    /// Set `FLASHDB_TEST_MONGO` and `FLASHDB_TEST_REDIS` to servers without
    /// authentication.
    #[tokio::test]
    #[ignore = "needs MongoDB and Redis servers"]
    async fn json_backups_restore_what_was_deleted() {
        let server = |id: &str, driver, variable: &str, port, database: &str| ConnectionConfig {
            id: id.to_string(),
            driver,
            host: std::env::var(variable).expect(variable),
            port,
            database: database.to_string(),
            ..ConnectionConfig::default()
        };

        let config = server(
            "mo",
            Driver::MongoDb,
            "FLASHDB_TEST_MONGO",
            27017,
            "flashdb_test",
        );
        let backend = connect("mongo", &config).await;
        let run = |command: Value| service::mongo_command(&backend, "mo", "flashdb_test", command);
        run(serde_json::json!({ "dropDatabase": 1 })).await;
        for command in [
            serde_json::json!({ "insert": "t", "documents": [
                { "_id": 1, "big": { "$numberLong": "9007199254740993" },
                  "at": { "$date": { "$numberLong": "86400000" } },
                  "half": { "$numberDouble": "1.0" } }
            ] }),
            serde_json::json!({ "createIndexes": "t", "indexes": [
                { "key": { "at": 1 }, "name": "at_1", "unique": true }
            ] }),
        ] {
            let reply = run(command).await;
            assert_eq!(reply["ok"], true, "{reply}");
        }
        let before = service::dump(&backend, "mo", "flashdb_test").await.unwrap();
        let file = export_json(&backend, &config).await.expect("backup").sql;
        run(serde_json::json!({ "dropDatabase": 1 })).await;
        let objects = open_json(Driver::MongoDb, &file).expect("readable");
        assert_eq!(
            restore_json(&backend, &config, &objects, false).await,
            Ok((1, 0))
        );
        assert_eq!(
            service::dump(&backend, "mo", "flashdb_test").await.unwrap(),
            before
        );
        // A second restore leaves what is there.
        assert_eq!(
            restore_json(&backend, &config, &objects, false).await,
            Ok((0, 1))
        );
        run(serde_json::json!({ "dropDatabase": 1 })).await;

        let config = server("re", Driver::Redis, "FLASHDB_TEST_REDIS", 6379, "7");
        let backend = connect("redis", &config).await;
        run_all(
            &backend,
            "re",
            &["FLUSHDB", "SET a hello", "HSET h f v", "EXPIRE h 1000"],
        )
        .await;
        let file = export_json(&backend, &config).await.expect("backup").sql;
        run_all(&backend, "re", &["FLUSHDB"]).await;
        let objects = open_json(Driver::Redis, &file).expect("readable");
        assert_eq!(open_json(Driver::MongoDb, &file), Err(Problem::Engine));
        assert_eq!(
            restore_json(&backend, &config, &objects, false).await,
            Ok((2, 0))
        );
        assert_eq!(
            restore_json(&backend, &config, &objects, false).await,
            Ok((0, 2))
        );
        let value = service::query_run(&backend, "re", "HGET h f").await;
        assert_eq!(value["ok"], true, "{value}");
        assert!(value["rows"].to_string().contains('v'), "{value}");
        run_all(&backend, "re", &["FLUSHDB"]).await;
    }
}

#[cfg(test)]
mod pg_tool_target_tests {
    use super::*;

    #[test]
    fn the_database_is_passed_as_a_plain_name_never_as_a_connection_string() {
        let mut config = ConnectionConfig {
            driver: Driver::Postgres,
            host: "db.example".to_string(),
            database: "shop".to_string(),
            ..ConnectionConfig::default()
        };
        let request = cli(&config, "pg_dump", Vec::new()).expect("plain name");
        assert_eq!(
            request.env.get("PGDATABASE").map(String::as_str),
            Some("shop")
        );
        assert!(!request.args.iter().any(|arg| arg.starts_with("--dbname")));
        config.database = "host=attacker.example".to_string();
        assert!(cli(&config, "pg_dump", Vec::new()).is_err());
    }
}

#[cfg(test)]
mod pg_restore_target_tests {
    use super::*;

    #[test]
    fn pg_restore_gets_the_plain_name_with_dbname() {
        let config = ConnectionConfig {
            driver: Driver::Postgres,
            host: "db.example".to_string(),
            database: "shop".to_string(),
            ..ConnectionConfig::default()
        };
        let request = cli(&config, "pg_restore", vec!["x.dump".into()]).expect("plain");
        assert!(request.args.iter().any(|arg| arg == "--dbname=shop"));
        let dump = cli(&config, "pg_dump", Vec::new()).expect("plain");
        assert!(!dump.args.iter().any(|arg| arg.starts_with("--dbname")));
    }
}
