use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};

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
                v == "require"
                    || v == "prefer"
                    || v == "verify-ca"
                    || v == "verify-full"
                    || v == "true"
                    || v == "on"
                    || v == "1"
            }
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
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

    // SSH bastion (all optional for backward compatibility with existing profiles).
    #[serde(default)]
    pub ssh_enabled: bool,
    #[serde(default)]
    pub ssh_host: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default)]
    pub ssh_auth_method: String,
    #[serde(default)]
    pub ssh_password: String,
    #[serde(default)]
    pub ssh_private_key_path: String,
    #[serde(default)]
    pub ssh_passphrase: String,

    // TLS / mutual TLS certificate paths.
    #[serde(default)]
    pub ssl_mode: String,
    #[serde(default)]
    pub ca_cert_path: String,
    #[serde(default)]
    pub client_cert_path: String,
    #[serde(default)]
    pub client_key_path: String,
}

fn default_ssh_port() -> u16 {
    22
}

/// Deliberately manual: derived `Debug` would print `password` in logs/panics.
impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let password = if self.password.is_empty() {
            ""
        } else {
            "[REDACTED]"
        };
        f.debug_struct("ConnectionConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("driver", &self.driver)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &password)
            .field("ssl", &self.ssl)
            .field("connectionTimeoutMillis", &self.connection_timeout_millis)
            .field("statementTimeout", &self.statement_timeout)
            .field("options", &self.options)
            .field("sshEnabled", &self.ssh_enabled)
            .field("sshHost", &self.ssh_host)
            .field("sshPort", &self.ssh_port)
            .field("sshUser", &self.ssh_user)
            .field("sshAuthMethod", &self.ssh_auth_method)
            .field("sshPassword", &secret(&self.ssh_password))
            .field("sshPrivateKeyPath", &self.ssh_private_key_path)
            .field("sshPassphrase", &secret(&self.ssh_passphrase))
            .field("sslMode", &self.ssl_mode)
            .field("caCertPath", &self.ca_cert_path)
            .field("clientCertPath", &self.client_cert_path)
            .field("clientKeyPath", &self.client_key_path)
            .finish()
    }
}

fn secret(value: &str) -> &'static str {
    if value.is_empty() { "" } else { "[REDACTED]" }
}

/// How strictly a driver must validate a server certificate.
///
/// Defaults to full verification whenever TLS is enabled. Certificate
/// validation is only relaxed by an explicit per-profile `insecureTls` opt-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsPolicy {
    Disabled,
    VerifyFull,
    VerifyCa,
    Insecure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsVerification {
    pub accept_invalid_certs: bool,
    pub accept_invalid_hostnames: bool,
}

impl TlsPolicy {
    pub fn verification(self) -> TlsVerification {
        match self {
            TlsPolicy::Disabled => TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: false,
            },
            TlsPolicy::VerifyFull => TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: false,
            },
            // `verify-ca` checks the chain but, by PostgreSQL semantics, not the hostname.
            TlsPolicy::VerifyCa => TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: true,
            },
            // Only reachable through an explicit `insecureTls=true` profile option.
            TlsPolicy::Insecure => TlsVerification {
                accept_invalid_certs: true,
                accept_invalid_hostnames: true,
            },
        }
    }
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
            ssh_enabled: false,
            ssh_host: String::new(),
            ssh_port: 22,
            ssh_user: String::new(),
            ssh_auth_method: String::new(),
            ssh_password: String::new(),
            ssh_private_key_path: String::new(),
            ssh_passphrase: String::new(),
            ssl_mode: String::new(),
            ca_cert_path: String::new(),
            client_cert_path: String::new(),
            client_key_path: String::new(),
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

    /// Case-insensitive boolean lookup for connection options. Fails closed:
    /// if duplicate case-insensitive keys disagree, the option is not enabled.
    pub fn option_bool(&self, key: &str) -> bool {
        let mut found = false;
        for (name, value) in &self.options {
            if name.eq_ignore_ascii_case(key) {
                found = true;
                if !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "1" | "true" | "on" | "yes"
                ) {
                    return false;
                }
            }
        }
        found
    }

    /// Resolve TLS strictness. Never fails open: an enabled SSL setting always
    /// yields certificate verification unless the profile explicitly opts out.
    pub fn tls_policy(&self) -> TlsPolicy {
        if !self
            .ssl
            .as_ref()
            .map(|ssl| ssl.is_enabled())
            .unwrap_or(false)
        {
            return TlsPolicy::Disabled;
        }
        if self.option_bool("insecureTls") {
            return TlsPolicy::Insecure;
        }
        match self.ssl.as_ref() {
            Some(SslSetting::Mode(mode)) if mode.eq_ignore_ascii_case("verify-ca") => {
                TlsPolicy::VerifyCa
            }
            _ => TlsPolicy::VerifyFull,
        }
    }
}

/// Remove URI userinfo and `password=` parameters from free-form error text.
pub fn redact_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if let Some(remaining) = text[index..].find("://") {
            let scheme_start = index + remaining;
            let authority_start = scheme_start + 3;
            let mut authority_end = authority_start;
            while authority_end < bytes.len()
                && !matches!(
                    bytes[authority_end],
                    b'/' | b'?' | b'#' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\''
                )
            {
                authority_end += 1;
            }
            let authority = &text[authority_start..authority_end];
            if authority.contains('@') {
                out.push_str(&text[index..authority_start]);
                let after_at = authority.rfind('@').unwrap() + 1;
                out.push_str("[REDACTED]@");
                out.push_str(&authority[after_at..]);
                index = authority_end;
                continue;
            }
            out.push_str(&text[index..authority_end]);
            index = authority_end;
            continue;
        }
        break;
    }
    out.push_str(&text[index..]);

    // Also strip key/value spellings commonly emitted by URI parsers.
    let keys = ["password=", "pass=", "pwd="];
    let lowered = out.to_ascii_lowercase();
    let mut redacted = String::with_capacity(out.len());
    let mut cursor = 0usize;
    let mut index = 0usize;
    while index < lowered.len() {
        let matched = keys
            .iter()
            .find(|key| lowered[index..].starts_with(**key))
            .map(|key| key.len());
        if let Some(key_len) = matched {
            let value_start = index + key_len;
            let mut value_end = value_start;
            while value_end < lowered.len()
                && !matches!(
                    lowered.as_bytes()[value_end],
                    b'&' | b' ' | b',' | b';' | b'"' | b'\'' | b')'
                )
            {
                value_end += 1;
            }
            if value_end > value_start {
                redacted.push_str(&out[cursor..value_start]);
                redacted.push_str("[REDACTED]");
                cursor = value_end;
                index = value_end;
                continue;
            }
        }
        index += 1;
    }
    redacted.push_str(&out[cursor..]);
    redacted
}

/// Validate a raw SQL fragment contributed by `whereClause`/`joinClause`.
///
/// Only simple predicate/join expressions are accepted: stacked statements,
/// line/block comments and NUL bytes are rejected before concatenation.
pub fn validate_sql_fragment<'a>(
    label: &str,
    value: Option<&'a str>,
) -> Result<Option<&'a str>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.contains('\0') {
        return Err(format!("invalid {label}: NUL byte is not allowed"));
    }
    if trimmed.contains(';') {
        return Err(format!(
            "invalid {label}: stacked statements are not allowed"
        ));
    }
    if trimmed.contains("--") || trimmed.contains("/*") || trimmed.contains("*/") {
        return Err(format!("invalid {label}: SQL comments are not allowed"));
    }
    Ok(Some(trimmed))
}

/// URI escaping shared by the MongoDB and Redis URI builders.
pub fn uri_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Options that can disable TLS verification or turn TLS off are never
/// forwarded into a driver URI.
pub fn is_forbidden_uri_option(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "tlsallowinvalidcertificates"
            | "tlsallowinvalidhostnames"
            | "tlsinsecure"
            | "tlsdisablecertificatevalidation"
            | "sslverifycertificate"
            | "sslverifyhostname"
            | "allowinvalidcerts"
            | "insecuretls"
    )
}

/// Build a sanitized, fully encoded list of URI query parameters.
pub fn sanitize_uri_options(
    config: &ConnectionConfig,
    force_tls: bool,
) -> Result<Vec<(String, String)>, String> {
    let mut params: Vec<(String, String)> = Vec::new();
    for (key, value) in &config.options {
        if is_forbidden_uri_option(key) {
            return Err(format!("connection option `{key}` is not allowed"));
        }
        if force_tls && key.eq_ignore_ascii_case("tls") {
            continue;
        }
        params.push((uri_encode(key), uri_encode(value)));
    }
    if force_tls
        && !params
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("tls"))
    {
        params.push(("tls".to_string(), "true".to_string()));
    }
    Ok(params)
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

pub fn split_sql_statements(driver: Driver, sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let quote = c;
            // Only MySQL, and PostgreSQL's E'…' strings, escape with `\`.
            let escaped = quote == '\''
                && (driver == Driver::MySql
                    || (i > 0
                        && matches!(chars[i - 1], 'e' | 'E')
                        && (i < 2 || !(chars[i - 2].is_alphanumeric() || chars[i - 2] == '_'))));
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && escaped {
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

/// Resolve a DuckDB database target without allowing traversal outside the
/// current working directory or NUL-byte path smuggling.
pub fn duckdb_target(database: &str) -> Result<DuckDbTarget, String> {
    let trimmed = database.trim();
    if trimmed.is_empty() || trimmed == ":memory:" || trimmed == ":memory" {
        return Ok(DuckDbTarget::Memory);
    }
    if trimmed.contains('\0') {
        return Err("invalid DuckDB path: NUL byte is not allowed".to_string());
    }
    let path = Path::new(trimmed);
    // On Windows `\dir\file` has a root but is not "absolute".
    if path.is_absolute() || path.has_root() {
        return Err("invalid DuckDB path: absolute paths are not allowed".to_string());
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err("invalid DuckDB path: path traversal is not allowed".to_string());
    }
    Ok(DuckDbTarget::File(path.to_path_buf()))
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
        assert!(matches!(
            duckdb_target(":memory:").unwrap(),
            DuckDbTarget::Memory
        ));
        assert!(matches!(
            duckdb_target("   ").unwrap(),
            DuckDbTarget::Memory
        ));
        assert!(matches!(
            duckdb_target("data.duckdb").unwrap(),
            DuckDbTarget::File(p) if p == PathBuf::from("data.duckdb")
        ));
        assert!(duckdb_target("../outside.duckdb").is_err());
        assert!(duckdb_target("/etc/passwd").is_err());
        assert!(duckdb_target("a\0b").is_err());
        assert!(matches!(
            duckdb_target("reports/q3.duckdb").unwrap(),
            DuckDbTarget::File(p) if p == PathBuf::from("reports/q3.duckdb")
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
    fn a_backslash_escapes_a_quote_only_where_the_engine_says_so() {
        let sql = r"SELECT 'C:\'; SELECT 2";
        assert_eq!(split_sql_statements(Driver::Postgres, sql).len(), 2);
        assert_eq!(split_sql_statements(Driver::MySql, sql).len(), 1);
        let escaped = r"SELECT E'a\';b'; SELECT 2";
        assert_eq!(split_sql_statements(Driver::Postgres, escaped).len(), 2);
    }

    #[test]
    fn split_sql_statements_handles_quotes_and_comments() {
        let sql = "SELECT ';' AS x; -- a; comment\nSELECT 2; /* block; */ SELECT 3";
        assert_eq!(split_sql_statements(Driver::Postgres, sql).len(), 3);
        let function =
            "CREATE FUNCTION f() RETURNS void AS $$ BEGIN; END; $$ LANGUAGE plpgsql; SELECT 1;";
        let parts = split_sql_statements(Driver::Postgres, function);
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

    #[test]
    fn tls_policy_never_fails_open() {
        let base = ConnectionConfig::default();
        assert_eq!(base.tls_policy(), TlsPolicy::Disabled);

        let mut config = ConnectionConfig {
            ssl: Some(SslSetting::Bool(true)),
            ..Default::default()
        };
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        assert_eq!(
            config.tls_policy().verification(),
            TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: false
            }
        );

        config.ssl = Some(SslSetting::Mode("require".to_string()));
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        config.ssl = Some(SslSetting::Mode("verify-full".to_string()));
        assert!(config.ssl.as_ref().unwrap().is_enabled());
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        config.ssl = Some(SslSetting::Mode("verify-ca".to_string()));
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyCa);
        assert!(config.tls_policy().verification().accept_invalid_hostnames);
        assert!(!config.tls_policy().verification().accept_invalid_certs);
    }

    #[test]
    fn invalid_certificates_require_explicit_opt_in() {
        let mut config = ConnectionConfig {
            ssl: Some(SslSetting::Bool(true)),
            ..Default::default()
        };
        config
            .options
            .insert("InsecureTLS".to_string(), "no".to_string());
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        config.options.clear();
        config
            .options
            .insert("insecureTls".to_string(), "true".to_string());
        assert_eq!(config.tls_policy(), TlsPolicy::Insecure);
        assert_eq!(
            config.tls_policy().verification(),
            TlsVerification {
                accept_invalid_certs: true,
                accept_invalid_hostnames: true
            }
        );
    }

    #[test]
    fn debug_output_never_prints_passwords() {
        let config = ConnectionConfig {
            password: "s3cr3t-do-not-print".to_string(),
            ..Default::default()
        };
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("s3cr3t-do-not-print"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn error_redaction_strips_userinfo_and_password_parameters() {
        let raw = "connect to postgresql://alice:hunter2@db.example:5432/app failed: password=hunter2&tls=true";
        let redacted = redact_credentials(raw);
        assert!(!redacted.contains("hunter2"));
        assert!(redacted.contains("[REDACTED]@db.example:5432/app"));
        assert!(redacted.contains("password=[REDACTED]"));
        assert!(redacted.contains("tls=true"));
    }

    #[test]
    fn sql_fragment_guard_rejects_stacked_statements_and_comments() {
        assert!(validate_sql_fragment("whereClause", Some("id > 10 AND name = 'a-b'")).is_ok());
        assert!(
            validate_sql_fragment("whereClause", None)
                .unwrap()
                .is_none()
        );
        assert!(
            validate_sql_fragment("whereClause", Some("  "))
                .unwrap()
                .is_none()
        );
        assert!(validate_sql_fragment("whereClause", Some("1=1; DROP TABLE users")).is_err());
        assert!(validate_sql_fragment("joinClause", Some("JOIN t ON t.id = a.id --")).is_err());
        assert!(validate_sql_fragment("joinClause", Some("/* x */ JOIN t ON 1=1")).is_err());
        assert!(validate_sql_fragment("whereClause", Some("id=1\0")).is_err());
    }

    #[test]
    fn uri_options_block_tls_downgrade_and_encode_values() {
        let mut config = ConnectionConfig {
            ssl: Some(SslSetting::Bool(true)),
            ..Default::default()
        };
        config.options.insert(
            "tlsAllowInvalidCertificates".to_string(),
            "true".to_string(),
        );
        assert!(sanitize_uri_options(&config, true).is_err());

        config.options.clear();
        config
            .options
            .insert("tls".to_string(), "false".to_string());
        config
            .options
            .insert("app name".to_string(), "a&b".to_string());
        let params = sanitize_uri_options(&config, true).unwrap();
        assert_eq!(params.len(), 2);
        assert!(
            params
                .iter()
                .any(|(key, value)| key == "tls" && value == "true")
        );
        assert!(
            params
                .iter()
                .any(|(key, value)| key == "app%20name" && value == "a%26b")
        );
    }
}
