//! ClickHouse over its HTTP interface. Each statement is one request, and the
//! server keeps no session between them, so the database is named on every
//! request. ClickHouse has no transactions: a script is not one unit, and each
//! statement is saved as it runs.

use super::{ConnKind, driver_error};
use crate::core::engine::types::TlsSettings;
use crate::core::export::RowWriter;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::query::{Field, QueryOutput};
use serde_json::{Map, Value};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The port the HTTP interface listens on by default.
pub(super) const DEFAULT_PORT: u16 = 8123;

pub(super) const NO_TRANSACTIONS: &str = "ClickHouse has no transactions: each statement is saved as it runs, so a script cannot be rolled back";

/// Above this, a JSON number would lose digits, so the server's text is kept.
const SAFE_INTEGER: i64 = 9_007_199_254_740_992;

/// The answer format of a query: its columns, then rows.
const JSON_COMPACT: &str = "JSONCompact";
/// The answer format of an export: one JSON line for the names, one for the
/// types, then one line per row, so it can be read as it arrives.
const EXPORT_FORMAT: &str = "JSONCompactEachRowWithNamesAndTypes";

/// One connection to a ClickHouse server.
pub struct ClickHouseSession {
    client: reqwest::Client,
    /// The base address of the server, with its port.
    endpoint: reqwest::Url,
    user: String,
    password: String,
    /// The database a request names when it does not name one itself.
    database: String,
    /// Set by a read-only session: every request then asks the server to
    /// refuse writes.
    read_only: AtomicBool,
}

/// What the server answered to one statement.
struct Answer {
    body: String,
    /// The rows the server says it wrote, when it says so.
    written_rows: Option<u64>,
}

/// Opens a session and checks it with a query, so that a wrong address,
/// account or certificate fails here rather than on the first query.
pub(super) async fn open_clickhouse(config: &ConnectionConfig) -> Result<ConnKind, String> {
    let tls = TlsSettings::from_config(config);
    if !tls.client_cert_path.is_empty() {
        return Err(
            "ClickHouse over HTTP takes no client certificate in this connection".to_string(),
        );
    }
    let mut builder = reqwest::Client::builder().connect_timeout(Duration::from_secs(10));
    if !tls.ca_cert_path.is_empty() {
        let pem = std::fs::read(&tls.ca_cert_path).map_err(driver_error)?;
        let certificate = reqwest::Certificate::from_pem(&pem).map_err(driver_error)?;
        builder = builder.add_root_certificate(certificate);
    }
    let client = builder.build().map_err(driver_error)?;
    let tls_on = tls.requests_tls() || config.ssl.as_ref().is_some_and(|ssl| ssl.is_enabled());
    if plain_http_would_expose(config.host.trim(), &config.password, tls_on) {
        return Err(format!(
            "The password would cross the network unencrypted to {}. Turn SSL on, or connect to localhost.",
            config.host.trim()
        ));
    }
    let scheme = if tls_on { "https" } else { "http" };
    let mut endpoint =
        reqwest::Url::parse(&format!("{scheme}://localhost/")).map_err(driver_error)?;
    endpoint
        .set_host(Some(config.host.trim()))
        .map_err(|_| "The host is not valid".to_string())?;
    let port = if config.port == 0 {
        DEFAULT_PORT
    } else {
        config.port
    };
    endpoint
        .set_port(Some(port))
        .map_err(|_| "The port is not valid".to_string())?;
    let session = Arc::new(ClickHouseSession {
        client,
        endpoint,
        user: config.user.trim().to_string(),
        password: config.password.clone(),
        database: config.database.trim().to_string(),
        read_only: AtomicBool::new(false),
    });
    session.run_statement("SELECT version() AS version").await?;
    Ok(ConnKind::ClickHouse(session))
}

/// Whether a password would travel as plain HTTP to a host other than this
/// machine. Each request carries the account's password in its headers.
pub(super) fn plain_http_would_expose(host: &str, password: &str, tls_on: bool) -> bool {
    if tls_on || password.is_empty() {
        return false;
    }
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    !loopback
}

impl ClickHouseSession {
    /// Refuses writes from here on, on the server.
    pub(super) fn make_read_only(&self) {
        self.read_only.store(true, Ordering::Relaxed);
    }

    /// Sends one statement. The request stays in flight until its guard is
    /// marked finished, so a read that is dropped stops the statement too.
    async fn send(
        self: &Arc<Self>,
        statement: &str,
        format: Option<&str>,
    ) -> Result<(Running, reqwest::Response), String> {
        let query_id = next_query_id();
        let mut url = self.endpoint.clone();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("query_id", &query_id);
            if let Some(format) = format {
                pairs.append_pair("default_format", format);
            }
            if !self.database.is_empty() {
                pairs.append_pair("database", &self.database);
            }
            if self.read_only.load(Ordering::Relaxed) {
                pairs.append_pair("readonly", "1");
            }
        }
        // A request that is dropped before its answer stops the statement too.
        let running = Running {
            session: self.clone(),
            query_id,
            finished: false,
        };
        let request = self.client.post(url).body(statement.to_string());
        let response = self
            .authorized(request)
            .send()
            .await
            .map_err(driver_error)?;
        Ok((running, response))
    }

    /// Sends one statement and reads the server's whole answer, as text.
    async fn post(
        self: &Arc<Self>,
        statement: &str,
        format: Option<&str>,
    ) -> Result<Answer, String> {
        let (mut running, response) = self.send(statement, format).await?;
        let written_rows = summary_rows(&response);
        let status = response.status();
        let body = response.text().await.map_err(driver_error)?;
        running.finished = true;
        if !status.is_success() {
            return Err(refusal_text(&body));
        }
        Ok(Answer { body, written_rows })
    }

    /// Asks the server to stop the statement with this id. It is sent without
    /// the read-only flag, which would refuse it.
    async fn kill(&self, query_id: &str) {
        let request = self
            .client
            .post(self.endpoint.clone())
            .body(format!("KILL QUERY WHERE query_id = '{query_id}'"));
        let _ = self.authorized(request).send().await;
    }

    fn authorized(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if !self.user.is_empty() {
            request = request.header("X-ClickHouse-User", &self.user);
        }
        if !self.password.is_empty() {
            request = request.header("X-ClickHouse-Key", &self.password);
        }
        request
    }

    /// One statement, its rows when it has any, else how many rows it wrote.
    pub(super) async fn run_statement(
        self: &Arc<Self>,
        statement: &str,
    ) -> Result<QueryOutput, String> {
        let command = crate::core::sql::split::leading_keyword(statement).unwrap_or_default();
        let answer = self.post(statement, Some(JSON_COMPACT)).await?;
        let (fields, rows) = match parse_rows(&answer.body) {
            Some(parsed) => parsed,
            None => text_rows(&answer.body),
        };
        Ok(QueryOutput {
            fields,
            rows,
            affected: answer.written_rows.unwrap_or(0),
            command,
        })
    }

    /// The text the server answers with, for a statement that names its own
    /// format, such as `SHOW CREATE TABLE ... FORMAT TSVRaw`.
    pub(super) async fn raw_text(self: &Arc<Self>, statement: &str) -> Result<String, String> {
        Ok(self
            .post(statement, None)
            .await?
            .body
            .trim_end()
            .to_string())
    }
}

/// A request in flight. Dropped before its answer came, it asks the server to
/// stop the statement, since the server would otherwise run it on.
struct Running {
    session: Arc<ClickHouseSession>,
    query_id: String,
    finished: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let session = self.session.clone();
        let query_id = std::mem::take(&mut self.query_id);
        runtime.spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(10), session.kill(&query_id)).await;
        });
    }
}

/// Each statement of a script, in order. The first one that fails ends it, and
/// the statements before it stay saved.
pub(super) async fn run_clickhouse_script(
    session: &Arc<ClickHouseSession>,
    statements: &[String],
) -> Result<Vec<QueryOutput>, String> {
    let mut outputs = Vec::with_capacity(statements.len());
    for statement in statements {
        outputs.push(session.run_statement(statement).await?);
    }
    Ok(outputs)
}

/// Writes every row of a statement's result to the export as the answer
/// arrives, so cancelling it leaves the rows read so far.
pub(super) async fn export_clickhouse(
    session: &Arc<ClickHouseSession>,
    statement: &str,
    writer: &mut RowWriter,
) -> Result<(), String> {
    let (mut running, mut response) = session.send(statement, Some(EXPORT_FORMAT)).await?;
    if !response.status().is_success() {
        let body = response.text().await.map_err(driver_error)?;
        running.finished = true;
        return Err(refusal_text(&body));
    }
    let mut reader = AnswerReader::default();
    while let Some(chunk) = response.chunk().await.map_err(driver_error)? {
        reader.push(&chunk)?;
        write_pieces(writer, reader.take_pieces())?;
    }
    write_pieces(writer, reader.finish()?)?;
    running.finished = true;
    Ok(())
}

/// What an export writes, in order.
#[derive(Debug, PartialEq)]
enum Piece {
    Columns(Vec<String>),
    Row(Map<String, Value>),
}

fn write_pieces(writer: &mut RowWriter, pieces: Vec<Piece>) -> Result<(), String> {
    for piece in pieces {
        match piece {
            Piece::Columns(columns) => writer.columns(columns)?,
            Piece::Row(row) => writer.row(&row)?,
        }
    }
    Ok(())
}

/// Reads an answer a chunk at a time, line by line.
#[derive(Default)]
struct AnswerReader {
    lines: Lines,
    /// The bytes of a line whose end has not arrived yet.
    partial: Vec<u8>,
    /// What the lines read so far give the export, not yet taken.
    pieces: Vec<Piece>,
}

impl AnswerReader {
    fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.partial.extend_from_slice(chunk);
        while let Some(end) = self.partial.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            let text = String::from_utf8_lossy(&line[..end]);
            self.lines.feed(&text, &mut self.pieces)?;
        }
        Ok(())
    }

    fn take_pieces(&mut self) -> Vec<Piece> {
        std::mem::take(&mut self.pieces)
    }

    /// The end of the answer: its last line, if it has no newline.
    fn finish(mut self) -> Result<Vec<Piece>, String> {
        if !self.partial.is_empty() {
            let text = String::from_utf8_lossy(&self.partial);
            self.lines.feed(&text, &mut self.pieces)?;
        }
        std::mem::take(&mut self.lines).finish(&mut self.pieces);
        Ok(self.pieces)
    }
}

/// The lines of an answer as they come, by what they say. A
/// `JSONCompactEachRowWithNamesAndTypes` answer starts with the names and the
/// types of its columns, then has a line per row; any other answer is text,
/// one row per line, as `text_rows` reads it.
#[derive(Default)]
enum Lines {
    /// No line yet.
    #[default]
    Start,
    /// The first line, waiting for the second to tell which answer this is.
    Header(String),
    /// A JSON answer, with its columns.
    Json(Vec<(String, String)>),
    Text(TextLines),
}

impl Lines {
    fn feed(&mut self, line: &str, out: &mut Vec<Piece>) -> Result<(), String> {
        *self = match std::mem::take(self) {
            Lines::Start => Lines::Header(line.to_string()),
            Lines::Header(names) => match json_columns(&names, line) {
                Some(columns) => {
                    out.push(Piece::Columns(
                        columns.iter().map(|(name, _)| name.clone()).collect(),
                    ));
                    Lines::Json(columns)
                }
                None => {
                    let mut text = TextLines::default();
                    text.feed(&names, out);
                    text.feed(line, out);
                    Lines::Text(text)
                }
            },
            Lines::Json(columns) => {
                if !line.is_empty() {
                    out.push(Piece::Row(json_row(&columns, line)?));
                }
                Lines::Json(columns)
            }
            Lines::Text(mut text) => {
                text.feed(line, out);
                Lines::Text(text)
            }
        };
        Ok(())
    }

    fn finish(self, out: &mut Vec<Piece>) {
        match self {
            Lines::Start => out.push(Piece::Columns(Vec::new())),
            Lines::Header(line) => {
                let mut text = TextLines::default();
                text.feed(&line, out);
                text.finish(out);
            }
            Lines::Json(_) => {}
            Lines::Text(text) => text.finish(out),
        }
    }
}

/// A text answer. Blank lines are held back until a line with text follows
/// them, so trailing blank lines are dropped as `text_rows` drops them.
#[derive(Default)]
struct TextLines {
    blank: usize,
    named: bool,
}

impl TextLines {
    fn feed(&mut self, line: &str, out: &mut Vec<Piece>) {
        if line.is_empty() {
            self.blank += 1;
            return;
        }
        if !self.named {
            self.named = true;
            out.push(Piece::Columns(vec!["result".to_string()]));
        }
        for _ in 0..self.blank {
            out.push(Piece::Row(text_row("")));
        }
        self.blank = 0;
        out.push(Piece::Row(text_row(line)));
    }

    fn finish(self, out: &mut Vec<Piece>) {
        if !self.named {
            out.push(Piece::Columns(Vec::new()));
        }
    }
}

fn text_row(line: &str) -> Map<String, Value> {
    let mut row = Map::new();
    row.insert("result".to_string(), Value::String(line.to_string()));
    row
}

/// The columns of a `JSONCompactEachRowWithNamesAndTypes` answer, from its
/// first two lines. `None` when they are not the names and the types.
fn json_columns(names: &str, types: &str) -> Option<Vec<(String, String)>> {
    let names: Vec<String> = serde_json::from_str(names).ok()?;
    let types: Vec<String> = serde_json::from_str(types).ok()?;
    if names.len() != types.len() {
        return None;
    }
    Some(names.into_iter().zip(types).collect())
}

/// One row of a JSON answer, cells read as `parse_rows` reads them.
fn json_row(columns: &[(String, String)], line: &str) -> Result<Map<String, Value>, String> {
    let cells: Vec<Value> =
        serde_json::from_str(line).map_err(|_| "The answer could not be read".to_string())?;
    Ok(columns
        .iter()
        .enumerate()
        .map(|(index, (name, ty))| {
            let cell = cells.get(index).cloned().unwrap_or(Value::Null);
            (name.clone(), cell_value(cell, ty))
        })
        .collect())
}

/// How many rows the server says a statement wrote, from its summary header.
fn summary_rows(response: &reqwest::Response) -> Option<u64> {
    response
        .headers()
        .get("X-ClickHouse-Summary")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|summary| {
            summary["written_rows"]
                .as_str()
                .and_then(|text| text.parse::<u64>().ok())
                .or_else(|| summary["written_rows"].as_u64())
        })
}

/// The rows of a `JSONCompact` answer: its column names and types, then the
/// values. `None` when the answer is not that format.
type Rows = (Vec<Field>, Vec<Map<String, Value>>);

fn parse_rows(body: &str) -> Option<Rows> {
    if !body.trim_start().starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(body).ok()?;
    let meta = value.get("meta")?.as_array()?;
    let data = value.get("data")?.as_array()?;
    let columns: Vec<(String, String)> = meta
        .iter()
        .map(|column| {
            (
                column["name"].as_str().unwrap_or_default().to_string(),
                column["type"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let fields = columns
        .iter()
        .map(|(name, _)| Field {
            name: name.clone(),
            data_type_id: 0,
        })
        .collect();
    let rows = data
        .iter()
        .map(|row| {
            let cells = row.as_array().cloned().unwrap_or_default();
            columns
                .iter()
                .enumerate()
                .map(|(index, (name, ty))| {
                    let cell = cells.get(index).cloned().unwrap_or(Value::Null);
                    (name.clone(), cell_value(cell, ty))
                })
                .collect()
        })
        .collect();
    Some((fields, rows))
}

/// A 64-bit integer comes as a quoted string. It is a number when a JavaScript
/// number holds it, and stays text otherwise, so no digit is lost.
fn cell_value(cell: Value, ty: &str) -> Value {
    let inner = ty
        .strip_prefix("Nullable(")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(ty);
    let integer = inner.starts_with("Int") || inner.starts_with("UInt");
    match cell {
        Value::String(text) if integer => match text.parse::<i64>() {
            Ok(number) if number.abs() < SAFE_INTEGER => Value::from(number),
            _ => Value::String(text),
        },
        other => other,
    }
}

/// A non-JSON answer, one row per line, under the column `result`.
fn text_rows(body: &str) -> Rows {
    let body = body.trim_end_matches('\n');
    if body.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let fields = vec![Field {
        name: "result".to_string(),
        data_type_id: 0,
    }];
    let rows = body
        .split('\n')
        .map(|line| {
            let mut row = Map::new();
            row.insert("result".to_string(), Value::String(line.to_string()));
            row
        })
        .collect();
    (fields, rows)
}

/// The server's message, without the code and the wrapping ClickHouse adds.
fn refusal_text(body: &str) -> String {
    let text = body.trim();
    let message = match text.find("DB::Exception: ") {
        Some(at) => &text[at + "DB::Exception: ".len()..],
        None => text,
    };
    let message = message
        .split(", e.what() = ")
        .next()
        .unwrap_or(message)
        .trim();
    if message.is_empty() {
        return "The server refused the statement".to_string();
    }
    driver_error(message.to_string())
}

static NEXT_QUERY: AtomicU64 = AtomicU64::new(1);

fn next_query_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!(
        "flashdb-{}-{nanos}-{}",
        std::process::id(),
        NEXT_QUERY.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_json_compact_answer_gives_its_columns_and_rows() {
        let body = r#"{"meta":[{"name":"id","type":"UInt32"},{"name":"big","type":"UInt64"},{"name":"tags","type":"Array(String)"},{"name":"price","type":"Nullable(Float64)"}],"data":[[1,"9007199254740993",["a"],null]],"rows":1}"#;
        let (fields, rows) = parse_rows(body).unwrap();
        assert_eq!(
            fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["id", "big", "tags", "price"]
        );
        assert_eq!(rows[0]["id"], json!(1));
        // Past 2^53 the digits stay text, so none is lost.
        assert_eq!(rows[0]["big"], json!("9007199254740993"));
        assert_eq!(rows[0]["tags"], json!(["a"]));
        assert_eq!(rows[0]["price"], json!(null));
    }

    #[test]
    fn a_small_quoted_integer_is_a_number_even_when_nullable() {
        assert_eq!(cell_value(json!("42"), "Nullable(Int64)"), json!(42));
        assert_eq!(cell_value(json!("42"), "Decimal(10, 2)"), json!("42"));
    }

    #[test]
    fn an_answer_in_another_format_is_text_and_an_empty_one_has_no_rows() {
        assert!(parse_rows("1\n2\n").is_none());
        let (fields, rows) = text_rows("1\n2\n");
        assert_eq!(fields[0].name, "result");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["result"], json!("2"));
        let (fields, rows) = text_rows("");
        assert!(fields.is_empty() && rows.is_empty());
    }

    #[test]
    fn the_server_message_is_kept_and_its_wrapping_dropped() {
        let refused = "Code: 516. DB::Exception: default: Authentication failed: password is incorrect, e.what() = DB::Exception";
        assert_eq!(
            refusal_text(refused),
            "default: Authentication failed: password is incorrect"
        );
        assert_eq!(refusal_text("  "), "The server refused the statement");
    }

    #[test]
    fn each_query_gets_an_id_of_its_own() {
        assert_ne!(next_query_id(), next_query_id());
    }

    /// The pieces of an answer, read `size` bytes at a time.
    fn pieces_in_chunks(body: &str, size: usize) -> Vec<Piece> {
        let mut reader = AnswerReader::default();
        let mut pieces = Vec::new();
        for chunk in body.as_bytes().chunks(size) {
            reader.push(chunk).unwrap();
            pieces.extend(reader.take_pieces());
        }
        pieces.extend(reader.finish().unwrap());
        pieces
    }

    fn row(value: Value) -> Piece {
        Piece::Row(value.as_object().unwrap().clone())
    }

    #[test]
    fn an_export_answer_gives_the_same_pieces_in_any_chunks() {
        let body = "[\"id\",\"name\"]\n[\"UInt32\",\"String\"]\n[1,\"é\"]\n[2,null]\n";
        let whole = pieces_in_chunks(body, body.len());
        assert_eq!(
            whole,
            vec![
                Piece::Columns(vec!["id".to_string(), "name".to_string()]),
                row(json!({"id": 1, "name": "é"})),
                row(json!({"id": 2, "name": null})),
            ]
        );
        for size in 1..body.len() {
            assert_eq!(
                pieces_in_chunks(body, size),
                whole,
                "chunks of {size} bytes"
            );
        }
    }

    #[test]
    fn an_export_answer_with_no_rows_still_gives_its_columns() {
        let pieces = pieces_in_chunks("[\"a\"]\n[\"UInt8\"]\n", 3);
        assert_eq!(pieces, vec![Piece::Columns(vec!["a".to_string()])]);
    }

    #[test]
    fn a_text_answer_gives_the_rows_text_rows_gives() {
        for body in ["1\n\n2\n\n", "\n", "", "a\n", "x", "[\"a\"]\nx\n"] {
            let (fields, rows) = text_rows(body);
            let expected = match fields.is_empty() {
                true => vec![Piece::Columns(Vec::new())],
                false => std::iter::once(Piece::Columns(vec!["result".to_string()]))
                    .chain(rows.into_iter().map(Piece::Row))
                    .collect(),
            };
            assert_eq!(pieces_in_chunks(body, 1), expected, "{body:?}");
        }
    }

    #[test]
    fn a_row_that_is_not_json_fails_the_export() {
        let mut reader = AnswerReader::default();
        assert!(reader.push(b"[\"a\"]\n[\"UInt8\"]\n[1\n").is_err());
    }

    #[test]
    fn a_malformed_line_stops_the_export_after_the_rows_before_it() {
        let body = "[\"id\"]\n[\"UInt32\"]\n[1]\n[2\n[3]\n";
        let mut reader = AnswerReader::default();
        let mut pieces = Vec::new();
        let mut failure = None;
        for chunk in body.as_bytes().chunks(4) {
            match reader.push(chunk) {
                Ok(()) => pieces.extend(reader.take_pieces()),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        assert_eq!(
            failure.as_deref(),
            Some("The answer could not be read"),
            "the malformed line is reported"
        );
        assert_eq!(
            pieces,
            vec![
                Piece::Columns(vec!["id".to_string()]),
                row(json!({"id": 1})),
            ],
            "the rows before the bad line are kept, nothing after it"
        );
    }

    #[test]
    fn an_empty_export_answer_gives_no_rows() {
        for size in [1, 2, 64] {
            assert_eq!(
                pieces_in_chunks("", size),
                vec![Piece::Columns(Vec::new())],
                "chunks of {size} bytes"
            );
        }
        // A bare line break is an empty text answer too: no rows, no columns.
        assert_eq!(pieces_in_chunks("\n", 1), vec![Piece::Columns(Vec::new())]);
    }

    #[test]
    fn a_multi_byte_character_split_at_any_byte_is_read_whole() {
        // The emoji is 4 bytes and the CJK characters 3 each: the split can fall inside any of them.
        let body = "[\"名前\",\"😀\"]\n[\"String\",\"String\"]\n[\"日本語😀\",\"é😀日本\"]\n";
        let expected = vec![
            Piece::Columns(vec!["名前".to_string(), "😀".to_string()]),
            row(json!({"名前": "日本語😀", "😀": "é😀日本"})),
        ];
        assert_eq!(pieces_in_chunks(body, body.len()), expected);
        for split in 1..body.len() {
            let (head, tail) = body.as_bytes().split_at(split);
            let mut reader = AnswerReader::default();
            let mut pieces = Vec::new();
            reader.push(head).unwrap();
            pieces.extend(reader.take_pieces());
            reader.push(tail).unwrap();
            pieces.extend(reader.take_pieces());
            pieces.extend(reader.finish().unwrap());
            assert_eq!(pieces, expected, "split after byte {split}");
        }
    }

    /// Needs a ClickHouse server on `FLASHDB_TEST_CH` (`host:port`), with the
    /// `default` account and no password.
    #[tokio::test]
    #[ignore]
    async fn a_clickhouse_server_runs_reads_writes_and_lists_its_tables() {
        use crate::core::engine::drivers::Conn;
        let Ok(address) = std::env::var("FLASHDB_TEST_CH") else {
            eprintln!("skipped: set FLASHDB_TEST_CH=host:port to run this test");
            return;
        };
        let (host, port) = address.rsplit_once(':').unwrap();
        let config = ConnectionConfig {
            id: "ch".to_string(),
            name: "ch".to_string(),
            driver: crate::core::model::driver::Driver::ClickHouse,
            host: host.to_string(),
            port: port.parse().unwrap(),
            user: "default".to_string(),
            database: String::new(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();
        // Left over from a run that failed part way: start from nothing.
        conn.run_script("DROP DATABASE IF EXISTS flashdb_test")
            .await
            .unwrap();
        conn.run_script(
            "CREATE DATABASE IF NOT EXISTS flashdb_test; \
            CREATE TABLE IF NOT EXISTS flashdb_test.items (id UInt32, name String) \
            ENGINE = MergeTree() ORDER BY id",
        )
        .await
        .unwrap();
        conn.run_script("INSERT INTO flashdb_test.items VALUES (1, 'alpha'), (2, 'beta')")
            .await
            .unwrap();
        let out = conn
            .run_query("SELECT id, name FROM flashdb_test.items ORDER BY id")
            .await
            .unwrap();
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[1]["name"], json!("beta"));
        assert!(
            conn.schemas()
                .await
                .unwrap()
                .contains(&"flashdb_test".to_string())
        );
        let columns = conn.columns("flashdb_test", "items").await.unwrap();
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0]["column_name"], json!("id"));
        assert_eq!(columns[0]["ordinal_position"], json!(1));
        assert_eq!(
            conn.primary_keys("flashdb_test", "items").await.unwrap()[0]["column_name"],
            json!("id")
        );
        assert!(conn.transaction(&["SELECT 1".to_string()]).await.is_err());
        let tables = conn.tables("flashdb_test").await.unwrap();
        assert!(
            tables.iter().any(
                |t| t["table_name"] == json!("items") && t["table_type"] == json!("BASE TABLE")
            )
        );
        let source = conn
            .object_source("table", "flashdb_test", "items", "items")
            .await
            .unwrap();
        assert!(
            source.starts_with("CREATE TABLE flashdb_test.items"),
            "{source}"
        );
        let indexes = conn.indexes("flashdb_test", "items").await.unwrap();
        assert_eq!(indexes[0]["indexdef"], json!("id"));
        assert_eq!(
            conn.count("flashdb_test", "items", None, None)
                .await
                .unwrap(),
            2
        );

        // A read-only session is refused by the server, not by our reading of the text.
        let reader = Conn::open_for_reading(&config).await.unwrap();
        assert!(
            reader
                .run_script("INSERT INTO flashdb_test.items VALUES (3, 'gamma')")
                .await
                .is_err()
        );
        assert_eq!(
            reader
                .count("flashdb_test", "items", None, None)
                .await
                .unwrap(),
            2
        );
        drop(reader);

        // A statement whose caller gave up is stopped on the server.
        let gave_up = tokio::time::timeout(
            Duration::from_millis(300),
            conn.run_query("SELECT sleep(3) AS s FROM system.numbers LIMIT 1"),
        )
        .await;
        assert!(gave_up.is_err());
        // The server takes a few seconds to notice the kill and end the sleep.
        let mut left = json!(1);
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let out = conn
                .run_query("SELECT count() AS n FROM system.processes WHERE query LIKE '%sleep(3)%' AND query NOT LIKE '%system.processes%'")
                .await
                .unwrap();
            left = out.rows[0]["n"].clone();
            if left == json!(0) {
                break;
            }
        }
        assert_eq!(left, json!(0));
        conn.run_script("DROP DATABASE flashdb_test").await.unwrap();
    }

    #[test]
    fn a_password_never_goes_over_plain_http_to_another_host() {
        assert!(plain_http_would_expose("db.example.com", "pw", false));
        assert!(plain_http_would_expose("10.0.0.5", "pw", false));
        assert!(!plain_http_would_expose("db.example.com", "pw", true));
        assert!(!plain_http_would_expose("localhost", "pw", false));
        assert!(!plain_http_would_expose("127.0.0.1", "pw", false));
        assert!(!plain_http_would_expose("[::1]", "pw", false));
        assert!(!plain_http_would_expose("db.example.com", "", false));
    }
}
