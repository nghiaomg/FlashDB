use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    Postgres,
    MySql,
    DuckDb,
    MongoDb,
    Redis,
}

impl Default for Driver {
    fn default() -> Self {
        Driver::Postgres
    }
}

impl Driver {
    pub fn as_str(self) -> &'static str {
        match self {
            Driver::Postgres => "postgres",
            Driver::MySql => "mysql",
            Driver::DuckDb => "duckdb",
            Driver::MongoDb => "mongodb",
            Driver::Redis => "redis",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Driver::Postgres => 5432,
            Driver::MySql => 3306,
            Driver::DuckDb => 0,
            Driver::MongoDb => 27017,
            Driver::Redis => 6379,
        }
    }

    pub fn is_sql(self) -> bool {
        matches!(self, Driver::Postgres | Driver::MySql | Driver::DuckDb)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SslSetting {
    Bool(bool),
    Mode(String),
}

impl SslSetting {
    pub fn is_enabled(&self) -> bool {
        match self {
            SslSetting::Bool(v) => *v,
            SslSetting::Mode(v) => {
                let v = v.to_ascii_lowercase();
                v == "require" || v == "prefer" || v == "true" || v == "on" || v == "1"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnectionConfig {
    pub id: String,
    pub name: String,
    pub driver: Driver,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: String,
    pub ssl: Option<SslSetting>,
    pub connection_timeout_millis: Option<u64>,
    pub statement_timeout: Option<u64>,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        ConnectionConfig {
            id: String::new(),
            name: String::new(),
            driver: Driver::Postgres,
            host: "localhost".to_string(),
            port: Driver::Postgres.default_port(),
            database: String::new(),
            user: String::new(),
            password: String::new(),
            ssl: None,
            connection_timeout_millis: None,
            statement_timeout: None,
            options: BTreeMap::new(),
        }
    }
}

impl ConnectionConfig {
    pub fn normalized(mut self) -> Self {
        if self.host.trim().is_empty() && self.driver != Driver::DuckDb {
            self.host = "localhost".to_string();
        }
        if self.port == 0 && self.driver != Driver::DuckDb {
            self.port = self.driver.default_port();
        }
        if self.driver == Driver::Redis && self.database.trim().is_empty() {
            self.database = "0".to_string();
        }
        self
    }

    pub fn option(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(rename = "dataTypeID")]
    pub data_type_id: i32,
}

#[derive(Debug, Clone, Default)]
pub struct QueryOutput {
    pub fields: Vec<Field>,
    pub rows: Vec<Map<String, Value>>,
    pub affected: u64,
    pub command: String,
}

impl QueryOutput {
    pub fn last_row_output(outputs: Vec<QueryOutput>) -> QueryOutput {
        let mut fallback = QueryOutput::default();
        let mut found: Option<QueryOutput> = None;
        for out in outputs {
            if !out.fields.is_empty() || !out.rows.is_empty() {
                found = Some(out.clone());
            }
            fallback = out;
        }
        found.unwrap_or(fallback)
    }
}

pub fn quote_ident(driver: Driver, ident: &str) -> String {
    match driver {
        Driver::MySql => format!("`{}`", ident.replace('`', "``")),
        Driver::Postgres | Driver::DuckDb => format!("\"{}\"", ident.replace('"', "\"\"")),
        Driver::MongoDb | Driver::Redis => ident.to_string(),
    }
}

pub fn quote_qualified(driver: Driver, parts: &[&str]) -> String {
    parts
        .iter()
        .map(|p| quote_ident(driver, p))
        .collect::<Vec<_>>()
        .join(".")
}

pub fn string_literal(driver: Driver, value: &str) -> String {
    let escaped = match driver {
        Driver::MySql => value.replace('\\', "\\\\").replace('\'', "''"),
        Driver::Postgres | Driver::DuckDb | Driver::MongoDb | Driver::Redis => {
            value.replace('\'', "''")
        }
    };
    format!("'{escaped}'")
}

pub fn text_cast(driver: Driver, expr: &str) -> String {
    match driver {
        Driver::Postgres => format!("{expr}::text"),
        Driver::MySql => format!("CONVERT({expr} USING utf8mb4)"),
        Driver::DuckDb => format!("CAST({expr} AS VARCHAR)"),
        Driver::MongoDb | Driver::Redis => expr.to_string(),
    }
}

pub fn uuid_expr(driver: Driver) -> &'static str {
    match driver {
        Driver::Postgres => "gen_random_uuid()",
        Driver::MySql => "UUID()",
        Driver::DuckDb => "uuid()",
        Driver::MongoDb | Driver::Redis => "",
    }
}

pub fn supports_ilike(driver: Driver) -> bool {
    matches!(driver, Driver::Postgres | Driver::DuckDb)
}

pub fn order_by_clause(driver: Driver, order_by: Option<&str>, direction: &str) -> Option<String> {
    let order_by = order_by?.trim();
    if order_by.is_empty() {
        return None;
    }
    let parts: Vec<&str> = order_by.split('.').collect();
    if parts.len() > 2 {
        return None;
    }
    for part in &parts {
        let mut chars = part.chars();
        let first = chars.next()?;
        if !(first.is_ascii_alphabetic() || first == '_') {
            return None;
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
    }
    let dir = if direction.eq_ignore_ascii_case("DESC") {
        "DESC"
    } else {
        "ASC"
    };
    Some(format!(
        " ORDER BY {} {dir}",
        quote_qualified(driver, &parts)
    ))
}

pub fn leading_keyword(sql: &str) -> Option<String> {
    let mut rest = sql.trim_start();
    loop {
        if rest.starts_with("--") {
            match rest.find('\n') {
                Some(pos) => rest = rest[pos + 1..].trim_start(),
                None => return None,
            }
        } else if rest.starts_with("/*") {
            match rest.find("*/") {
                Some(pos) => rest = rest[pos + 2..].trim_start(),
                None => return None,
            }
        } else {
            break;
        }
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
        .collect();
    if word.is_empty() {
        None
    } else {
        Some(word.to_ascii_uppercase())
    }
}

pub fn split_sql_statements(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && quote == '\'' {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    if i + 1 < chars.len() && chars[i + 1] == quote {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
        } else if c == '-' && i + 1 < chars.len() && chars[i + 1] == '-' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else if c == '$' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j < chars.len() && chars[j] == '$' {
                let tag: Vec<char> = chars[i..=j].to_vec();
                let mut k = j + 1;
                let mut end = None;
                while k + tag.len() <= chars.len() {
                    if chars[k..k + tag.len()] == tag[..] {
                        end = Some(k);
                        break;
                    }
                    k += 1;
                }
                i = match end {
                    Some(k) => k + tag.len(),
                    None => j + 1,
                };
            } else {
                i += 1;
            }
        } else if c == ';' {
            let stmt: String = chars[start..i].iter().collect();
            if !stmt.trim().is_empty() {
                out.push(stmt.trim().to_string());
            }
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    let tail: String = chars[start..].iter().collect();
    if !tail.trim().is_empty() {
        out.push(tail.trim().to_string());
    }
    out
}

pub enum DuckDbTarget {
    Memory,
    File(PathBuf),
}

pub fn duckdb_target(database: &str) -> DuckDbTarget {
    let trimmed = database.trim();
    if trimmed.is_empty() || trimmed == ":memory:" || trimmed == ":memory" {
        DuckDbTarget::Memory
    } else {
        DuckDbTarget::File(PathBuf::from(trimmed))
    }
}

pub fn parse_pg_array(input: &str) -> Option<Vec<Option<String>>> {
    let text = input.trim();
    if !text.starts_with('{') || !text.ends_with('}') {
        return None;
    }
    let inner = &text[1..text.len() - 1];
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    if inner.contains('{') {
        return None;
    }
    let chars: Vec<char> = inner.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == ',' {
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            i += 1;
            let mut value = String::new();
            while i < chars.len() {
                match chars[i] {
                    '\\' if i + 1 < chars.len() => {
                        value.push(chars[i + 1]);
                        i += 2;
                    }
                    '"' => {
                        i += 1;
                        break;
                    }
                    c => {
                        value.push(c);
                        i += 1;
                    }
                }
            }
            out.push(Some(value));
        } else {
            let mut value = String::new();
            while i < chars.len() && chars[i] != ',' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    value.push(chars[i + 1]);
                    i += 2;
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
            let trimmed = value.trim().to_string();
            if trimmed.eq_ignore_ascii_case("NULL") {
                out.push(None);
            } else {
                out.push(Some(trimmed));
            }
        }
        while i < chars.len() && chars[i] != ',' {
            i += 1;
        }
    }
    Some(out)
}

pub fn pg_array_element_oid(oid: u32) -> Option<u32> {
    let element = match oid {
        1000 => 16,
        1001 => 17,
        1003 => 19,
        1005 => 21,
        1007 => 23,
        1009 => 25,
        1014 => 1042,
        1015 => 1043,
        1016 => 20,
        1021 => 700,
        1022 => 701,
        1028 => 26,
        1040 => 829,
        1041 => 650,
        1115 => 1114,
        1182 => 1082,
        1183 => 1083,
        1184 => 1184,
        1185 => 1184,
        1187 => 1186,
        1231 => 1700,
        1270 => 1266,
        199 => 114,
        2951 => 2950,
        3807 => 3802,
        _ => return None,
    };
    Some(element)
}

pub fn decode_pg_text(oid: u32, text: &str) -> Value {
    match oid {
        16 => Value::Bool(matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "t" | "true" | "1" | "y" | "yes" | "on"
        )),
        20 => Value::String(text.to_string()),
        21 | 23 | 26 | 27 => text
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(text.to_string())),
        700 | 701 => text
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(text.to_string())),
        1700 => Value::String(text.to_string()),
        114 | 3802 => {
            serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
        }
        1186 => decode_pg_interval(text),
        _ => {
            if let Some(element_oid) = pg_array_element_oid(oid) {
                if let Some(items) = parse_pg_array(text) {
                    return Value::Array(
                        items
                            .into_iter()
                            .map(|item| match item {
                                Some(v) => decode_pg_text(element_oid, &v),
                                None => Value::Null,
                            })
                            .collect(),
                    );
                }
            }
            Value::String(text.to_string())
        }
    }
}

pub(crate) fn interval_json(months: i64, days: i64, micros: i64) -> Value {
    json!({
        "__interval": {
            "months": months,
            "days": days,
            "micros": micros
        }
    })
}

pub fn decode_pg_interval(text: &str) -> Value {
    match parse_interval(text) {
        Some((months, days, micros)) => interval_json(months, days, micros),
        None => Value::String(text.to_string()),
    }
}

fn parse_interval(text: &str) -> Option<(i64, i64, i64)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if unsigned.starts_with('P') || unsigned.starts_with('p') {
        parse_iso_interval(trimmed)
    } else {
        parse_word_interval(trimmed)
    }
}

fn take_number(buf: &mut String) -> Option<f64> {
    if buf.is_empty() {
        return None;
    }
    let value = buf.parse::<f64>().ok()?;
    buf.clear();
    Some(value)
}

fn parse_iso_interval(text: &str) -> Option<(i64, i64, i64)> {
    let (sign, body) = match text.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, text),
    };
    let body = body.strip_prefix('P').or_else(|| body.strip_prefix('p'))?;
    let mut months = 0f64;
    let mut days = 0f64;
    let mut micros = 0f64;
    let mut buf = String::new();
    let mut in_time = false;
    let mut any = false;
    for ch in body.chars() {
        match ch {
            'T' | 't' => {
                if !buf.is_empty() {
                    return None;
                }
                in_time = true;
            }
            'Y' | 'y' => {
                let n = take_number(&mut buf)?;
                months += n * 12.0;
                any = true;
            }
            'M' | 'm' => {
                let n = take_number(&mut buf)?;
                if in_time {
                    micros += n * 60_000_000.0;
                } else {
                    months += n;
                }
                any = true;
            }
            'W' | 'w' => {
                let n = take_number(&mut buf)?;
                days += n * 7.0;
                any = true;
            }
            'D' | 'd' => {
                let n = take_number(&mut buf)?;
                days += n;
                any = true;
            }
            'H' | 'h' => {
                let n = take_number(&mut buf)?;
                micros += n * 3_600_000_000.0;
                any = true;
            }
            'S' | 's' => {
                let n = take_number(&mut buf)?;
                micros += n * 1_000_000.0;
                any = true;
            }
            c if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' => buf.push(c),
            _ => return None,
        }
    }
    if !buf.is_empty() || !any {
        return None;
    }
    Some((
        sign * months as i64,
        sign * days as i64,
        sign * micros as i64,
    ))
}

fn parse_hms(token: &str) -> Option<i64> {
    let negative = token.starts_with('-');
    let body = token.strip_prefix('-').unwrap_or(token);
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let hours: f64 = parts[0].parse().ok()?;
    let minutes: f64 = parts[1].parse().ok()?;
    let seconds: f64 = if parts.len() == 3 {
        parts[2].parse().ok()?
    } else {
        0.0
    };
    let micros = (hours * 3600.0 + minutes * 60.0 + seconds) * 1_000_000.0;
    let micros = micros.round() as i64;
    Some(if negative { -micros } else { micros })
}

fn parse_word_interval(text: &str) -> Option<(i64, i64, i64)> {
    let mut body = text.trim();
    if let Some(rest) = body.strip_prefix('@') {
        body = rest.trim();
    }
    let negative = body.ends_with("ago");
    if negative {
        body = body[..body.len().saturating_sub(3)].trim_end();
    }
    let mut months = 0f64;
    let mut days = 0f64;
    let mut micros = 0f64;
    let mut found = false;
    let tokens: Vec<&str> = body.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() {
        if let Some(hms) = parse_hms(tokens[i]) {
            micros += hms as f64;
            found = true;
            i += 1;
            continue;
        }
        let number: f64 = match tokens[i].parse() {
            Ok(v) => v,
            Err(_) => return None,
        };
        if i + 1 >= tokens.len() {
            return None;
        }
        let unit = tokens[i + 1].trim_end_matches('s').to_ascii_lowercase();
        match unit.as_str() {
            "year" => months += number * 12.0,
            "mon" | "month" => months += number,
            "week" => days += number * 7.0,
            "day" => days += number,
            "hour" => micros += number * 3_600_000_000.0,
            "min" | "minute" => micros += number * 60_000_000.0,
            "sec" | "second" => micros += number * 1_000_000.0,
            _ => return None,
        }
        found = true;
        i += 2;
    }
    if !found {
        return None;
    }
    let sign = if negative { -1.0 } else { 1.0 };
    Some((
        (months * sign) as i64,
        (days * sign) as i64,
        (micros * sign) as i64,
    ))
}

pub fn parse_pg_count(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

pub fn format_date_days(days: i32) -> String {
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn format_time_micros(total: i64) -> String {
    let negative = total < 0;
    let value = total.unsigned_abs();
    let hours = value / 3_600_000_000;
    let minutes = (value / 60_000_000) % 60;
    let seconds = (value / 1_000_000) % 60;
    let micros = value % 1_000_000;
    let sign = if negative { "-" } else { "" };
    if micros == 0 {
        format!("{sign}{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{micros:06}")
    }
}

pub fn format_timestamp_micros(micros: i64) -> String {
    let days = micros.div_euclid(86_400_000_000);
    let rem = micros.rem_euclid(86_400_000_000);
    format!(
        "{} {}",
        format_date_days(days.clamp(i32::MIN as i64, i32::MAX as i64) as i32),
        format_time_micros(rem)
    )
}

pub fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("\\x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn default_preferences() -> Value {
    json!({
        "theme": "light",
        "language": "en",
        "queryHistory": [],
        "deleteHistory": [],
        "renameHistory": [],
        "sidebarWidth": 280,
        "sidebarHeight": 220
    })
}

pub fn default_root() -> Value {
    json!({
        "connections": [],
        "activeConnectionId": null,
        "snippets": default_snippets(),
        "preferences": default_preferences()
    })
}

pub fn default_snippets() -> Value {
    let now = 1_700_000_000_000i64;
    json!([
        {
            "id": "snip-default-tables-size",
            "name": "Top 20 largest tables",
            "folder": "schema",
            "sql": "-- Top 20 largest tables by total size\nSELECT\n  schemaname AS schema,\n  relname AS table_name,\n  pg_size_pretty(pg_total_relation_size(relid)) AS total_size,\n  pg_size_pretty(pg_relation_size(relid)) AS table_size,\n  pg_size_pretty(pg_indexes_size(relid)) AS index_size,\n  n_live_tup AS row_estimate\nFROM pg_stat_user_tables\nORDER BY pg_total_relation_size(relid) DESC\nLIMIT 20;",
            "description": "Quickly find heavy tables in a database.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-active-queries",
            "name": "Currently running queries",
            "folder": "monitor",
            "sql": "-- Currently running queries (with duration in seconds)\nSELECT\n  pid,\n  now() - pg_stat_activity.query_start AS duration,\n  state,\n  wait_event_type,\n  wait_event,\n  query\nFROM pg_stat_activity\nWHERE (now() - pg_stat_activity.query_start) > interval '1 second'\n  AND state IS NOT NULL\n  AND datname = current_database()\nORDER BY duration DESC;",
            "description": "Inspect long-running queries blocking your app.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-kill",
            "name": "Kill query by pid",
            "folder": "monitor",
            "sql": "-- Replace <pid> with the target process id\nSELECT pg_cancel_backend(<pid>);\n-- Forceful termination if cancel does not work:\n-- SELECT pg_terminate_backend(<pid>);",
            "description": "Cancel a running query without restarting the server.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-explain",
            "name": "EXPLAIN ANALYZE wrapper",
            "folder": "debug",
            "sql": "-- Paste your query below\nEXPLAIN (ANALYZE, BUFFERS, VERBOSE, FORMAT TEXT)\nSELECT 1;",
            "description": "Standard EXPLAIN ANALYZE for performance debugging.",
            "createdAt": now,
            "updatedAt": now
        },
        {
            "id": "snip-default-locks",
            "name": "Active locks",
            "folder": "monitor",
            "sql": "-- Lock contention\nSELECT\n  blocked_locks.pid AS blocked_pid,\n  blocked_activity.usename AS blocked_user,\n  blocking_locks.pid AS blocking_pid,\n  blocking_activity.usename AS blocking_user,\n  blocked_activity.query AS blocked_statement,\n  blocking_activity.query AS blocking_statement,\n  blocked_activity.application_name AS blocked_application\nFROM pg_catalog.pg_locks blocked_locks\nJOIN pg_catalog.pg_stat_activity blocked_activity\n  ON blocked_activity.pid = blocked_locks.pid\nJOIN pg_catalog.pg_locks blocking_locks\n  ON blocking_locks.locktype = blocked_locks.locktype\n AND blocking_locks.database IS NOT DISTINCT FROM blocked_locks.database\n AND blocking_locks.relation IS NOT DISTINCT FROM blocked_locks.relation\n AND blocking_locks.page IS NOT DISTINCT FROM blocked_locks.page\n AND blocking_locks.tuple IS NOT DISTINCT FROM blocked_locks.tuple\n AND blocking_locks.virtualxid IS NOT DISTINCT FROM blocked_locks.virtualxid\n AND blocking_locks.transactionid IS NOT DISTINCT FROM blocked_locks.transactionid\n AND blocking_locks.classid IS NOT DISTINCT FROM blocked_locks.classid\n AND blocking_locks.objid IS NOT DISTINCT FROM blocked_locks.objid\n AND blocking_locks.objsubid IS NOT DISTINCT FROM blocked_locks.objsubid\n AND blocking_locks.pid != blocked_locks.pid\nJOIN pg_catalog.pg_stat_activity blocking_activity\n  ON blocking_activity.pid = blocking_locks.pid\nWHERE NOT blocked_locks.granted;",
            "description": "Find which query is blocking another.",
            "createdAt": now,
            "updatedAt": now
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_quoting_per_dialect() {
        assert_eq!(quote_ident(Driver::Postgres, r#"a"b"#), r#""a""b""#);
        assert_eq!(quote_ident(Driver::MySql, "a`b"), "`a``b`");
        assert_eq!(
            quote_qualified(Driver::DuckDb, &["main", "events"]),
            r#""main"."events""#
        );
        assert_eq!(
            quote_qualified(Driver::MySql, &["app", "customers"]),
            "`app`.`customers`"
        );
    }

    #[test]
    fn mysql_literal_escaping() {
        assert_eq!(string_literal(Driver::MySql, r"a\b'c"), r"'a\\b''c'");
        assert_eq!(string_literal(Driver::Postgres, r"a\b'c"), r"'a\b''c'");
        assert_eq!(string_literal(Driver::DuckDb, "it's"), "'it''s'");
    }

    #[test]
    fn dialect_casts_and_uuid_functions() {
        assert_eq!(text_cast(Driver::Postgres, "x"), "x::text");
        assert_eq!(text_cast(Driver::MySql, "x"), "CONVERT(x USING utf8mb4)");
        assert_eq!(text_cast(Driver::DuckDb, "x"), "CAST(x AS VARCHAR)");
        assert_eq!(uuid_expr(Driver::Postgres), "gen_random_uuid()");
        assert_eq!(uuid_expr(Driver::MySql), "UUID()");
        assert_eq!(uuid_expr(Driver::DuckDb), "uuid()");
        assert!(supports_ilike(Driver::Postgres));
        assert!(supports_ilike(Driver::DuckDb));
        assert!(!supports_ilike(Driver::MySql));
    }

    #[test]
    fn duckdb_target_resolution() {
        assert!(matches!(duckdb_target(":memory:"), DuckDbTarget::Memory));
        assert!(matches!(duckdb_target("   "), DuckDbTarget::Memory));
        assert!(matches!(
            duckdb_target("data.duckdb"),
            DuckDbTarget::File(p) if p == PathBuf::from("data.duckdb")
        ));
    }

    #[test]
    fn order_by_validation() {
        assert_eq!(
            order_by_clause(Driver::Postgres, Some("created_at"), "DESC"),
            Some(r#" ORDER BY "created_at" DESC"#.to_string())
        );
        assert_eq!(
            order_by_clause(Driver::MySql, Some("c.id"), "asc"),
            Some(" ORDER BY `c`.`id` ASC".to_string())
        );
        assert_eq!(
            order_by_clause(Driver::DuckDb, Some("id; DROP TABLE x"), "ASC"),
            None
        );
        assert_eq!(
            order_by_clause(Driver::Postgres, Some("a.b.c"), "ASC"),
            None
        );
        assert_eq!(order_by_clause(Driver::Postgres, None, "ASC"), None);
    }

    #[test]
    fn leading_keyword_skips_comments() {
        assert_eq!(
            leading_keyword("  -- note\n /* block */ SELECT 1").as_deref(),
            Some("SELECT")
        );
        assert_eq!(
            leading_keyword("/* only a comment */ UPDATE t SET a = 1").as_deref(),
            Some("UPDATE")
        );
        assert_eq!(leading_keyword("-- nothing else"), None);
    }

    #[test]
    fn split_sql_statements_handles_quotes_and_comments() {
        let sql = "SELECT ';' AS x; -- a; comment\nSELECT 2; /* block; */ SELECT 3";
        assert_eq!(split_sql_statements(sql).len(), 3);
        let function =
            "CREATE FUNCTION f() RETURNS void AS $$ BEGIN; END; $$ LANGUAGE plpgsql; SELECT 1;";
        let parts = split_sql_statements(function);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].contains("BEGIN; END;"));
        assert_eq!(leading_keyword(&parts[0]).as_deref(), Some("CREATE"));
    }

    #[test]
    fn pg_array_literal_parsing() {
        assert_eq!(
            parse_pg_array("{1,2,NULL}"),
            Some(vec![Some("1".into()), Some("2".into()), None])
        );
        assert_eq!(
            parse_pg_array(r#"{"a \"b\"","c,d","NULL"}"#),
            Some(vec![
                Some(r#"a "b""#.into()),
                Some("c,d".into()),
                Some("NULL".into())
            ])
        );
        assert_eq!(parse_pg_array("{}"), Some(Vec::new()));
        assert_eq!(parse_pg_array("not an array"), None);
    }

    #[test]
    fn pg_text_values_decode_by_type() {
        assert_eq!(decode_pg_text(23, "42"), json!(42));
        assert_eq!(
            decode_pg_text(20, "9007199254740993"),
            json!("9007199254740993")
        );
        assert_eq!(decode_pg_text(16, "t"), json!(true));
        assert_eq!(decode_pg_text(16, "f"), json!(false));
        assert_eq!(decode_pg_text(114, r#"{"a":[1,2]}"#), json!({"a":[1,2]}));
        assert_eq!(decode_pg_text(1007, "{1,2,NULL}"), json!([1, 2, null]));
        assert_eq!(decode_pg_text(1700, "12.500"), json!("12.500"));
        assert_eq!(decode_pg_text(25, "hello"), json!("hello"));
        assert_eq!(
            decode_pg_text(1009, r#"{"a b",NULL,"c,d"}"#),
            json!(["a b", null, "c,d"])
        );
        assert_eq!(
            decode_pg_text(1184, "2024-01-02 03:04:05+00"),
            json!("2024-01-02 03:04:05+00")
        );
    }

    #[test]
    fn pg_intervals_are_locale_neutral_on_the_wire() {
        let expected =
            json!({"__interval": {"months": 14, "days": 3, "micros": 14_706_789_000i64}});
        assert_eq!(
            decode_pg_text(1186, "1 year 2 mons 3 days 04:05:06.789"),
            expected
        );
        assert_eq!(
            decode_pg_text(1186, "@ 1 year 2 mons 3 days 04:05:06.789"),
            expected
        );
        assert_eq!(decode_pg_text(1186, "P1Y2M3DT4H5M6.789S"), expected);
        assert_eq!(
            decode_pg_text(1187, r#"{"1 year",NULL}"#),
            json!([
                {"__interval": {"months": 12, "days": 0, "micros": 0}},
                null
            ])
        );
        assert_eq!(
            decode_pg_text(1186, "-1 days -02:00:00"),
            json!({"__interval": {"months": 0, "days": -1, "micros": -7_200_000_000i64}})
        );
        assert_eq!(decode_pg_text(1186, "1 century"), json!("1 century"));
    }
}
