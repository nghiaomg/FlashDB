//! The rows a write is about to change are backed up before it runs, and can
//! be put back from the backup. See [`crate::core::backup`] for the file.

use super::{Backend, active_connection, connection_of, fail, open_session, with_cancellation};
use crate::core::backup::seal::Opener;
use crate::core::backup::{self, Entry, Kind, restore};
use crate::core::engine::drivers::Conn;
use crate::core::export::RowWriter;
use crate::core::model::driver::Driver;
use crate::core::model::workspace::now_millis;
use crate::core::sql::dry_run::{self, Plan};
use crate::core::sql::split::split_sql_statements;
use crate::core::storage::prefs;
use serde_json::{Map, Value, json};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

/// The preference that turns backups on.
pub const FLAG: &str = "preferences.backupBeforeRun";

pub(super) const NO_KEYCHAIN: &str = "Backups need the system keychain to hold their key. Turn off \"Always backup before run query\" or make the keychain available.";
pub(super) const ONE_AT_A_TIME: &str = "Run one statement at a time while \"Always backup before run query\" is on: a script can change the same rows in several steps, and each step needs a backup of its own.";
pub(super) const UNSEEN: &str = "This statement changes rows in a way the backup cannot read (a MERGE, REPLACE, an upsert, or a WITH that writes). Turn off \"Always backup before run query\" to run it.";
pub(super) const COMPLEX: &str = "This statement reads its rows through a join, ORDER BY, LIMIT or similar, so its rows cannot be backed up. Rewrite it with a plain WHERE, or turn off \"Always backup before run query\".";
pub(super) const NO_KEY: &str = "An UPDATE can only be backed up when its table has a primary key, because a restore finds each row by its key.";

/// Backs up the rows `statement` is about to change, when the preference is on.
/// `Some` is the reply to give instead of running the statement: the backup
/// failed or the statement cannot be backed up, so nothing ran.
pub async fn before_run(
    backend: &Backend,
    run_key: &str,
    session: &str,
    statement: &str,
) -> Option<Value> {
    if !prefs::flag(&backend.store, FLAG) {
        return None;
    }
    let conn = match active_connection(backend, session).await {
        Ok(conn) => conn,
        Err(error) => return Some(error),
    };
    let driver = conn.driver();
    // Document and key-value engines have no statements to read rows from.
    if !driver.is_sql() {
        return None;
    }
    let plan = match check(driver, statement) {
        Ok(Some(plan)) => plan,
        Ok(None) => return None,
        Err(reason) => return Some(fail(reason)),
    };
    let key = match key_of(backend) {
        Ok(key) => key,
        Err(error) => return Some(fail(error)),
    };
    let dir = backup::dir(&backend.store);
    let connection_id = connection_of(session).to_string();
    let sql = statement.trim().to_string();
    let work = async {
        let made = make(&conn, &connection_id, &plan, &sql, &key, &dir, now_millis()).await;
        match made {
            Ok(entry) => {
                let id = entry.id.clone();
                let rows = entry.rows;
                for old in prefs::push_backup(&backend.store, entry) {
                    let _ = fs::remove_file(backup::file_of(&dir, &old.id));
                }
                json!({ "ok": true, "id": id, "rows": rows })
            }
            Err(error) => fail(error),
        }
    };
    let reply = with_cancellation(backend, run_key, work).await;
    match reply["ok"].as_bool() {
        Some(true) => None,
        _ => Some(reply),
    }
}

/// What the statement needs: a plan that backs its rows up, nothing, or a refusal.
pub(super) fn check(driver: Driver, statement: &str) -> Result<Option<Plan>, String> {
    let statements = split_sql_statements(driver, statement);
    if statements.len() > 1 {
        let writes = statements
            .iter()
            .any(|one| dry_run::plan(driver, one).is_some_and(|plan| !plan.insert));
        return match writes {
            true => Err(ONE_AT_A_TIME.to_string()),
            false => Ok(None),
        };
    }
    if changes_unseen(statement) {
        return Err(UNSEEN.to_string());
    }
    let Some(plan) = dry_run::plan(driver, statement) else {
        return Ok(None);
    };
    // Inserts are not backed up: undoing one is a delete, not a restore.
    if plan.insert {
        return Ok(None);
    }
    if plan.source.is_none() {
        return Err(COMPLEX.to_string());
    }
    Ok(Some(plan))
}

/// A statement whose effect on rows the planner does not follow.
fn changes_unseen(statement: &str) -> bool {
    let lower = statement.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect();
    let first = words.first().copied().unwrap_or_default();
    let writes_in_with = first == "with"
        && words
            .iter()
            .any(|word| matches!(*word, "insert" | "update" | "delete" | "merge"));
    matches!(first, "merge" | "replace" | "upsert")
        || writes_in_with
        || lower.contains("on conflict")
        || lower.contains("on duplicate key")
}

/// Writes the rows `plan` changes into a new backup in `dir`, and describes it.
/// Nothing is recorded when this fails, and no file is left behind.
pub async fn make(
    conn: &Conn,
    connection_id: &str,
    plan: &Plan,
    sql: &str,
    key: &[u8; 32],
    dir: &Path,
    created_ms: i64,
) -> Result<Entry, String> {
    let kind = match plan.update {
        true => Kind::Update,
        false => Kind::Delete,
    };
    let (schema, table) = plan.table.clone().ok_or(
        "The table this statement changes can't be told apart, so its rows can't be backed up",
    )?;
    let source = plan.source.as_deref().ok_or_else(|| COMPLEX.to_string())?;
    let primary_key = match kind {
        Kind::Update => {
            let keys = primary_key(conn, schema.as_deref(), &table).await?;
            // `ctid` moves when a row is updated, so it cannot find the row again.
            if keys.is_empty() || keys.iter().any(|key| key == "ctid") {
                return Err(NO_KEY.to_string());
            }
            keys
        }
        Kind::Delete => Vec::new(),
    };
    fs::create_dir_all(dir).map_err(|error| format!("The backup folder can't be made: {error}"))?;
    let id = backup::new_id(created_ms)?;
    let path = backup::file_of(dir, &id);
    let writer = RowWriter::create_backup(&path, key, Arc::new(AtomicU64::new(0)))?;
    let rows = match conn.export_rows(source, writer).await {
        Ok(rows) => rows,
        Err(error) => {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
    };
    let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    Ok(Entry {
        id,
        connection_id: connection_id.to_string(),
        driver: conn.driver(),
        sql: sql.to_string(),
        kind,
        schema,
        table,
        primary_key,
        rows,
        bytes,
        created_ms,
    })
}

/// The key columns of a table, in key order. An unqualified table is looked up
/// in the schema the connection is using.
async fn primary_key(
    conn: &Conn,
    schema: Option<&str>,
    table: &str,
) -> Result<Vec<String>, String> {
    let schema = match schema {
        Some(schema) => schema.to_string(),
        None => current_schema(conn).await?,
    };
    let rows = conn.primary_keys(&schema, table).await?;
    Ok(rows
        .iter()
        .filter_map(|row| row.get("column_name")?.as_str().map(str::to_string))
        .collect())
}

async fn current_schema(conn: &Conn) -> Result<String, String> {
    let sql = match conn.driver() {
        Driver::Postgres => "SELECT current_schema() AS name",
        Driver::MySql => "SELECT DATABASE() AS name",
        // SQLite and DuckDB keep their tables in `main` unless attached.
        _ => return Ok("main".to_string()),
    };
    conn.run_query(sql)
        .await?
        .rows
        .first()
        .and_then(|row| row.get("name")?.as_str().map(str::to_string))
        .ok_or_else(|| "The current schema can't be read".to_string())
}

fn key_of(backend: &Backend) -> Result<[u8; 32], String> {
    let vault = backend.store.vault().ok_or(NO_KEYCHAIN)?;
    backup::key(vault)
}

/// Puts the rows of a backup back, in one transaction on a session of its own.
/// Nothing is changed unless every row goes back.
pub async fn restore(backend: &Backend, id: &str) -> Value {
    let Some(entry) = prefs::backups(&backend.store)
        .into_iter()
        .find(|entry| entry.id == id)
    else {
        return fail("That backup is gone");
    };
    let key = match key_of(backend) {
        Ok(key) => key,
        Err(error) => return fail(error),
    };
    let path = backup::file_of(&backup::dir(&backend.store), id);
    let conn = match open_session(backend, &entry.connection_id).await {
        Ok(conn) => conn,
        Err(error) => return fail(error),
    };
    match restore_into(&conn, &entry, &key, &path).await {
        Ok(rows) => json!({ "ok": true, "rows": rows }),
        Err(error) => fail(error),
    }
}

/// Restores the rows of the backup file at `path` through `conn`.
pub async fn restore_into(
    conn: &Conn,
    entry: &Entry,
    key: &[u8; 32],
    path: &Path,
) -> Result<u64, String> {
    let file = File::open(path).map_err(|_| "The backup file is missing".to_string())?;
    let mut lines = BufReader::new(Opener::new(file, key)?).lines();
    // The first line names the columns; every line after it is one row.
    lines
        .next()
        .ok_or("The backup is empty")?
        .map_err(|error| error.to_string())?;
    conn.run_control("BEGIN").await?;
    match apply_rows(conn, entry, lines).await {
        Ok(rows) => {
            conn.run_control("COMMIT").await?;
            Ok(rows)
        }
        Err(error) => {
            let _ = conn.run_control("ROLLBACK").await;
            Err(error)
        }
    }
}

async fn apply_rows(
    conn: &Conn,
    entry: &Entry,
    lines: impl Iterator<Item = io::Result<String>>,
) -> Result<u64, String> {
    let mut count = 0u64;
    let mut batch: Vec<Map<String, Value>> = Vec::new();
    for line in lines {
        let line = line.map_err(|error| error.to_string())?;
        let row: Map<String, Value> =
            serde_json::from_str(&line).map_err(|_| "The backup is damaged".to_string())?;
        count += 1;
        match entry.kind {
            Kind::Update => run_all(conn, entry, std::slice::from_ref(&row)).await?,
            Kind::Delete => {
                batch.push(row);
                if batch.len() == restore::INSERT_BATCH {
                    run_all(conn, entry, &batch).await?;
                    batch.clear();
                }
            }
        }
    }
    if !batch.is_empty() {
        run_all(conn, entry, &batch).await?;
    }
    Ok(count)
}

async fn run_all(conn: &Conn, entry: &Entry, rows: &[Map<String, Value>]) -> Result<(), String> {
    for sql in restore::statements(entry.driver, entry, rows)? {
        conn.run_control(&sql).await?;
    }
    Ok(())
}

/// Removes a backup and its file.
pub fn delete(backend: &Backend, id: &str) -> Value {
    let path = backup::file_of(&backup::dir(&backend.store), id);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return fail(format!("The backup file can't be removed: {error}")),
    }
    prefs::remove_backup(&backend.store, id);
    json!({ "ok": true })
}
