//! Connection strings for every engine: parsing (`postgresql://…`, `mysql://…`,
//! `mongodb://…`, `redis://…`, `duckdb://…`) and formatting back out. Port of
//! the former `src/lib/postgresUrl.ts` and `src/lib/connectionUrl.ts`.
//!
//! Parsing follows the WHATWG URL rules through the `url` crate, which is what
//! the browser-side `URL` did in the original.

use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
use crate::core::model::profile::{Environment, Profile};
use percent_encoding::percent_decode_str;
use std::collections::BTreeMap;
use url::Url;

pub const DEFAULT_POSTGRES_PORT: u16 = 5432;

/// Why a connection string was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlErrorCode {
    Empty,
    Scheme,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlParseError {
    pub code: UrlErrorCode,
    pub detail: Option<String>,
}

impl UrlParseError {
    fn empty() -> Self {
        UrlParseError {
            code: UrlErrorCode::Empty,
            detail: None,
        }
    }

    fn scheme() -> Self {
        UrlParseError {
            code: UrlErrorCode::Scheme,
            detail: None,
        }
    }

    fn invalid(detail: impl ToString) -> Self {
        UrlParseError {
            code: UrlErrorCode::Invalid,
            detail: Some(detail.to_string()),
        }
    }
}

/// JavaScript `encodeURIComponent`: everything except unreserved characters is escaped.
pub fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// JavaScript `decodeURIComponent`, returning the input unchanged when it is malformed.
pub fn decode_component(value: &str) -> String {
    match percent_decode_str(value).decode_utf8() {
        Ok(text) => text.into_owned(),
        Err(_) => value.to_string(),
    }
}

fn pathname_database(url: &Url) -> String {
    decode_component(url.path().trim_start_matches('/'))
}

fn query_map(url: &Url) -> Vec<(String, String)> {
    url.query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

fn query_get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// JavaScript `parseInt(text, 10)` for the leading integer of `text`.
fn parse_int(text: &str) -> Option<i64> {
    let trimmed = text.trim_start();
    let mut end = 0;
    for (index, ch) in trimmed.char_indices() {
        if (index == 0 && (ch == '-' || ch == '+')) || ch.is_ascii_digit() {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    trimmed[..end].parse::<i64>().ok()
}

/// SSL setting carried by a parsed URL: plain on/off or a mode name.
#[derive(Debug, Clone, PartialEq)]
pub enum Ssl {
    Off,
    On,
    Require,
    Prefer,
    /// Encrypted, and the server certificate is checked against a CA.
    VerifyCa,
    /// Encrypted, with the CA and host name both checked.
    VerifyFull,
}

impl Ssl {
    pub fn to_setting(&self) -> Option<SslSetting> {
        match self {
            Ssl::Off => None,
            Ssl::On => Some(SslSetting::Bool(true)),
            Ssl::Require => Some(SslSetting::Mode("require".to_string())),
            Ssl::Prefer => Some(SslSetting::Mode("prefer".to_string())),
            Ssl::VerifyCa => Some(SslSetting::Mode("verify-ca".to_string())),
            Ssl::VerifyFull => Some(SslSetting::Mode("verify-full".to_string())),
        }
    }

    pub fn is_enabled(&self) -> bool {
        !matches!(self, Ssl::Off)
    }

    fn from_setting(setting: Option<&SslSetting>) -> Ssl {
        match setting {
            None => Ssl::Off,
            Some(SslSetting::Bool(true)) => Ssl::On,
            Some(SslSetting::Bool(false)) => Ssl::Off,
            Some(SslSetting::Mode(mode)) => match mode.to_ascii_lowercase().as_str() {
                "require" => Ssl::Require,
                "prefer" => Ssl::Prefer,
                "verify-ca" => Ssl::VerifyCa,
                "verify-full" => Ssl::VerifyFull,
                "true" | "on" | "1" => Ssl::On,
                "disable" | "off" | "false" | "0" | "" => Ssl::Off,
                // An unknown mode fails closed: TLS stays on rather than falling
                // back to plaintext.
                _ => Ssl::Require,
            },
        }
    }
}

/// A postgres URL after parsing, with the query parameters the UI understands.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPostgres {
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub sslmode: Option<String>,
    pub connect_timeout_millis: Option<u64>,
    pub statement_timeout: Option<u64>,
    pub application_name: Option<String>,
    pub extra_query: BTreeMap<String, String>,
}

/// Whether `host` names this machine, where plaintext is acceptable.
fn is_loopback(host: &str) -> bool {
    let host = host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

pub fn parse_postgres_url(input: &str) -> Result<ParsedPostgres, UrlParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UrlParseError::empty());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("postgres://") || lower.starts_with("postgresql://")) {
        return Err(UrlParseError::scheme());
    }
    let url = Url::parse(trimmed).map_err(UrlParseError::invalid)?;
    let pairs = query_map(&url);

    let known = [
        "sslmode",
        "ssl",
        "connect_timeout",
        "statement_timeout",
        "application_name",
    ];
    let extra_query: BTreeMap<String, String> = pairs
        .iter()
        .filter(|(key, _)| !known.contains(&key.as_str()))
        .cloned()
        .collect();

    let sslmode = query_get(&pairs, "sslmode").and_then(|value| {
        let normalized = value.to_ascii_lowercase();
        match normalized.as_str() {
            "disable" | "allow" | "prefer" | "require" | "verify-ca" | "verify-full" => {
                Some(normalized)
            }
            _ => None,
        }
    });

    let connect_timeout_millis = query_get(&pairs, "connect_timeout")
        .filter(|raw| !raw.is_empty())
        .and_then(parse_int)
        .map(|seconds| (seconds * 1000).max(0) as u64);
    let statement_timeout = query_get(&pairs, "statement_timeout")
        .and_then(parse_int)
        .map(|v| v.max(0) as u64);

    Ok(ParsedPostgres {
        user: decode_component(url.username()),
        password: decode_component(url.password().unwrap_or("")),
        host: match url.host_str() {
            Some(host) if !host.is_empty() => host.to_string(),
            _ => "localhost".to_string(),
        },
        port: url.port().unwrap_or(DEFAULT_POSTGRES_PORT),
        database: pathname_database(&url),
        sslmode,
        connect_timeout_millis,
        statement_timeout,
        application_name: query_get(&pairs, "application_name").map(str::to_string),
        extra_query,
    })
}

/// Formats a PostgreSQL URL for a profile (password optional).
pub fn format_postgres_url(config: &ConnectionConfig, include_password: bool) -> String {
    let user_info = if config.user.is_empty() {
        String::new()
    } else {
        let password = if include_password && !config.password.is_empty() {
            format!(":{}", encode_component(&config.password))
        } else {
            String::new()
        };
        format!("{}{password}@", encode_component(&config.user))
    };
    let port = if config.port == 0 {
        DEFAULT_POSTGRES_PORT
    } else {
        config.port
    };
    let mut url = format!(
        "postgresql://{user_info}{}:{port}/{}",
        config.host, config.database
    );

    let mut params: Vec<String> = Vec::new();
    match Ssl::from_setting(config.ssl.as_ref()) {
        Ssl::On => params.push("ssl=true".to_string()),
        Ssl::Require => params.push("sslmode=require".to_string()),
        Ssl::Prefer => params.push("sslmode=prefer".to_string()),
        Ssl::VerifyCa => params.push("sslmode=verify-ca".to_string()),
        Ssl::VerifyFull => params.push("sslmode=verify-full".to_string()),
        Ssl::Off => {}
    }
    if let Some(ms) = config.connection_timeout_millis.filter(|ms| *ms > 0) {
        params.push(format!(
            "connect_timeout={}",
            (ms as f64 / 1000.0).round() as u64
        ));
    }
    if let Some(ms) = config.statement_timeout.filter(|ms| *ms > 0) {
        params.push(format!("statement_timeout={ms}"));
    }
    if !params.is_empty() {
        url.push('?');
        url.push_str(&params.join("&"));
    }
    url
}

/// Result of parsing any supported connection string.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedConnection {
    pub driver: Driver,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: String,
    pub ssl: Ssl,
    pub connection_timeout_millis: Option<u64>,
    pub statement_timeout: Option<u64>,
    pub extra_query: BTreeMap<String, String>,
    pub options: BTreeMap<String, String>,
}

fn base_parsed(driver: Driver, port: u16) -> ParsedConnection {
    ParsedConnection {
        driver,
        host: "localhost".to_string(),
        port,
        database: String::new(),
        user: String::new(),
        password: String::new(),
        ssl: Ssl::Off,
        connection_timeout_millis: None,
        statement_timeout: None,
        extra_query: BTreeMap::new(),
        options: BTreeMap::new(),
    }
}

fn parse_mysql_url(url_text: &str) -> Result<ParsedConnection, UrlParseError> {
    let url = Url::parse(url_text.trim()).map_err(UrlParseError::invalid)?;
    let pairs = query_map(&url);
    let known = ["ssl", "sslmode", "connect_timeout", "statement_timeout"];
    let extra_query: BTreeMap<String, String> = pairs
        .iter()
        .filter(|(key, _)| !known.contains(&key.as_str()))
        .cloned()
        .collect();
    let sslmode = query_get(&pairs, "sslmode").or_else(|| query_get(&pairs, "ssl"));
    let ssl = matches!(sslmode, Some("require" | "true" | "required"));

    let mut parsed = base_parsed(Driver::MySql, url.port().unwrap_or(3306));
    parsed.host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .unwrap_or("localhost")
        .to_string();
    parsed.database = pathname_database(&url);
    parsed.user = decode_component(url.username());
    parsed.password = decode_component(url.password().unwrap_or(""));
    parsed.ssl = if ssl { Ssl::Require } else { Ssl::Off };
    parsed.connection_timeout_millis = query_get(&pairs, "connect_timeout")
        .and_then(parse_int)
        .map(|s| (s * 1000).max(0) as u64);
    parsed.statement_timeout = query_get(&pairs, "statement_timeout")
        .and_then(parse_int)
        .map(|v| v.max(0) as u64);
    parsed.extra_query = extra_query;
    Ok(parsed)
}

fn parse_mongo_url(raw: &str) -> Result<ParsedConnection, UrlParseError> {
    let srv = raw.to_ascii_lowercase().starts_with("mongodb+srv://");
    let normalized = if srv {
        format!("mongodb://{}", &raw["mongodb+srv://".len()..])
    } else {
        raw.to_string()
    };
    let url = Url::parse(&normalized).map_err(UrlParseError::invalid)?;
    if url.host_str().is_some_and(|h| h.contains(',')) {
        return Err(UrlParseError::invalid("multiple hosts are not supported"));
    }

    let mut options: BTreeMap<String, String> = BTreeMap::new();
    let mut ssl = srv;
    let mut timeout: Option<u64> = None;
    for (key, value) in query_map(&url) {
        if key == "ssl" || key == "tls" {
            ssl = value != "false" && value != "0";
        } else if key == "connectTimeoutMS" {
            if let Some(ms) = parse_int(&value) {
                timeout = Some(ms.max(0) as u64);
            }
        } else {
            options.insert(key, value);
        }
    }
    if srv {
        options.insert("srv".to_string(), "true".to_string());
    }

    let mut parsed = base_parsed(Driver::MongoDb, url.port().unwrap_or(27017));
    parsed.host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .unwrap_or("localhost")
        .to_string();
    parsed.database = pathname_database(&url);
    parsed.user = decode_component(url.username());
    parsed.password = decode_component(url.password().unwrap_or(""));
    parsed.ssl = if ssl { Ssl::On } else { Ssl::Off };
    parsed.connection_timeout_millis = timeout;
    parsed.options = options;
    Ok(parsed)
}

/// `clickhouse://user:password@host:port/database`, or `clickhouses://` over TLS.
fn parse_clickhouse_url(text: &str) -> Result<ParsedConnection, UrlParseError> {
    let trimmed = text.trim();
    let tls = trimmed.to_ascii_lowercase().starts_with("clickhouses:");
    // The URL is read as HTTP, which the server speaks on this port.
    let rest = trimmed
        .split_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    let http = format!("{}:{rest}", if tls { "https" } else { "http" });
    let url = Url::parse(&http).map_err(UrlParseError::invalid)?;
    let mut parsed = base_parsed(Driver::ClickHouse, url.port().unwrap_or(8123));
    parsed.host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .unwrap_or("localhost")
        .to_string();
    parsed.database = pathname_database(&url);
    parsed.user = decode_component(url.username());
    parsed.password = decode_component(url.password().unwrap_or(""));
    parsed.ssl = if tls { Ssl::On } else { Ssl::Off };
    Ok(parsed)
}

fn parse_redis_url(text: &str) -> Result<ParsedConnection, UrlParseError> {
    let trimmed = text.trim();
    let url = Url::parse(trimmed).map_err(UrlParseError::invalid)?;
    let options: BTreeMap<String, String> = query_map(&url).into_iter().collect();
    let database = {
        let decoded = pathname_database(&url);
        if decoded.is_empty() {
            "0".to_string()
        } else {
            decoded
        }
    };
    let mut parsed = base_parsed(Driver::Redis, url.port().unwrap_or(6379));
    parsed.host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .unwrap_or("localhost")
        .to_string();
    parsed.database = database;
    parsed.user = decode_component(url.username());
    parsed.password = decode_component(url.password().unwrap_or(""));
    parsed.ssl = if trimmed.to_ascii_lowercase().starts_with("rediss:") {
        Ssl::On
    } else {
        Ssl::Off
    };
    parsed.options = options;
    Ok(parsed)
}

fn parse_duckdb_url(text: &str) -> Result<ParsedConnection, UrlParseError> {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "duckdb://:memory:" || lower == "duckdb::memory:" || lower == ":memory:" {
        let mut parsed = base_parsed(Driver::DuckDb, 0);
        parsed.database = ":memory:".to_string();
        return Ok(parsed);
    }
    if !lower.starts_with("duckdb://") {
        return Err(UrlParseError::scheme());
    }
    let mut raw = decode_component(&trimmed["duckdb://".len()..]);
    // `duckdb:///C:/data.duckdb` carries a leading slash before the drive letter.
    let bytes = raw.as_bytes();
    if bytes.len() >= 4
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && bytes[3] == b'/'
    {
        raw = raw[1..].to_string();
    }
    if raw.is_empty() {
        return Err(UrlParseError {
            code: UrlErrorCode::Empty,
            detail: None,
        });
    }
    let mut parsed = base_parsed(Driver::DuckDb, 0);
    parsed.database = raw;
    Ok(parsed)
}

/// `sqlite://path/to/file.db` or `sqlite:path`. `sqlite://:memory:` is a
/// database that lasts as long as the connection.
fn parse_sqlite_url(text: &str) -> Result<ParsedConnection, UrlParseError> {
    let trimmed = text.trim();
    // Both prefixes are ASCII, so cutting them by length stays on a boundary.
    let cut = if trimmed.to_ascii_lowercase().starts_with("sqlite://") {
        "sqlite://".len()
    } else {
        "sqlite:".len()
    };
    let raw = decode_component(&trimmed[cut..]);
    if raw.is_empty() {
        return Err(UrlParseError {
            code: UrlErrorCode::Empty,
            detail: None,
        });
    }
    let mut parsed = base_parsed(Driver::Sqlite, 0);
    parsed.database = raw;
    Ok(parsed)
}

/// Parses any supported connection string into a driver-tagged configuration.
pub fn parse_connection_url(input: &str) -> Result<ParsedConnection, UrlParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UrlParseError::empty());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
        let rest = if lower.starts_with("mariadb://") {
            format!("mysql://{}", &trimmed["mariadb://".len()..])
        } else {
            trimmed.to_string()
        };
        return parse_mysql_url(&rest);
    }
    if lower.starts_with("mongodb://") || lower.starts_with("mongodb+srv://") {
        return parse_mongo_url(trimmed);
    }
    if lower.starts_with("redis://") || lower.starts_with("rediss://") {
        return parse_redis_url(trimmed);
    }
    if lower.starts_with("duckdb:") {
        return parse_duckdb_url(trimmed);
    }
    if lower.starts_with("sqlite:") {
        return parse_sqlite_url(trimmed);
    }
    if lower.starts_with("clickhouse://") || lower.starts_with("clickhouses://") {
        return parse_clickhouse_url(trimmed);
    }
    if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
        let parsed = parse_postgres_url(trimmed)?;
        let ssl = match parsed.sslmode.as_deref() {
            Some("require") => Ssl::Require,
            Some("verify-ca") => Ssl::VerifyCa,
            Some("verify-full") => Ssl::VerifyFull,
            Some("prefer") | Some("allow") => Ssl::Prefer,
            Some("disable") => Ssl::Off,
            // No sslmode: a server away from this machine gets TLS, not plaintext.
            _ if is_loopback(&parsed.host) => Ssl::Off,
            _ => Ssl::Require,
        };
        let mut result = base_parsed(Driver::Postgres, parsed.port);
        result.host = parsed.host;
        result.database = parsed.database;
        result.user = parsed.user;
        result.password = parsed.password;
        result.ssl = ssl;
        result.connection_timeout_millis = parsed.connect_timeout_millis;
        result.statement_timeout = parsed.statement_timeout;
        result.extra_query = parsed.extra_query;
        return Ok(result);
    }
    Err(UrlParseError::scheme())
}

/// A profile built from a pasted connection string, with warnings for query
/// parameters that have no profile field.
pub struct UrlImport {
    pub profile: Profile,
    pub warnings: Vec<String>,
}

pub fn url_to_profile(input: &str, base: Option<&Profile>) -> Result<UrlImport, UrlParseError> {
    let parsed = parse_connection_url(input)?;
    let pass_through = matches!(parsed.driver, Driver::MongoDb | Driver::Redis);
    let warnings: Vec<String> = if pass_through {
        Vec::new()
    } else {
        parsed.extra_query.keys().cloned().collect()
    };
    let options = if parsed.options.is_empty() {
        BTreeMap::new()
    } else {
        parsed.options.clone()
    };

    let mut config = base.map(|p| p.config.clone()).unwrap_or_default();
    config.id = base
        .map(|p| p.config.id.clone())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(crate::core::model::profile::new_profile_id);
    config.name = base.map(|p| p.config.name.clone()).unwrap_or_default();
    config.driver = parsed.driver;
    config.host = parsed.host;
    config.port = parsed.port;
    config.database = parsed.database;
    config.user = parsed.user;
    config.password = parsed.password;
    config.ssl = ssl_setting_or_none(&parsed.ssl);
    config.connection_timeout_millis = Some(parsed.connection_timeout_millis.unwrap_or(5000));
    config.statement_timeout = Some(parsed.statement_timeout.unwrap_or(30000));
    config.options = options;

    let profile = Profile {
        config,
        env: base.map(|p| p.env).unwrap_or(Environment::Local),
        env_label: base.and_then(|p| p.env_label.clone()),
        color: base.and_then(|p| p.color.clone()),
        read_only: base.and_then(|profile| profile.read_only),
        notes: base
            .map(|profile| profile.notes.clone())
            .unwrap_or_default(),
    };
    Ok(UrlImport { profile, warnings })
}

fn ssl_setting_or_none(ssl: &Ssl) -> Option<SslSetting> {
    ssl.to_setting()
}

fn credentials(config: &ConnectionConfig, include_password: bool) -> String {
    let password = if include_password && !config.password.is_empty() {
        format!(":{}", encode_component(&config.password))
    } else {
        String::new()
    };
    if config.user.is_empty() && password.is_empty() {
        return String::new();
    }
    let user = if config.user.is_empty() {
        String::new()
    } else {
        encode_component(&config.user)
    };
    format!("{user}{password}@")
}

fn format_options(config: &ConnectionConfig, skip: &[&str]) -> String {
    let params: Vec<String> = config
        .options
        .iter()
        .filter(|(key, _)| !skip.contains(&key.as_str()))
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect();
    if params.is_empty() {
        String::new()
    } else {
        format!("?{}", params.join("&"))
    }
}

/// Connection string for a configuration, for copy and display.
pub fn format_connection_url(config: &ConnectionConfig, include_password: bool) -> String {
    match config.driver {
        Driver::Postgres => format_postgres_url(config, include_password),
        Driver::MySql => {
            let user_info = if config.user.is_empty() {
                String::new()
            } else {
                let password = if include_password && !config.password.is_empty() {
                    format!(":{}", encode_component(&config.password))
                } else {
                    String::new()
                };
                format!("{}{password}@", encode_component(&config.user))
            };
            let mut params: Vec<String> = Vec::new();
            match Ssl::from_setting(config.ssl.as_ref()) {
                Ssl::Require | Ssl::VerifyCa | Ssl::VerifyFull => {
                    params.push("ssl=require".to_string())
                }
                Ssl::On | Ssl::Prefer => params.push("ssl=true".to_string()),
                Ssl::Off => {}
            }
            if let Some(ms) = config.connection_timeout_millis.filter(|ms| *ms > 0) {
                params.push(format!(
                    "connect_timeout={}",
                    (ms as f64 / 1000.0).round() as u64
                ));
            }
            if let Some(ms) = config.statement_timeout.filter(|ms| *ms > 0) {
                params.push(format!("statement_timeout={ms}"));
            }
            let query = if params.is_empty() {
                String::new()
            } else {
                format!("?{}", params.join("&"))
            };
            format!(
                "mysql://{user_info}{}:{}/{}{query}",
                config.host, config.port, config.database
            )
        }
        Driver::MongoDb => {
            let srv = config.options.get("srv").map(String::as_str) == Some("true");
            let scheme = if srv { "mongodb+srv" } else { "mongodb" };
            let target = if srv {
                config.host.clone()
            } else {
                format!("{}:{}", config.host, config.port)
            };
            let path = if config.database.is_empty() {
                String::new()
            } else {
                format!("/{}", encode_component(&config.database))
            };
            let mut params: Vec<String> = Vec::new();
            if Ssl::from_setting(config.ssl.as_ref()).is_enabled() {
                params.push("tls=true".to_string());
            }
            let extra = format_options(config, &["srv", "tls", "ssl", "connectTimeoutMS"]);
            if !extra.is_empty() {
                params.push(extra[1..].to_string());
            }
            if let Some(ms) = config.connection_timeout_millis.filter(|ms| *ms > 0) {
                params.push(format!("connectTimeoutMS={ms}"));
            }
            let query = if params.is_empty() {
                String::new()
            } else {
                format!("?{}", params.join("&"))
            };
            format!(
                "{scheme}://{}{target}{path}{query}",
                credentials(config, include_password)
            )
        }
        Driver::Redis => {
            let scheme = if Ssl::from_setting(config.ssl.as_ref()).is_enabled() {
                "rediss"
            } else {
                "redis"
            };
            let path = if config.database.is_empty() {
                String::new()
            } else {
                format!("/{}", encode_component(&config.database))
            };
            format!(
                "{scheme}://{}{}:{}{path}{}",
                credentials(config, include_password),
                config.host,
                config.port,
                format_options(config, &["tls"])
            )
        }
        Driver::DuckDb => {
            let path = config.database.clone();
            format!("duckdb://{path}")
        }
        Driver::Sqlite => {
            let path = config.database.clone();
            format!("sqlite://{path}")
        }
        Driver::ClickHouse => {
            let scheme = if Ssl::from_setting(config.ssl.as_ref()).is_enabled() {
                "clickhouses"
            } else {
                "clickhouse"
            };
            format!(
                "{scheme}://{}{}:{}/{}",
                credentials(config, include_password),
                config.host,
                config.port,
                encode_component(&config.database)
            )
        }
    }
}

#[cfg(test)]
mod sqlite_url_tests {
    use super::*;

    #[test]
    fn a_sqlite_url_names_a_file_in_either_form() {
        for (text, path) in [
            ("sqlite:///data/shop.db", "/data/shop.db"),
            ("sqlite://data/shop.db", "data/shop.db"),
            ("sqlite:shop.db", "shop.db"),
            ("SQLITE://shop.db", "shop.db"),
        ] {
            let parsed = parse_connection_url(text).unwrap();
            assert_eq!(parsed.driver, Driver::Sqlite, "{text}");
            assert_eq!(parsed.database, path, "{text}");
        }
        assert!(parse_connection_url("sqlite://").is_err());
    }
}

#[cfg(test)]
mod tls_mode_tests {
    use super::*;

    #[test]
    fn verify_modes_survive_a_url_round_trip() {
        for mode in ["verify-ca", "verify-full", "require"] {
            let mut config = ConnectionConfig {
                driver: Driver::Postgres,
                host: "db.example".to_string(),
                database: "app".to_string(),
                ..ConnectionConfig::default()
            };
            config.ssl = Some(SslSetting::Mode(mode.to_string()));
            let url = format_postgres_url(&config, false);
            assert!(url.contains(&format!("sslmode={mode}")), "{url}");
            let back = parse_connection_url(&url).expect("parses");
            let expected = Ssl::from_setting(config.ssl.as_ref());
            assert_eq!(back.ssl, expected, "{mode}");
        }
    }

    #[test]
    fn an_unknown_tls_mode_fails_closed() {
        assert_eq!(
            Ssl::from_setting(Some(&SslSetting::Mode("strict-please".to_string()))),
            Ssl::Require
        );
    }
}

#[cfg(test)]
mod default_tls_tests {
    use super::*;

    #[test]
    fn a_remote_url_without_sslmode_asks_for_tls() {
        let remote = parse_connection_url("postgresql://u:p@db.example/app").unwrap();
        assert_eq!(remote.ssl, Ssl::Require);
        let local = parse_connection_url("postgresql://u:p@localhost/app").unwrap();
        assert_eq!(local.ssl, Ssl::Off);
        let off = parse_connection_url("postgresql://u:p@db.example/app?sslmode=disable").unwrap();
        assert_eq!(off.ssl, Ssl::Off);
    }
}
