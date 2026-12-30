//! PostgreSQL: connecting, TLS, running and reading results.

use super::stop::Canceller;
use super::{ConnKind, driver_error};
use crate::core::engine::types::TlsSettings;
use crate::core::export::RowWriter;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::query::{Field, QueryOutput};
use futures_util::StreamExt as _;
use serde_json::{Map, Value};
use std::time::Duration;
use tokio_postgres::SimpleQueryMessage;

/// `tokio_postgres` prints a server error as just "db error": take the message
/// the server sent, or the cause of a client-side failure.
pub(super) fn postgres_error(error: &tokio_postgres::Error) -> String {
    let Some(server) = error.as_db_error() else {
        return match std::error::Error::source(error) {
            Some(cause) => format!("{error}: {cause}"),
            None => error.to_string(),
        };
    };
    let mut text = server.message().to_string();
    // The prefix matters: text for the AI is cut at "DETAIL".
    if let Some(detail) = server.detail() {
        text += &format!("\nDETAIL: {detail}");
    }
    if let Some(hint) = server.hint() {
        text += &format!("\nHINT: {hint}");
    }
    // Last, where nothing the message quotes can pass for it: text for the AI
    // takes the code from here.
    text += &format!("\nSQLSTATE: {}", server.code().code());
    text
}

fn read_cert(path: &str, kind: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|_| format!("{kind} certificate could not be read"))
}

fn native_tls_ca(path: &str) -> Result<native_tls::Certificate, String> {
    let bytes = read_cert(path, "CA")?;
    native_tls::Certificate::from_pem(&bytes)
        .or_else(|_| native_tls::Certificate::from_der(&bytes))
        .map_err(|_| "CA certificate is invalid".to_string())
}

fn native_tls_identity(tls: &TlsSettings) -> Result<native_tls::Identity, String> {
    let cert = read_cert(&tls.client_cert_path, "client")?;
    let key = read_cert(&tls.client_key_path, "client key")?;
    native_tls::Identity::from_pkcs8(&cert, &key)
        .map_err(|_| "client certificate/key pair is invalid".to_string())
}

pub(super) async fn open_postgres(
    config: &ConnectionConfig,
) -> Result<(ConnKind, Canceller), String> {
    let tls = TlsSettings::from_config(config);
    let mut pg = tokio_postgres::Config::new();
    pg.host(&config.host);
    pg.port(config.port);
    if !config.database.is_empty() {
        pg.dbname(&config.database);
    }
    if !config.user.is_empty() {
        pg.user(&config.user);
    }
    if !config.password.is_empty() {
        pg.password(&config.password);
    }
    pg.application_name("FlashDB");
    pg.connect_timeout(Duration::from_millis(
        config.connection_timeout_millis.unwrap_or(5000),
    ));

    let policy = config.tls_policy();
    let (client, tls_used) = if policy != crate::core::model::driver::TlsPolicy::Disabled {
        pg.ssl_mode(tokio_postgres::config::SslMode::Require);
        let verification = policy.verification();
        let mut builder = native_tls::TlsConnector::builder();
        if verification.accept_invalid_certs {
            builder.danger_accept_invalid_certs(true);
        }
        if verification.accept_invalid_hostnames {
            builder.danger_accept_invalid_hostnames(true);
        }
        if !tls.ca_cert_path.is_empty() {
            builder.add_root_certificate(native_tls_ca(&tls.ca_cert_path)?);
        }
        if tls.requires_client_certificate() {
            builder.identity(native_tls_identity(&tls)?);
        }
        let connector = builder.build().map_err(driver_error)?;
        let connector = postgres_native_tls::MakeTlsConnector::new(connector);
        let (client, connection) = pg.connect(connector.clone()).await.map_err(driver_error)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        (client, Some(connector))
    } else {
        pg.ssl_mode(tokio_postgres::config::SslMode::Disable);
        let (client, connection) = pg
            .connect(tokio_postgres::NoTls)
            .await
            .map_err(driver_error)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        (client, None)
    };

    let timeout = config.statement_timeout.unwrap_or(30000);
    client
        .batch_execute(&format!("SET statement_timeout = {timeout}"))
        .await
        .map_err(driver_error)?;
    let canceller = Canceller::Postgres(client.cancel_token(), tls_used);
    Ok((ConnKind::Postgres(client), canceller))
}

pub(super) async fn run_pg(
    client: &tokio_postgres::Client,
    sql: &str,
) -> Result<QueryOutput, String> {
    let statements = crate::core::sql::split::split_sql_statements(Driver::Postgres, sql);
    let outputs = run_pg_all(client, &statements).await?;
    Ok(QueryOutput::last_row_output(outputs))
}

pub(super) async fn run_pg_all(
    client: &tokio_postgres::Client,
    statements: &[String],
) -> Result<Vec<QueryOutput>, String> {
    let mut outputs = Vec::new();
    for statement in statements {
        // The server takes one statement only here, so a script it reads
        // differently from the splitter stops. Its error is the real one: a
        // run after it would only report the transaction as aborted.
        let prepared_fields: Vec<Field> = client
            .prepare(statement)
            .await
            .map_err(driver_error)?
            .columns()
            .iter()
            .map(|column| Field {
                name: column.name().to_string(),
                data_type_id: column.type_().oid() as i32,
            })
            .collect();
        // Read as the server sends it: no second list of the messages is kept.
        let messages = client
            .simple_query_raw(statement)
            .await
            .map_err(driver_error)?;
        let mut messages = std::pin::pin!(messages);
        let mut fields = prepared_fields;
        let mut rows = Vec::new();
        let mut affected = 0u64;
        while let Some(message) = messages.next().await {
            match message.map_err(driver_error)? {
                SimpleQueryMessage::RowDescription(columns) => {
                    if fields.is_empty() {
                        fields = columns
                            .iter()
                            .map(|column| Field {
                                name: column.name().to_string(),
                                data_type_id: 0,
                            })
                            .collect();
                    }
                }
                SimpleQueryMessage::Row(row) => rows.push(pg_row(&row, &fields)),
                SimpleQueryMessage::CommandComplete(count) => affected = count,
                _ => {}
            }
        }
        outputs.push(QueryOutput {
            fields,
            rows,
            affected,
            command: crate::core::sql::split::leading_keyword(statement).unwrap_or_default(),
        });
    }
    Ok(outputs)
}

/// One value of the text protocol, read by its column's type.
fn pg_cell(row: &tokio_postgres::SimpleQueryRow, index: usize, fields: &[Field]) -> Value {
    match row.get(index) {
        Some(text) => {
            let oid = fields
                .get(index)
                .map(|field| field.data_type_id.max(0) as u32)
                .unwrap_or(0);
            crate::core::pg_values::decode_pg_text(oid, text)
        }
        None => Value::Null,
    }
}

/// One row of the text protocol, each value read by its column's type.
fn pg_row(row: &tokio_postgres::SimpleQueryRow, fields: &[Field]) -> Map<String, Value> {
    let mut map = Map::new();
    for (index, column) in row.columns().iter().enumerate() {
        map.insert(column.name().to_string(), pg_cell(row, index, fields));
    }
    map
}

/// Hands every row of one statement to `writer` as the server sends it.
pub(super) async fn export_pg(
    client: &tokio_postgres::Client,
    statement: &str,
    writer: &mut RowWriter,
) -> Result<(), String> {
    let fields: Vec<Field> = client
        .prepare(statement)
        .await
        .map_err(driver_error)?
        .columns()
        .iter()
        .map(|column| Field {
            name: column.name().to_string(),
            data_type_id: column.type_().oid() as i32,
        })
        .collect();
    writer.columns(fields.iter().map(|field| field.name.clone()).collect())?;
    let messages = client
        .simple_query_raw(statement)
        .await
        .map_err(driver_error)?;
    let mut messages = std::pin::pin!(messages);
    // One buffer serves every row: the writer takes the values in column order.
    let mut cells: Vec<Value> = Vec::with_capacity(fields.len());
    while let Some(message) = messages.next().await {
        if let SimpleQueryMessage::Row(row) = message.map_err(driver_error)? {
            cells.clear();
            cells.extend((0..row.columns().len()).map(|index| pg_cell(&row, index, &fields)));
            writer.cells(&cells)?;
        }
    }
    Ok(())
}

pub(super) async fn pg_transaction(
    client: &tokio_postgres::Client,
    statements: &[String],
) -> Result<Vec<u64>, String> {
    client.batch_execute("BEGIN").await.map_err(driver_error)?;
    let mut counts = Vec::new();
    for statement in statements {
        match run_pg(client, statement).await {
            Ok(out) => counts.push(out.affected),
            Err(err) => {
                let _ = client.batch_execute("ROLLBACK").await;
                return Err(err);
            }
        }
    }
    if let Err(err) = client.batch_execute("COMMIT").await {
        let _ = client.batch_execute("ROLLBACK").await;
        return Err(err.to_string());
    }
    Ok(counts)
}
