//! MySQL and MariaDB: connecting, TLS, running and reading results.

use super::stop::{Canceller, Stopped};
use super::{ConnKind, driver_error};
use crate::core::engine::types::TlsSettings;
use crate::core::export::RowWriter;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::query::{Field, QueryOutput};
use mysql_async::prelude::Queryable;
use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

/// Build mysql_async TLS options. Verification is on by default; only an
/// explicit `insecureTls` profile option relaxes it.
fn mysql_ssl_opts(config: &ConnectionConfig) -> Result<Option<mysql_async::SslOpts>, String> {
    let tls = TlsSettings::from_config(config);
    let policy = config.tls_policy();
    if policy == crate::core::model::driver::TlsPolicy::Disabled {
        return Ok(None);
    }
    let verification = policy.verification();
    let mut opts = mysql_async::SslOpts::default();
    if verification.accept_invalid_certs {
        opts = opts.with_danger_accept_invalid_certs(true);
    }
    if verification.accept_invalid_hostnames {
        opts = opts.with_danger_skip_domain_validation(true);
    }
    if !tls.ca_cert_path.is_empty() {
        let path = std::path::PathBuf::from(&tls.ca_cert_path);
        opts = opts.with_root_certs(vec![path.into()]);
    }
    if tls.requires_client_certificate() {
        let cert = std::path::PathBuf::from(&tls.client_cert_path);
        let key = std::path::PathBuf::from(&tls.client_key_path);
        opts = opts.with_client_identity(Some(mysql_async::ClientIdentity::new(
            cert.into(),
            key.into(),
        )));
    }
    Ok(Some(opts))
}

pub(super) async fn open_mysql(config: &ConnectionConfig) -> Result<(ConnKind, Canceller), String> {
    let timeout = Duration::from_millis(config.connection_timeout_millis.unwrap_or(5000));
    let mut builder = mysql_async::OptsBuilder::default()
        .ip_or_hostname(config.host.clone())
        .tcp_port(config.port);
    if !config.user.is_empty() {
        builder = builder.user(Some(config.user.clone()));
    }
    if !config.password.is_empty() {
        builder = builder.pass(Some(config.password.clone()));
    }
    if !config.database.is_empty() {
        builder = builder.db_name(Some(config.database.clone()));
    }
    if config.tls_policy() != crate::core::model::driver::TlsPolicy::Disabled {
        builder = builder.ssl_opts(mysql_ssl_opts(config)?);
    }
    let opts: mysql_async::Opts = builder.into();
    // Fail closed: if TLS was requested, never fall back to a plaintext session.
    if config.tls_policy() != crate::core::model::driver::TlsPolicy::Disabled
        && opts.ssl_opts().is_none()
    {
        return Err("TLS requested but this build has no MySQL TLS support".to_string());
    }
    let mut conn = tokio::time::timeout(timeout, mysql_async::Conn::new(opts.clone()))
        .await
        .map_err(|_| "connection timed out".to_string())?
        .map_err(driver_error)?;
    // Under NO_BACKSLASH_ESCAPES a backslash ends nothing, so the statement
    // splitter and the query guard would read quotes differently from the
    // server. Refuse the session rather than check statements wrongly.
    let mode: Option<String> = conn
        .query_first("SELECT @@SESSION.sql_mode")
        .await
        .map_err(driver_error)?;
    if mode.is_some_and(|mode| mode.to_ascii_uppercase().contains("NO_BACKSLASH_ESCAPES")) {
        return Err(
            "this MySQL session uses NO_BACKSLASH_ESCAPES, which FlashDB cannot check safely"
                .to_string(),
        );
    }
    let canceller = Canceller::MySql(opts, conn.id());
    Ok((ConnKind::MySql(Arc::new(AsyncMutex::new(conn))), canceller))
}

/// Refuses text MySQL reads as more than one statement: preparing it fails
/// then. Error 1295 says a single statement cannot be prepared.
pub(super) async fn one_mysql_statement(
    conn: &mut mysql_async::Conn,
    statement: &str,
) -> Result<(), String> {
    match conn.prep(statement).await {
        Ok(prepared) => conn.close(prepared).await.map_err(driver_error),
        Err(mysql_async::Error::Server(error)) if error.code == 1295 => Ok(()),
        Err(error) => Err(driver_error(error)),
    }
}

pub(super) async fn run_mysql_locked(
    conn: &mut mysql_async::Conn,
    sql: &str,
    stopped: &Stopped,
) -> Result<QueryOutput, String> {
    let statements = crate::core::sql::split::split_sql_statements(Driver::MySql, sql);
    let outputs = run_mysql_all(conn, &statements, stopped).await?;
    Ok(QueryOutput::last_row_output(outputs))
}

pub(super) async fn run_mysql_all(
    conn: &mut mysql_async::Conn,
    statements: &[String],
    stopped: &Stopped,
) -> Result<Vec<QueryOutput>, String> {
    let mut outputs = Vec::new();
    for statement in statements {
        stopped.check()?;
        let mut result = conn
            .query_iter(statement.as_str())
            .await
            .map_err(driver_error)?;
        let columns: Vec<(String, mysql_async::consts::ColumnType)> = result
            .columns_ref()
            .iter()
            .map(|column| (column.name_str().to_string(), column.column_type()))
            .collect();
        let mut rows = Vec::new();
        while let Some(row) = result.next().await.map_err(driver_error)? {
            rows.push(mysql_row(&row, &columns));
        }
        let affected = result.affected_rows();
        let fields = columns
            .into_iter()
            .map(|(name, _)| Field {
                name,
                data_type_id: 0,
            })
            .collect();
        outputs.push(QueryOutput {
            fields,
            rows,
            affected,
            command: crate::core::sql::split::leading_keyword(statement).unwrap_or_default(),
        });
    }
    Ok(outputs)
}

fn mysql_row(
    row: &mysql_async::Row,
    columns: &[(String, mysql_async::consts::ColumnType)],
) -> Map<String, Value> {
    let mut map = Map::new();
    for (index, (name, column_type)) in columns.iter().enumerate() {
        let value = match row.as_ref(index) {
            Some(value) => decode_mysql_value(value, *column_type),
            None => Value::Null,
        };
        map.insert(name.clone(), value);
    }
    map
}

/// Hands every row of one statement to `writer` as the server sends it.
pub(super) async fn export_mysql(
    conn: &mut mysql_async::Conn,
    statement: &str,
    writer: &mut RowWriter,
) -> Result<(), String> {
    let mut result = conn.query_iter(statement).await.map_err(driver_error)?;
    let columns: Vec<(String, mysql_async::consts::ColumnType)> = result
        .columns_ref()
        .iter()
        .map(|column| (column.name_str().to_string(), column.column_type()))
        .collect();
    writer.columns(columns.iter().map(|(name, _)| name.clone()).collect())?;
    while let Some(row) = result.next().await.map_err(driver_error)? {
        writer.row(&mysql_row(&row, &columns))?;
    }
    Ok(())
}

/// Resolve the primary transaction outcome without letting a secondary
/// rollback failure overwrite the real cause.
fn mysql_transaction_outcome(
    primary_error: Option<String>,
    commit_result: Result<(), String>,
) -> Result<(), String> {
    match primary_error {
        Some(error) => Err(error),
        None => commit_result,
    }
}

pub(super) async fn mysql_transaction(
    conn: &mut mysql_async::Conn,
    statements: &[String],
) -> Result<Vec<u64>, String> {
    conn.query_drop("BEGIN").await.map_err(driver_error)?;
    let mut counts = Vec::new();
    let mut primary_error = None;
    for statement in statements {
        match run_mysql_locked(conn, statement, &Stopped::default()).await {
            Ok(out) => counts.push(out.affected),
            Err(error) => {
                primary_error = Some(error);
                break;
            }
        }
    }
    let commit_result = if primary_error.is_none() {
        conn.query_drop("COMMIT").await.map_err(driver_error)
    } else {
        Ok(())
    };
    let outcome = mysql_transaction_outcome(primary_error, commit_result);
    if outcome.is_err() {
        // Always leave the connection outside a transaction. A failed
        // rollback is secondary and must never mask the original error.
        let _ = conn.query_drop("ROLLBACK").await;
    }
    outcome?;
    Ok(counts)
}

fn decode_mysql_value(
    value: &mysql_async::Value,
    column_type: mysql_async::consts::ColumnType,
) -> Value {
    match value {
        mysql_async::Value::NULL => Value::Null,
        mysql_async::Value::Int(v) => Value::from(*v),
        mysql_async::Value::UInt(v) => Value::from(*v),
        mysql_async::Value::Float(v) => serde_json::Number::from_f64(*v as f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        mysql_async::Value::Double(v) => serde_json::Number::from_f64(*v)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        mysql_async::Value::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            if *hour == 0 && *minute == 0 && *second == 0 && *micros == 0 {
                Value::String(date)
            } else if *micros == 0 {
                Value::String(format!("{date} {hour:02}:{minute:02}:{second:02}"))
            } else {
                Value::String(format!(
                    "{date} {hour:02}:{minute:02}:{second:02}.{micros:06}"
                ))
            }
        }
        mysql_async::Value::Time(negative, days, hours, minutes, seconds, micros) => {
            let total_hours = *days as u64 * 24 + *hours as u64;
            let sign = if *negative { "-" } else { "" };
            if *micros == 0 {
                Value::String(format!("{sign}{total_hours:02}:{minutes:02}:{seconds:02}"))
            } else {
                Value::String(format!(
                    "{sign}{total_hours:02}:{minutes:02}:{seconds:02}.{micros:06}"
                ))
            }
        }
        mysql_async::Value::Bytes(bytes) => {
            let text = String::from_utf8_lossy(bytes).to_string();
            if column_type == mysql_async::consts::ColumnType::MYSQL_TYPE_JSON {
                serde_json::from_str(&text).unwrap_or(Value::String(text))
            } else {
                Value::String(text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_tls_uses_verified_defaults_and_fails_closed() {
        let plain = ConnectionConfig::default();
        assert!(mysql_ssl_opts(&plain).unwrap().is_none());

        let mut secure = ConnectionConfig {
            ssl: Some(crate::core::model::driver::SslSetting::Bool(true)),
            ..Default::default()
        };
        let opts = mysql_ssl_opts(&secure)
            .expect("TLS options must exist when SSL is enabled")
            .expect("TLS options must be present when SSL is enabled");
        assert!(!opts.accept_invalid_certs());
        assert!(!opts.skip_domain_validation());

        secure
            .options
            .insert("insecureTls".to_string(), "true".to_string());
        let opts = mysql_ssl_opts(&secure).unwrap().unwrap();
        assert!(opts.accept_invalid_certs());
        assert!(opts.skip_domain_validation());
    }

    #[test]
    fn mysql_transaction_preserves_primary_error_over_rollback_failure() {
        let statement_error = Some("duplicate key".to_string());
        let outcome = mysql_transaction_outcome(statement_error, Ok(()));
        assert_eq!(outcome.unwrap_err(), "duplicate key");

        let commit_error = Err("commit failed".to_string());
        let outcome = mysql_transaction_outcome(None, commit_error);
        assert_eq!(outcome.unwrap_err(), "commit failed");

        assert!(mysql_transaction_outcome(None, Ok(())).is_ok());
    }
}
