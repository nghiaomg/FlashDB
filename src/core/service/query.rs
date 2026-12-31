//! Running statements: plain, scripted, read-only, tried out or in a transaction.

use super::{Backend, active_connection, effective_config, fail, ok_query};
use crate::core::engine::drivers::Conn;
use crate::core::model::activity;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::driver::Driver;
use crate::core::security::read_only;
use crate::core::security::secrets::Secrets;
use crate::core::sql::dry_run;
use crate::core::sql::split::split_sql_statements;
use crate::core::storage::prefs;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Instant;

pub async fn query_run(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    let mut reply = match conn.run_query(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    };
    reply["inTransaction"] = json!(conn.in_transaction());
    reply
}

/// [`query_run`] for the editor: every statement's result, in `results`, with
/// unbounded reads cut to their first page.
pub async fn query_script(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    let mut reply = match conn.run_script(sql).await {
        Ok(results) => {
            let elapsed = start.elapsed().as_millis();
            let results: Vec<Value> = results
                .into_iter()
                .map(|result| {
                    let mut value = ok_query(result.output, elapsed);
                    value["statement"] = json!(result.statement);
                    value["more"] = json!(result.more);
                    value["orderedBy"] = json!(result.ordered_by);
                    value
                })
                .collect();
            json!({ "ok": true, "elapsedMs": elapsed as u64, "results": results })
        }
        Err(error) => fail(error),
    };
    reply["inTransaction"] = json!(conn.in_transaction());
    reply
}

/// The next rows of a statement [`query_script`] cut short.
pub async fn query_page(
    backend: &Backend,
    connection_id: &str,
    statement: &str,
    offset: usize,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    match conn.run_page(statement, offset).await {
        Ok((output, more)) => {
            let mut reply = ok_query(output, start.elapsed().as_millis());
            reply["more"] = json!(more);
            reply
        }
        Err(error) => fail(error),
    }
}

/// Tries one `INSERT`, `UPDATE` or `DELETE` and undoes it. `rows` are the rows
/// it would change, new values shown as `old → new` in the `changed` columns.
/// `skipped` says the statement does what undoing cannot take back.
pub async fn query_dry_run(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let mut conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    if let Err(error) = conn.check_dry_run(sql) {
        return fail(error);
    }
    let Some(plan) = dry_run::plan(conn.driver(), sql) else {
        return fail("This statement cannot be tried out");
    };
    if read_only::irreversible(conn.driver(), sql) {
        return json!({ "ok": true, "affected": null, "skipped": true });
    }
    // A session of its own: no other tab's statement lands in the transaction.
    if !conn.driver().is_file() {
        let Some(config) = effective_config(backend, connection_id).await else {
            return fail("Connection profile not found");
        };
        // It reads the statement the way the tab's session would.
        let settings = match conn.session_settings().await {
            Ok(settings) => settings,
            Err(error) => return fail(error),
        };
        let own = match Conn::open(&config).await {
            Ok(own) => own,
            Err(error) => return fail(error),
        };
        for setting in settings {
            if let Err(error) = own.run_query(&setting).await {
                return fail(error);
            }
        }
        conn = Arc::new(own);
    }
    let outcome = match conn.dry_run(&plan).await {
        Ok(outcome) => outcome,
        Err(error) => return fail(error),
    };
    let mut reply = json!({ "ok": true, "affected": outcome.affected });
    if let Some(mut output) = outcome.rows {
        output.rows.truncate(dry_run::PREVIEW_ROWS);
        let names: Vec<String> = output.fields.iter().map(|f| f.name.clone()).collect();
        let order = dry_run::merge(&names, &mut output.rows, &plan.changed);
        output.fields = order
            .iter()
            .filter_map(|name| output.fields.iter().find(|f| &f.name == name).cloned())
            .collect();
        reply["fields"] = json!(output.fields);
        reply["rows"] = json!(output.rows);
        reply["changed"] = json!(plan.changed);
    }
    reply
}

/// A read-only session of its own for a stored profile.
pub(super) async fn open_read_only(config: &ConnectionConfig) -> Result<Conn, String> {
    let mut conn = Conn::open(config).await?;
    conn.make_read_only().await?;
    Ok(conn)
}

/// Opens a read-only session for a stored profile and makes it the one the
/// id names, for a process other than the app: nothing of it is saved.
pub async fn attach_read_only(backend: &Backend, id: &str) -> Result<Arc<Conn>, String> {
    let config = effective_config(backend, id)
        .await
        .ok_or("Connection profile not found")?;
    let conn = Arc::new(Conn::open_for_reading(&config).await?);
    backend
        .conns
        .lock()
        .await
        .insert(id.to_string(), conn.clone());
    Ok(conn)
}

/// [`query_run`] for a script nobody has reviewed: the database refuses writes.
pub async fn query_read_only(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let mut conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    // A DuckDB file opens once; the others get a session no other tab uses.
    if matches!(conn.driver(), Driver::Postgres | Driver::MySql) {
        let Some(config) = effective_config(backend, connection_id).await else {
            return fail("Connection profile not found");
        };
        conn = match open_read_only(&config).await {
            Ok(own) => Arc::new(own),
            Err(error) => return fail(error),
        };
    }
    let start = Instant::now();
    match conn.run_read_only(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    }
}

/// The server's account names; see [`Conn::account_names`].
pub async fn account_names(backend: &Backend, connection_id: &str) -> Vec<String> {
    match active_connection(backend, connection_id).await {
        Ok(conn) => conn.account_names().await,
        Err(_) => Vec::new(),
    }
}

/// Whether running `sql` again could repeat a change; see [`Conn::may_write`].
pub async fn query_may_write(backend: &Backend, connection_id: &str, sql: &str) -> bool {
    let Ok(conn) = active_connection(backend, connection_id).await else {
        return false;
    };
    for statement in split_sql_statements(conn.driver(), sql) {
        if read_only::calls_a_writer(conn.driver(), &statement) || conn.may_write(&statement).await
        {
            return true;
        }
    }
    false
}

/// What the database has against `sql` without running any of it; see
/// [`Conn::refuses`]. From it the model hears why a statement failed, not from
/// the failure's own words, which can quote rows.
pub async fn statement_error(backend: &Backend, connection_id: &str, sql: &str) -> Option<String> {
    let mut conn = active_connection(backend, connection_id).await.ok()?;
    let driver = conn.driver();
    if !driver.is_sql() {
        return None;
    }
    // A session of its own leaves what the user has open alone. A DuckDB file
    // opens once, so it is not asked while a transaction is open.
    if matches!(driver, Driver::Postgres | Driver::MySql) {
        let config = effective_config(backend, connection_id).await?;
        conn = Arc::new(Conn::open(&config).await.ok()?);
    } else if conn.in_transaction() {
        return None;
    }
    let statements = split_sql_statements(driver, sql);
    for (index, statement) in statements.iter().enumerate() {
        if let Some(refused) = conn.refuses(statement).await {
            return Some(match statements.len() {
                1 => refused,
                _ => format!("In statement {}: {refused}", index + 1),
            });
        }
    }
    None
}

/// [`query_read_only`] on a connection opened for this call and dropped after
/// it, for profiles the app need not be connected to.
pub async fn query_once_read_only(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let Some(config) = effective_config(backend, connection_id).await else {
        return fail("Connection profile not found");
    };
    let conn = match open_read_only(&config).await {
        Ok(conn) => conn,
        Err(error) => return fail(error),
    };
    let start = Instant::now();
    let reply = match conn.run_read_only(sql).await {
        Ok(out) => ok_query(out, start.elapsed().as_millis()),
        Err(error) => fail(error),
    };
    record_reply(backend, connection_id, sql, start, &reply);
    reply
}

pub async fn query_explain(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.explain(sql).await {
        Ok(plan) => json!({ "ok": true, "plan": plan }),
        Err(error) => fail(error),
    }
}

/// [`query_run`] for a statement a form wrote, which belongs in the log.
pub async fn query_run_logged(backend: &Backend, connection_id: &str, sql: &str) -> Value {
    let start = Instant::now();
    let reply = query_run(backend, connection_id, sql).await;
    record_reply(backend, connection_id, sql, start, &reply);
    reply
}

pub(super) fn record_reply(backend: &Backend, id: &str, sql: &str, start: Instant, reply: &Value) {
    let error =
        (reply["ok"].as_bool() != Some(true)).then(|| reply["error"].as_str().unwrap_or_default());
    let rows = reply["rowCount"].as_u64();
    record(backend, id, sql, start, rows, error);
}

/// Adds one line to the activity log, with passwords masked.
pub fn record(
    backend: &Backend,
    connection_id: &str,
    statement: &str,
    start: Instant,
    rows: Option<u64>,
    error: Option<&str>,
) {
    let profiles = prefs::connections(&backend.store);
    let secrets = Secrets::collect(profiles.iter().map(|profile| &profile.config), "");
    let connection = profiles
        .iter()
        .find(|profile| profile.config.id == super::connection_of(connection_id))
        .map(|profile| profile.config.name.clone())
        .unwrap_or_default();
    // The statement is masked by its database's own quoting rules.
    let driver = profiles
        .iter()
        .find(|profile| profile.config.id == super::connection_of(connection_id))
        .map(|profile| profile.config.driver)
        .unwrap_or(crate::core::model::driver::Driver::Postgres);
    let statement = activity::sanitize_for(driver, &secrets.redact(statement));
    let error = error.map(|error| activity::sanitize_error(&secrets.redact(error), &statement));
    prefs::push_activity(
        &backend.store,
        activity::Entry {
            ts: chrono::Utc::now().timestamp_millis(),
            connection,
            statement,
            duration_ms: start.elapsed().as_millis() as u64,
            rows,
            error,
        },
    );
}

pub async fn query_transaction(
    backend: &Backend,
    connection_id: &str,
    statements: &[String],
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    let script = statements.join(";\n");
    match conn.transaction(statements).await {
        Ok(affected_counts) => {
            let rows = affected_counts.iter().sum();
            record(backend, connection_id, &script, start, Some(rows), None);
            json!({ "ok": true, "affectedCounts": affected_counts })
        }
        Err(error) => {
            record(backend, connection_id, &script, start, None, Some(&error));
            fail(error)
        }
    }
}
