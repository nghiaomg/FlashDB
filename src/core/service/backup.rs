//! The rows a write is about to change are backed up before it runs, and can
//! be put back from the backup. See [`crate::core::backup`] for the file.

use super::{
    Backend, active_connection, connection_of, effective_config, fail, open_session,
    with_cancellation,
};
use crate::core::backup::seal::Opener;
use crate::core::backup::{self, Entry, Kind, restore};
use crate::core::engine::drivers::Conn;
use crate::core::export::RowWriter;
use crate::core::model::activity;
use crate::core::model::driver::Driver;
use crate::core::model::workspace::now_millis;
use crate::core::sql::dry_run::{self, Plan};
use crate::core::sql::lexer::{Kind as Token, tokenize};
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

/// The most rows one backup may hold. A larger write is refused, not backed up.
pub(super) const MAX_ROWS: u64 = 1_000_000;

pub(super) const NO_KEYCHAIN: &str = "Backups need the system keychain to hold their key. Turn off \"Always backup before run query\" or make the keychain available.";
pub(super) const ONE_AT_A_TIME: &str = "Run one statement at a time while \"Always backup before run query\" is on: a script can change the same rows in several steps, and each step needs a backup of its own.";
pub(super) const UNSEEN: &str = "This statement changes rows in a way the backup cannot read (a MERGE, REPLACE, an upsert, a TRUNCATE or DROP, or a WITH that writes). Turn off \"Always backup before run query\" to run it.";
pub(super) const COMPLEX: &str = "This statement reads its rows through a join, ORDER BY, LIMIT or similar, so its rows cannot be backed up. Rewrite it with a plain WHERE, or turn off \"Always backup before run query\".";
pub(super) const NO_KEY: &str = "An UPDATE can only be backed up when its table has a primary key, because a restore finds each row by its key.";
pub(super) const KEY_CHANGE: &str = "This UPDATE changes a primary key column, so a restore could not find its rows again. Turn off \"Always backup before run query\" to run it.";

fn too_many_rows() -> String {
    format!(
        "This statement would change more than {MAX_ROWS} rows, which is too many to back up. Narrow its WHERE clause, or turn off \"Always backup before run query\"."
    )
}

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
    let database = effective_config(backend, session)
        .await
        .map(|config| config.database)
        .unwrap_or_default();
    let dir = backup::dir(&backend.store);
    let connection_id = connection_of(session).to_string();
    let sql = statement.trim().to_string();
    let work = async {
        let made = make(&conn, &connection_id, &database, &plan, &sql, &key, &dir).await;
        match made {
            Ok(entry) => {
                let id = entry.id.clone();
                let rows = entry.rows;
                match prefs::push_backup(&backend.store, entry) {
                    Ok(dropped) => {
                        for old in dropped {
                            let _ = fs::remove_file(backup::file_of(&dir, &old.id));
                        }
                        json!({ "ok": true, "id": id, "rows": rows })
                    }
                    Err(error) => {
                        // Not recorded, so the file is of no use; the statement does not run.
                        let _ = fs::remove_file(backup::file_of(&dir, &id));
                        fail(error)
                    }
                }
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
        // Every statement is checked, including those the planner cannot read.
        let mut writes = false;
        for one in &statements {
            if changes_unseen(driver, one) {
                return Err(UNSEEN.to_string());
            }
            match dry_run::plan(driver, one) {
                Some(plan) => writes |= !plan.insert,
                None if writes_rows(driver, one) => return Err(UNSEEN.to_string()),
                None => {}
            }
        }
        return match writes {
            true => Err(ONE_AT_A_TIME.to_string()),
            false => Ok(None),
        };
    }
    if changes_unseen(driver, statement) {
        return Err(UNSEEN.to_string());
    }
    let Some(plan) = dry_run::plan(driver, statement) else {
        return match writes_rows(driver, statement) {
            true => Err(UNSEEN.to_string()),
            false => Ok(None),
        };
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

/// The lower-case words of a statement.
/// The code words of a statement, lowercased. Comments and literals are not
/// words, so `/*x*/ WITH` and `ON/**/CONFLICT` read the same as their plain form.
fn words(driver: Driver, statement: &str) -> Vec<String> {
    tokenize(driver, statement)
        .into_iter()
        .filter(|(kind, _)| matches!(kind, Token::Word | Token::Punct))
        .map(|(_, text)| text.to_ascii_lowercase())
        .collect()
}

/// A statement whose effect on rows the planner does not follow.
fn changes_unseen(driver: Driver, statement: &str) -> bool {
    let words = words(driver, statement);
    let first = words.first().map_or("", String::as_str);
    let writes_in_with = first == "with"
        && words
            .iter()
            .any(|word| matches!(word.as_str(), "insert" | "update" | "delete" | "merge"));
    let pair = |a: &str, b: &str| words.windows(2).any(|w| w[0] == a && w[1] == b);
    matches!(first, "merge" | "replace" | "upsert")
        || writes_in_with
        || pair("on", "conflict")
        || words
            .windows(3)
            .any(|w| w[0] == "on" && w[1] == "duplicate" && w[2] == "key")
}

/// Whether a statement the planner cannot read may still change rows or
/// tables. Such a statement is refused while backups are on.
fn writes_rows(driver: Driver, statement: &str) -> bool {
    let words = words(driver, statement);
    let first = words.first().map_or("", String::as_str);
    matches!(
        first,
        "update" | "delete" | "truncate" | "drop" | "copy" | "call" | "do" | "exec" | "execute"
    )
}

/// Writes the rows `plan` changes into a new backup in `dir`, and describes it.
/// Nothing is recorded when this fails, and no file is left behind.
pub async fn make(
    conn: &Conn,
    connection_id: &str,
    database: &str,
    plan: &Plan,
    sql: &str,
    key: &[u8; 32],
    dir: &Path,
) -> Result<Entry, String> {
    let created_ms = now_millis();
    let kind = match plan.update {
        true => Kind::Update,
        false => Kind::Delete,
    };
    let (schema, table) = plan.table.clone().ok_or(
        "The table this statement changes can't be told apart, so its rows can't be backed up",
    )?;
    let source = plan.source.as_deref().ok_or_else(|| COMPLEX.to_string())?;
    // Resolved now: a restore runs later, perhaps with another search path.
    let schema = match schema {
        Some(schema) => schema,
        None => current_schema(conn).await?,
    };
    let (primary_key, changed) = match kind {
        Kind::Update => {
            let assigned = plan.assigned.clone().ok_or_else(|| COMPLEX.to_string())?;
            let keys = primary_key(conn, &schema, &table).await?;
            // `ctid` moves when a row is updated, so it cannot find the row again.
            if keys.is_empty() || keys.iter().any(|name| name == "ctid") {
                return Err(NO_KEY.to_string());
            }
            if key_changed(&keys, &assigned) {
                return Err(KEY_CHANGE.to_string());
            }
            (keys, assigned)
        }
        Kind::Delete => (Vec::new(), Vec::new()),
    };
    if count_rows(conn, source).await? > MAX_ROWS {
        return Err(too_many_rows());
    }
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
        // Masked when it names a password, and cut short, as the activity log keeps it.
        sql: activity::sanitize_for(conn.driver(), sql),
        kind,
        database: database.to_string(),
        schema: Some(schema),
        table,
        primary_key,
        changed,
        rows,
        bytes,
        created_ms,
        restored: false,
    })
}

/// Whether an update assigns one of the key columns. Names are compared without
/// case, which errs towards refusing.
pub(super) fn key_changed(keys: &[String], assigned: &[String]) -> bool {
    assigned
        .iter()
        .any(|column| keys.iter().any(|key| key.eq_ignore_ascii_case(column)))
}

/// How many rows `source` reads, counted before any of them is written out.
async fn count_rows(conn: &Conn, source: &str) -> Result<u64, String> {
    let sql = format!("SELECT count(*) AS n FROM ({source}) AS flashdb_rows");
    conn.run_query(&sql)
        .await?
        .rows
        .first()
        .and_then(|row| match row.get("n")? {
            Value::String(text) => text.parse().ok(),
            other => other.as_u64(),
        })
        .ok_or_else(|| "The rows to back up can't be counted".to_string())
}

/// The key columns of a table, in key order.
async fn primary_key(conn: &Conn, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let rows = conn.primary_keys(schema, table).await?;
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
    restore_with_key(backend, &format!("restore-{id}"), id).await
}

/// [`restore`] under `run_key`, so that [`super::query_cancel`] can stop it.
pub async fn restore_with_key(backend: &Backend, run_key: &str, id: &str) -> Value {
    if !backup::is_id(id) {
        return fail("That backup is gone");
    }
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
    // The rows go back to the database they came from, or not at all.
    if entry.database.is_empty() {
        return fail("This backup does not record its database, so it cannot be restored");
    }
    let current = match effective_config(backend, &entry.connection_id).await {
        Some(config) => config.database,
        None => return fail("Connection profile not found"),
    };
    if current != entry.database {
        return fail(format!(
            "This backup was taken on database {}, and the connection now uses {current}. Switch back to that database to restore it.",
            entry.database
        ));
    }
    if let Err(error) = prefs::claim_restore(&backend.store, id) {
        return fail(error);
    }
    let path = backup::file_of(&backup::dir(&backend.store), id);
    // The session is dropped with the work, so a cancelled restore is rolled back.
    let work = async {
        let conn = match open_session(backend, &entry.connection_id).await {
            Ok(conn) => conn,
            Err(error) => return fail(error),
        };
        match restore_into(&conn, &entry, &key, &path).await {
            Ok(rows) => json!({ "ok": true, "rows": rows }),
            Err(error) => fail(error),
        }
    };
    let reply = with_cancellation(backend, run_key, work).await;
    if reply["ok"] != true {
        // Nothing was put back, so the backup can be restored later.
        let _ = prefs::release_restore(&backend.store, id);
    }
    reply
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
        batch.push(row);
        if batch.len() == restore::INSERT_BATCH {
            run_all(conn, entry, &batch).await?;
            batch.clear();
        }
    }
    if !batch.is_empty() {
        run_all(conn, entry, &batch).await?;
    }
    Ok(count)
}

/// Runs the statements that put back `rows`, together where the engine allows.
async fn run_all(conn: &Conn, entry: &Entry, rows: &[Map<String, Value>]) -> Result<(), String> {
    let statements = restore::statements(entry.driver, entry, rows)?;
    conn.run_batch(&statements).await
}

/// Removes a backup and its file.
pub fn delete(backend: &Backend, id: &str) -> Value {
    if !backup::is_id(id) {
        return fail("That backup is gone");
    }
    let path = backup::file_of(&backup::dir(&backend.store), id);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return fail(format!("The backup file can't be removed: {error}")),
    }
    match prefs::remove_backup(&backend.store, id) {
        Ok(()) => json!({ "ok": true }),
        Err(error) => fail(error),
    }
}
