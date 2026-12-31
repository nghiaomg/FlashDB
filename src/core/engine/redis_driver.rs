use crate::core::engine::redis_edit::{self, Shape};
use crate::core::engine::redis_server;
use crate::core::engine::types::TlsSettings;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::query::{Field, QueryOutput};
use redis::aio::ConnectionManager;
use redis::{ClientTlsConfig, TlsCertificates, Value as RedisValue, cmd};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

pub const MAX_SCAN_KEYS: usize = 2000;
const MAX_DUMP_KEYS: usize = 100_000;
const SCAN_BATCH: usize = 500;
const MAX_PREVIEW_ITEMS: i64 = 1000;
/// Hashes and sets up to this many items are read whole and sorted by name.
/// A larger one is walked with `HSCAN` or `SSCAN`, which keeps a page from
/// loading the whole key, in the order the server keeps its items.
const SMALL_KEY_ITEMS: i64 = 5_000;

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// Redact credential-bearing text before it crosses the IPC boundary.
fn driver_error<E: std::fmt::Display>(error: E) -> String {
    crate::core::security::redact::redact_credentials(&error.to_string())
}

/// The type and time to live of one key, as the table header shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInfo {
    /// `TYPE` of the key (`string`, `hash`, ...), or `none` when it is missing.
    pub key_type: String,
    /// Milliseconds left: -1 when the key has no expiry, -2 when it is missing.
    pub ttl_ms: i64,
}

/// The keys a listing shows, as table rows, and whether the listing stopped at
/// the cap before it had every match.
pub struct KeyListing {
    pub rows: Vec<Map<String, Value>>,
    pub truncated: bool,
}

pub struct RedisSession {
    conn: AsyncMutex<ConnectionManager>,
    default_db: u32,
    /// Opens the connection that a guarded list write runs on, apart from `conn`.
    client: redis::Client,
}

/// Most SCAN calls one listing makes. A pattern that matches little in a big
/// keyspace would otherwise hold the connection for a very long time.
const MAX_SCAN_ROUNDS: usize = 20_000;

/// Largest RESTORE payload accepted from a backup file.
const MAX_RESTORE_PAYLOAD: usize = 512 * 1024 * 1024;

impl RedisSession {
    pub async fn open(config: &ConnectionConfig) -> Result<RedisSession, String> {
        let tls = TlsSettings::from_config(config);
        tls.validate()?;
        let url = redis_url(config)?;
        let client = if tls.ca_cert_path.is_empty() && !tls.requires_client_certificate() {
            redis::Client::open(url).map_err(driver_error)?
        } else {
            let root_cert = if tls.ca_cert_path.is_empty() {
                None
            } else {
                Some(
                    std::fs::read(&tls.ca_cert_path)
                        .map_err(|_| "CA certificate could not be read".to_string())?,
                )
            };
            let client_tls = if tls.requires_client_certificate() {
                Some(ClientTlsConfig {
                    client_cert: std::fs::read(&tls.client_cert_path)
                        .map_err(|_| "client certificate could not be read".to_string())?,
                    client_key: std::fs::read(&tls.client_key_path)
                        .map_err(|_| "client key could not be read".to_string())?,
                })
            } else {
                None
            };
            redis::Client::build_with_tls(
                url,
                TlsCertificates {
                    client_tls,
                    root_cert,
                },
            )
            .map_err(driver_error)?
        };
        let timeout = Duration::from_millis(config.connection_timeout_millis.unwrap_or(5000));
        let conn = tokio::time::timeout(timeout, ConnectionManager::new(client.clone()))
            .await
            .map_err(|_| "connection timed out".to_string())?
            .map_err(driver_error)?;
        let default_db = parse_db(&config.database).unwrap_or(0);
        let session = RedisSession {
            conn: AsyncMutex::new(conn),
            default_db,
            client,
        };
        {
            let mut guard = session.conn.lock().await;
            select_db(&mut guard, default_db).await?;
            let pong: RedisValue = cmd("PING")
                .query_async(&mut *guard)
                .await
                .map_err(driver_error)?;
            if !matches!(pong, RedisValue::SimpleString(_) | RedisValue::Okay) {
                return Err("unexpected PING response".to_string());
            }
        }
        Ok(session)
    }

    pub async fn server_version(&self) -> Result<String, String> {
        let mut guard = self.conn.lock().await;
        let value: RedisValue = cmd("INFO")
            .arg("server")
            .query_async(&mut *guard)
            .await
            .map_err(driver_error)?;
        let text = info_text(&value);
        Ok(info_field(&text, "redis_version").unwrap_or_else(|| "Redis".to_string()))
    }

    pub async fn databases(&self) -> Result<Vec<String>, String> {
        let mut guard = self.conn.lock().await;
        let value: RedisValue = cmd("INFO")
            .arg("keyspace")
            .query_async(&mut *guard)
            .await
            .map_err(driver_error)?;
        let text = info_text(&value);
        let mut indexes: BTreeSet<u32> = BTreeSet::new();
        indexes.insert(self.default_db);
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("db")
                && let Some(colon) = rest.find(':')
                && let Ok(index) = rest[..colon].parse::<u32>()
            {
                indexes.insert(index);
            }
        }
        Ok(indexes
            .into_iter()
            .map(|index| format!("db{index}"))
            .collect())
    }

    pub async fn schemas(&self) -> Result<Vec<String>, String> {
        self.databases().await
    }

    pub async fn tables(&self, schema: &str) -> Result<Vec<Map<String, Value>>, String> {
        Ok(self.key_listing(schema, None).await?.rows)
    }

    /// The keys of database `schema` that match `pattern` (every key when None),
    /// as sorted table rows, up to `MAX_SCAN_KEYS`. `truncated` says that more keys
    /// matched than the listing shows, so the caller can say so.
    pub async fn key_listing(
        &self,
        schema: &str,
        pattern: Option<&str>,
    ) -> Result<KeyListing, String> {
        let db = parse_schema(schema)?;
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, db).await?;
        // One key past the cap shows whether the listing was cut short.
        let mut keys = scan_keys(&mut guard, pattern, MAX_SCAN_KEYS + 1).await?;
        let truncated = keys.len() > MAX_SCAN_KEYS;
        keys.truncate(MAX_SCAN_KEYS);
        keys.sort();
        let rows = keys
            .into_iter()
            .map(|key| {
                let mut row = Map::new();
                row.insert(
                    "table_schema".to_string(),
                    Value::String(schema.to_string()),
                );
                row.insert("table_name".to_string(), Value::String(key));
                row.insert("table_type".to_string(), Value::String("KEY".to_string()));
                row
            })
            .collect();
        Ok(KeyListing { rows, truncated })
    }

    /// The type and expiry of one key in database `schema`.
    pub async fn key_info(&self, schema: &str, key: &str) -> Result<KeyInfo, String> {
        let db = parse_schema(schema)?;
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, db).await?;
        let key_type = key_type(&mut guard, key).await?;
        let ttl: RedisValue = cmd("PTTL")
            .arg(key)
            .query_async(&mut *guard)
            .await
            .map_err(driver_error)?;
        Ok(KeyInfo {
            key_type,
            ttl_ms: redis_int(&ttl).unwrap_or(-2),
        })
    }

    /// The server figures the monitor shows. It reads INFO, SLOWLOG GET and
    /// PUBSUB, and nothing that changes the server.
    pub async fn server_overview(&self) -> Result<redis_server::ServerOverview, String> {
        const SLOWLOG_ROWS: i64 = 20;
        const CHANNEL_ROWS: usize = 20;
        let mut conn = self.conn.lock().await;
        let info: RedisValue = cmd("INFO")
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let slowlog: RedisValue = cmd("SLOWLOG")
            .arg("GET")
            .arg(SLOWLOG_ROWS)
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let active: RedisValue = cmd("PUBSUB")
            .arg("CHANNELS")
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let mut names: Vec<String> = reply_items(&active).iter().map(text_of).collect();
        names.sort();
        let channel_total = names.len() as u64;
        names.truncate(CHANNEL_ROWS);
        let channels: Vec<redis_server::Channel> = if names.is_empty() {
            Vec::new()
        } else {
            let counts: RedisValue = cmd("PUBSUB")
                .arg("NUMSUB")
                .arg(&names)
                .query_async(&mut *conn)
                .await
                .map_err(driver_error)?;
            // NUMSUB answers each channel's name and its listener count in turn.
            reply_items(&counts)
                .chunks(2)
                .filter_map(|pair| match pair {
                    [name, listeners] => Some(redis_server::Channel {
                        name: text_of(name),
                        subscribers: redis_int(listeners).unwrap_or(0).max(0) as u64,
                    }),
                    _ => None,
                })
                .collect()
        };
        let entries: Vec<redis_server::SlowEntry> = reply_items(&slowlog)
            .iter()
            .filter_map(|entry| {
                let [id, time, duration, args, ..] = reply_items(entry) else {
                    return None;
                };
                let args: Vec<String> = reply_items(args).iter().map(text_of).collect();
                Some(redis_server::SlowEntry {
                    id: redis_int(id)?,
                    time_secs: redis_int(time)?,
                    duration_us: redis_int(duration)?.max(0) as u64,
                    command: redis_server::command_text(&args),
                })
            })
            .collect();
        Ok(redis_server::overview(
            &redis_server::parse_info(&info_text(&info)),
            entries,
            channels,
            channel_total,
        ))
    }

    pub async fn columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let db = parse_schema(schema)?;
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, db).await?;
        let key_type = key_type(&mut guard, table).await?;
        Ok(columns_for_type(&key_type))
    }

    pub async fn indexes(
        &self,
        _schema: &str,
        _table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        Ok(Vec::new())
    }

    /// A key's rows are named by one column, which depends on the key's type: the
    /// key itself, a hash field, a set or sorted-set member, a list index, or a stream
    /// entry ID. A key whose type names no row, such as a missing key, has none.
    pub async fn primary_keys(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let db = parse_schema(schema)?;
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, db).await?;
        let key_type = key_type(&mut guard, table).await?;
        let Some(column) = Shape::of_type(&key_type).and_then(Shape::primary_key) else {
            return Ok(Vec::new());
        };
        let mut row = Map::new();
        row.insert("column_name".to_string(), Value::String(column.to_string()));
        Ok(vec![row])
    }

    pub async fn count(
        &self,
        schema: &str,
        table: &str,
        _where_clause: Option<&str>,
        _join_clause: Option<&str>,
    ) -> Result<i64, String> {
        let db = parse_schema(schema)?;
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, db).await?;
        let key_type = key_type(&mut guard, table).await?;
        let command = match key_type.as_str() {
            "string" => "EXISTS",
            "hash" => "HLEN",
            "list" => "LLEN",
            "set" => "SCARD",
            "zset" => "ZCARD",
            "stream" => "XLEN",
            _ => return Ok(0),
        };
        let value: RedisValue = cmd(command)
            .arg(table)
            .query_async(&mut *guard)
            .await
            .map_err(driver_error)?;
        Ok(redis_int(&value).unwrap_or(0))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn preview(
        &self,
        schema: &str,
        table: &str,
        limit: i64,
        offset: i64,
        _order_by: Option<&str>,
        _order_dir: &str,
        _where_clause: Option<&str>,
        select_fields: Option<&[String]>,
        _join_clause: Option<&str>,
    ) -> Result<QueryOutput, String> {
        let db = parse_schema(schema)?;
        let limit = limit.clamp(1, MAX_PREVIEW_ITEMS);
        let offset = offset.max(0);
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, db).await?;
        let key_type = key_type(&mut guard, table).await?;

        let mut rows: Vec<Map<String, Value>> = Vec::new();
        match key_type.as_str() {
            "string" => {
                let value: RedisValue = cmd("GET")
                    .arg(table)
                    .query_async(&mut *guard)
                    .await
                    .map_err(driver_error)?;
                let mut row = Map::new();
                row.insert("key".to_string(), Value::String(table.to_string()));
                row.insert("value".to_string(), scalar_json(&value));
                rows.push(row);
            }
            "hash" => {
                for (field, item) in hash_page(&mut guard, table, offset, limit).await? {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(table.to_string()));
                    row.insert("field".to_string(), Value::String(field));
                    row.insert("value".to_string(), scalar_json(&item));
                    rows.push(row);
                }
            }
            "list" => {
                let start = offset;
                let stop = offset.saturating_add(limit).saturating_sub(1);
                let value: RedisValue = cmd("LRANGE")
                    .arg(table)
                    .arg(start)
                    .arg(stop)
                    .query_async(&mut *guard)
                    .await
                    .map_err(driver_error)?;
                for (position, item) in redis_items(&value).into_iter().enumerate() {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(table.to_string()));
                    row.insert("index".to_string(), Value::from(offset + position as i64));
                    row.insert("value".to_string(), scalar_json(&item));
                    rows.push(row);
                }
            }
            "set" => {
                for member in set_page(&mut guard, table, offset, limit).await? {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(table.to_string()));
                    row.insert("member".to_string(), Value::String(member));
                    rows.push(row);
                }
            }
            "zset" => {
                let stop = offset.saturating_add(limit).saturating_sub(1);
                let value: RedisValue = cmd("ZRANGE")
                    .arg(table)
                    .arg(offset)
                    .arg(stop)
                    .arg("WITHSCORES")
                    .query_async(&mut *guard)
                    .await
                    .map_err(driver_error)?;
                for (member, score) in zset_entries(&value) {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(table.to_string()));
                    row.insert("member".to_string(), Value::String(member));
                    row.insert("score".to_string(), number_json(score));
                    rows.push(row);
                }
            }
            "stream" => {
                let value: RedisValue = cmd("XRANGE")
                    .arg(table)
                    .arg("-")
                    .arg("+")
                    .arg("COUNT")
                    .arg(offset.saturating_add(limit))
                    .query_async(&mut *guard)
                    .await
                    .map_err(driver_error)?;
                for item in redis_items(&value)
                    .into_iter()
                    .skip(offset as usize)
                    .take(limit as usize)
                {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(table.to_string()));
                    if let RedisValue::Array(parts) = &item {
                        let id = parts.first().map(text_of).unwrap_or_default();
                        let fields = parts.get(1).map(stream_fields_json).unwrap_or(Value::Null);
                        row.insert("id".to_string(), Value::String(id));
                        row.insert("fields".to_string(), fields);
                    } else {
                        row.insert("id".to_string(), Value::Null);
                        row.insert("fields".to_string(), value_to_json(&item));
                    }
                    rows.push(row);
                }
            }
            _ => {}
        }

        if let Some(fields) = select_fields.filter(|fields| !fields.is_empty()) {
            for row in &mut rows {
                row.retain(|name, _| fields.iter().any(|field| field == name));
            }
        }

        let mut output = rows_output(rows, key_type.to_ascii_uppercase());
        if output.rows.is_empty() {
            // A page past the end still names the key's columns, so the grid
            // keeps its headers and its add-row action.
            let wanted = |name: &str| {
                select_fields.is_none_or(|fields| fields.iter().any(|field| field == name))
            };
            output.fields = key_columns(&key_type)
                .iter()
                .copied()
                .filter(|name| wanted(name))
                .map(|name| Field {
                    name: name.to_string(),
                    data_type_id: 0,
                })
                .collect();
        }
        Ok(output)
    }

    /// Every key of the database as the server serialises it (`DUMP`), with
    /// the time it has left.
    pub async fn dump(&self) -> Result<Vec<Value>, String> {
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, self.default_db).await?;
        let mut keys = BTreeSet::new();
        let mut cursor = 0u64;
        for _ in 0..MAX_SCAN_ROUNDS {
            let (next, batch): (u64, Vec<Vec<u8>>) = cmd("SCAN")
                .arg(cursor)
                .arg("COUNT")
                .arg(SCAN_BATCH)
                .query_async(&mut *guard)
                .await
                .map_err(driver_error)?;
            keys.extend(batch);
            if keys.len() > MAX_DUMP_KEYS {
                return Err(format!(
                    "more than {MAX_DUMP_KEYS} keys; use an RDB snapshot"
                ));
            }
            cursor = next;
            if cursor == 0 {
                break;
            }
        }
        if cursor != 0 {
            return Err("the keyspace could not be scanned to its end; use an RDB snapshot".into());
        }
        let mut objects = Vec::new();
        for key in keys {
            let ttl: i64 = cmd("PTTL")
                .arg(&key)
                .query_async(&mut *guard)
                .await
                .map_err(driver_error)?;
            let dump: Option<Vec<u8>> = cmd("DUMP")
                .arg(&key)
                .query_async(&mut *guard)
                .await
                .map_err(driver_error)?;
            // A key can expire between the scan and the read.
            let Some(dump) = dump else {
                continue;
            };
            objects.push(serde_json::json!({
                "name": String::from_utf8_lossy(&key),
                "key": to_hex(&key),
                "ttl": ttl.max(0),
                "dump": to_hex(&dump),
            }));
        }
        Ok(objects)
    }

    /// Writes the keys of [`RedisSession::dump`] back. Returns how many were
    /// written and how many already existed and were left alone.
    pub async fn restore(&self, objects: &[Value], replace: bool) -> Result<(u64, u64), String> {
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, self.default_db).await?;
        let (mut written, mut skipped) = (0, 0);
        for object in objects {
            let bytes = |field: &str| {
                from_hex(object[field].as_str().unwrap_or_default())
                    .ok_or_else(|| "The backup holds a damaged key".to_string())
            };
            // A backup file is data from outside: its TTL must be a number and
            // its payload a sane size, so a damaged or forged file cannot
            // send an odd TTL or a huge blob.
            let key = bytes("key")?;
            if key.is_empty() {
                return Err("The backup holds a key with no name".to_string());
            }
            let ttl = match &object["ttl"] {
                Value::Null => 0,
                value => value
                    .as_u64()
                    .ok_or_else(|| "The backup holds a damaged TTL".to_string())?,
            };
            let dump = bytes("dump")?;
            if dump.len() > MAX_RESTORE_PAYLOAD {
                return Err("The backup holds a key too large to restore".to_string());
            }
            let mut request = cmd("RESTORE");
            request.arg(key).arg(ttl).arg(dump);
            if replace {
                request.arg("REPLACE");
            }
            let reply: Result<(), redis::RedisError> = request.query_async(&mut *guard).await;
            match reply {
                Ok(()) => written += 1,
                Err(error) if error.code() == Some("BUSYKEY") => skipped += 1,
                Err(error) => return Err(driver_error(error)),
            }
        }
        Ok((written, skipped))
    }

    pub async fn run_query(&self, text: &str) -> Result<QueryOutput, String> {
        let commands = split_redis_commands(text);
        if commands.is_empty() {
            return Ok(QueryOutput::default());
        }
        // A guarded list write runs as a guarded batch, as a grid edit does.
        if let Some(tokens) = commands
            .iter()
            .map(|command| tokenize(command))
            .find(|tokens| is_guarded(tokens))
        {
            let prepared = prepare_transaction_commands(&[text.to_string()])?;
            let counts = self.run_guarded(&prepared, |_| async {}).await?;
            return Ok(QueryOutput {
                affected: counts.iter().sum(),
                command: tokens[0].to_ascii_uppercase(),
                ..QueryOutput::default()
            });
        }
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, self.default_db).await?;
        let mut last = QueryOutput::default();
        for command in commands {
            let tokens = tokenize(&command);
            if tokens.is_empty() {
                continue;
            }
            let mut request = cmd(&tokens[0]);
            for arg in &tokens[1..] {
                request.arg(arg);
            }
            let value: RedisValue = request
                .query_async(&mut *guard)
                .await
                .map_err(driver_error)?;
            last = command_output(&tokens[0], value);
        }
        Ok(last)
    }

    pub async fn transaction(&self, statements: &[String]) -> Result<Vec<u64>, String> {
        let commands = prepare_transaction_commands(statements)?;
        if commands.iter().any(|tokens| is_guarded(tokens)) {
            return self.run_guarded(&commands, |_| async {}).await;
        }
        let mut guard = self.conn.lock().await;
        select_db(&mut guard, self.default_db).await?;
        // atomic() wraps the batch in MULTI ... EXEC; commands are queued and
        // executed as one isolated unit rather than as an ungrouped loop.
        let mut pipe = redis::pipe();
        pipe.atomic();
        for tokens in &commands {
            let command = pipe.cmd(&tokens[0]);
            for arg in &tokens[1..] {
                command.arg(arg);
            }
        }
        let replies: Vec<RedisValue> = pipe.query_async(&mut *guard).await.map_err(driver_error)?;
        if replies.len() != commands.len() {
            return Err(format!(
                "Redis transaction returned {} replies for {} commands",
                replies.len(),
                commands.len()
            ));
        }
        let mut counts = Vec::with_capacity(commands.len());
        for (tokens, reply) in commands.iter().zip(replies) {
            counts.push(changed_rows(&tokens[0], &reply));
        }
        Ok(counts)
    }

    /// Runs a batch that holds guarded writes. The guards are read under WATCH, on a
    /// connection of the batch's own, and the writes run in one MULTI on that connection.
    /// If the key changes after the guards are read, EXEC aborts and nothing is written.
    /// Returns one count per command, as `transaction` does. `before_exec` runs after the
    /// guards are read and before EXEC: production passes a no-op, and a test uses it to
    /// change the key at the moment WATCH is there to catch.
    async fn run_guarded<F, Fut>(
        &self,
        commands: &[Vec<String>],
        before_exec: F,
    ) -> Result<Vec<u64>, String>
    where
        F: FnOnce(redis::Client) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let steps = guarded_steps(commands)?;
        let db = steps
            .iter()
            .find_map(|step| match step {
                GuardedStep::Select(db) => Some(*db),
                _ => None,
            })
            .unwrap_or(self.default_db);
        let key = steps
            .iter()
            .find_map(|step| step.key().map(str::to_string))
            .ok_or_else(|| "a guarded batch names no key".to_string())?;
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(driver_error)?;
        select_on(&mut conn, db).await?;
        // From here on, a write to the key by another client makes EXEC abort.
        let _: RedisValue = cmd("WATCH")
            .arg(key.as_str())
            .query_async(&mut conn)
            .await
            .map_err(driver_error)?;
        for step in &steps {
            let holds = match step {
                GuardedStep::SetIf {
                    index, expected, ..
                }
                | GuardedStep::RemoveIf {
                    index, expected, ..
                } => {
                    let held: RedisValue = cmd("LINDEX")
                        .arg(key.as_str())
                        .arg(*index)
                        .query_async(&mut conn)
                        .await
                        .map_err(driver_error)?;
                    matches!(&held, RedisValue::BulkString(bytes) if bytes.as_slice() == expected.as_bytes())
                }
                GuardedStep::DeleteEntryIf { id, fields, .. } => {
                    entry_holds(&mut conn, &key, id, fields).await?
                }
                GuardedStep::Select(_) | GuardedStep::AddEntry { .. } => true,
            };
            if !holds {
                return Err(ROW_CHANGED.to_string());
            }
        }
        before_exec(self.client.clone()).await;
        let (queued, counted) = plan_exec(&steps, sentinel);
        let mut pipe = redis::pipe();
        pipe.atomic();
        for tokens in &queued {
            let command = pipe.cmd(&tokens[0]);
            for arg in &tokens[1..] {
                command.arg(arg);
            }
        }
        let replies: Option<Vec<RedisValue>> =
            pipe.query_async(&mut conn).await.map_err(driver_error)?;
        // EXEC replies nil when WATCH aborted it: the key changed before it ran.
        let replies = replies.ok_or_else(|| ROW_CHANGED.to_string())?;
        if replies.len() != queued.len() {
            return Err(format!(
                "Redis transaction returned {} replies for {} commands",
                replies.len(),
                queued.len()
            ));
        }
        Ok(counted
            .iter()
            .map(|entry| match entry {
                Some((position, name)) => changed_rows(name, &replies[*position]),
                None => 0,
            })
            .collect())
    }
}

/// The rows one command of a transaction changed. A removal reports how many it
/// removed; a write stores one item, or none when a condition such as NX refused
/// it (a nil reply); a read or a SELECT changes nothing.
fn changed_rows(command: &str, reply: &RedisValue) -> u64 {
    match command.to_ascii_uppercase().as_str() {
        "DEL" | "UNLINK" | "HDEL" | "SREM" | "ZREM" | "EXPIRE" | "PEXPIRE" | "PERSIST"
        | "RENAMENX" | "LREM" | "XDEL" => redis_int(reply).unwrap_or(0).max(0) as u64,
        "APPEND" | "DECR" | "DECRBY" | "GETSET" | "HINCRBY" | "HINCRBYFLOAT" | "HMSET" | "HSET"
        | "HSETNX" | "INCR" | "INCRBY" | "LPOP" | "LPUSH" | "LSET" | "MSET" | "MSETNX"
        | "PFADD" | "RPOP" | "RPUSH" | "SADD" | "SET" | "SETBIT" | "SETEX" | "SETNX"
        | "SETRANGE" | "ZADD" | "ZINCRBY" | "XADD" => u64::from(!matches!(reply, RedisValue::Nil)),
        _ => 0,
    }
}

async fn select_db(conn: &mut ConnectionManager, db: u32) -> Result<(), String> {
    select_on(conn, db).await
}

/// `SELECT` on any connection, including one a guarded batch opens for itself.
async fn select_on<C: redis::aio::ConnectionLike>(conn: &mut C, db: u32) -> Result<(), String> {
    let value: RedisValue = cmd("SELECT")
        .arg(db)
        .query_async(conn)
        .await
        .map_err(driver_error)?;
    match value {
        RedisValue::Okay | RedisValue::SimpleString(_) => Ok(()),
        other => Err(format!("unexpected SELECT response: {other:?}")),
    }
}

async fn key_type(conn: &mut ConnectionManager, key: &str) -> Result<String, String> {
    let value: RedisValue = cmd("TYPE")
        .arg(key)
        .query_async(conn)
        .await
        .map_err(driver_error)?;
    Ok(text_of(&value))
}

async fn scan_keys(
    conn: &mut ConnectionManager,
    pattern: Option<&str>,
    cap: usize,
) -> Result<Vec<String>, String> {
    let mut cursor = "0".to_string();
    let mut keys: Vec<String> = Vec::new();
    // SCAN may return an element again while the keyspace rehashes, so a key is kept once.
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for _ in 0..MAX_SCAN_ROUNDS {
        let mut request = cmd("SCAN");
        request.arg(&cursor);
        if let Some(pattern) = pattern {
            request.arg("MATCH").arg(pattern);
        }
        request.arg("COUNT").arg(SCAN_BATCH);
        let value: RedisValue = request
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let parts = redis_items(&value);
        let next = parts
            .first()
            .map(text_of)
            .unwrap_or_else(|| "0".to_string());
        if let Some(batch) = parts.get(1) {
            for item in redis_items(batch) {
                let key = text_of(&item);
                if seen.insert(key.clone()) {
                    keys.push(key);
                    if keys.len() >= cap {
                        return Ok(keys);
                    }
                }
            }
        }
        if next == "0" || next.is_empty() {
            return Ok(keys);
        }
        cursor = next;
    }
    // Stopping early would show a partial list as if it were the whole.
    Err("the key search ran too long; use a narrower pattern".to_string())
}

/// The fields of a hash for one page, each with its value.
async fn hash_page(
    conn: &mut ConnectionManager,
    key: &str,
    offset: i64,
    limit: i64,
) -> Result<Vec<(String, RedisValue)>, String> {
    let size: RedisValue = cmd("HLEN")
        .arg(key)
        .query_async(&mut *conn)
        .await
        .map_err(driver_error)?;
    let pairs: Vec<(String, RedisValue)> = if redis_int(&size).unwrap_or(0) <= SMALL_KEY_ITEMS {
        let value: RedisValue = cmd("HGETALL")
            .arg(key)
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let mut pairs = redis_pairs(&value);
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        pairs
    } else {
        scan_entries(conn, "HSCAN", key, 2, window(offset, limit))
            .await?
            .into_iter()
            .map(|entry| (text_of(&entry[0]), entry[1].clone()))
            .collect()
    };
    Ok(pairs
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect())
}

/// The members of a set for one page: sorted when the set is small, otherwise
/// in `SSCAN` order, read only as far as the page needs.
async fn set_page(
    conn: &mut ConnectionManager,
    key: &str,
    offset: i64,
    limit: i64,
) -> Result<Vec<String>, String> {
    let size: RedisValue = cmd("SCARD")
        .arg(key)
        .query_async(&mut *conn)
        .await
        .map_err(driver_error)?;
    let members: Vec<String> = if redis_int(&size).unwrap_or(0) <= SMALL_KEY_ITEMS {
        let value: RedisValue = cmd("SMEMBERS")
            .arg(key)
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let mut members: Vec<String> = redis_items(&value).iter().map(text_of).collect();
        members.sort();
        members
    } else {
        scan_entries(conn, "SSCAN", key, 1, window(offset, limit))
            .await?
            .iter()
            .map(|entry| text_of(&entry[0]))
            .collect()
    };
    Ok(members
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect())
}

/// Walks `SSCAN` or `HSCAN` over `key` until `needed` entries are read or the
/// walk ends. An entry holds `width` items: a member, or a field and its value.
/// The server can return an entry more than once, so repeats are skipped.
async fn scan_entries(
    conn: &mut ConnectionManager,
    command: &str,
    key: &str,
    width: usize,
    needed: usize,
) -> Result<Vec<Vec<RedisValue>>, String> {
    let mut cursor = "0".to_string();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut entries: Vec<Vec<RedisValue>> = Vec::new();
    while entries.len() < needed {
        let value: RedisValue = cmd(command)
            .arg(key)
            .arg(&cursor)
            .arg("COUNT")
            .arg(SCAN_BATCH)
            .query_async(&mut *conn)
            .await
            .map_err(driver_error)?;
        let parts = redis_items(&value);
        let next = parts
            .first()
            .map(text_of)
            .unwrap_or_else(|| "0".to_string());
        if let Some(batch) = parts.get(1) {
            for entry in redis_items(batch).chunks(width) {
                if entry.len() == width && seen.insert(text_of(&entry[0])) {
                    entries.push(entry.to_vec());
                    if entries.len() >= needed {
                        break;
                    }
                }
            }
        }
        if next == "0" || next.is_empty() {
            break;
        }
        cursor = next;
    }
    Ok(entries)
}

/// How many entries a page needs: its offset plus its limit.
fn window(offset: i64, limit: i64) -> usize {
    offset.saturating_add(limit).max(0) as usize
}

fn redis_url(config: &ConnectionConfig) -> Result<String, String> {
    let scheme = if config.tls_policy() != crate::core::model::driver::TlsPolicy::Disabled {
        "rediss"
    } else {
        "redis"
    };
    let mut url = format!("{scheme}://");
    if !config.user.is_empty() || !config.password.is_empty() {
        if !config.user.is_empty() {
            url.push_str(&encode_component(&config.user));
        }
        if !config.password.is_empty() {
            url.push(':');
            url.push_str(&encode_component(&config.password));
        }
        url.push('@');
    }
    if config.host.contains(':') && !config.host.starts_with('[') {
        url.push('[');
        url.push_str(&encode_component(&config.host));
        url.push(']');
    } else {
        url.push_str(&encode_component(&config.host));
    }
    url.push(':');
    url.push_str(&config.port.to_string());
    let database = config.database.trim();
    if !database.is_empty() {
        url.push('/');
        url.push_str(&encode_component(database));
    }
    let params = crate::core::engine::uri::sanitize_uri_options(config, scheme == "rediss")?;
    if !params.is_empty() {
        url.push('?');
        url.push_str(
            &params
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("&"),
        );
    }
    Ok(url)
}

fn encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn parse_db(value: &str) -> Option<u32> {
    let text = value.trim();
    let body = text
        .strip_prefix("db")
        .or_else(|| text.strip_prefix("DB"))
        .unwrap_or(text);
    if body.is_empty() {
        return None;
    }
    body.parse::<u32>().ok()
}

pub(crate) fn parse_schema(schema: &str) -> Result<u32, String> {
    parse_db(schema).ok_or_else(|| format!("Invalid Redis database: {schema}"))
}

/// Commands that write one row, each guarded by the value the grid showed for it: a
/// list item (`LSETIF`, `LREMIF`) or a stream entry (`XDELIF`). Only a guarded batch
/// runs them (see `run_guarded`).
const GUARDED_COMMANDS: &[&str] = &["LSETIF", "LREMIF", "XDELIF"];

/// The error for a guarded write whose row changed after the grid read it.
const ROW_CHANGED: &str = "the row changed since it was read; reload the table and try again";

/// One command of a batch that holds guarded writes, as the batch wrote it.
#[derive(Debug, PartialEq, Eq)]
enum GuardedStep {
    /// `SELECT <db>`.
    Select(u32),
    /// `LSETIF key index expected value`: sets a list item while it holds `expected`.
    SetIf {
        key: String,
        index: u64,
        expected: String,
        value: String,
    },
    /// `LREMIF key index expected`: removes a list item while it holds `expected`.
    RemoveIf {
        key: String,
        index: u64,
        expected: String,
    },
    /// `XDELIF key id name value...`: deletes a stream entry while it holds exactly
    /// these fields.
    DeleteEntryIf {
        key: String,
        id: String,
        fields: Vec<(String, String)>,
    },
    /// `XADD key id name value...`: adds an entry to the stream.
    AddEntry {
        key: String,
        id: String,
        fields: Vec<(String, String)>,
    },
}

impl GuardedStep {
    /// The key a write step changes; `None` for SELECT.
    fn key(&self) -> Option<&str> {
        match self {
            GuardedStep::Select(_) => None,
            GuardedStep::SetIf { key, .. }
            | GuardedStep::RemoveIf { key, .. }
            | GuardedStep::DeleteEntryIf { key, .. }
            | GuardedStep::AddEntry { key, .. } => Some(key.as_str()),
        }
    }
}

/// Whether a command is one of the guarded writes.
fn is_guarded(tokens: &[String]) -> bool {
    tokens
        .first()
        .is_some_and(|name| GUARDED_COMMANDS.contains(&name.to_ascii_uppercase().as_str()))
}

fn guard_index(text: &str) -> Result<u64, String> {
    text.parse::<u64>()
        .map_err(|_| "a list item is named by its position, a whole number".to_string())
}

/// The ID a guarded write names: a whole entry ID, or `*` where `XADD` may choose it.
fn guard_id(text: &str, allow_auto: bool) -> Result<String, String> {
    if allow_auto && text == "*" {
        return Ok(text.to_string());
    }
    redis_edit::stream_entry_id(text).map(str::to_string)
}

/// The `name value` pairs a stream write names, read from the tokens after its ID.
fn guard_pairs(tokens: &[String]) -> Result<Vec<(String, String)>, String> {
    if tokens.is_empty() || !tokens.len().is_multiple_of(2) {
        return Err(
            "a stream entry is written with its fields as name and value pairs".to_string(),
        );
    }
    Ok(tokens
        .chunks(2)
        .map(|pair| (pair[0].clone(), pair[1].clone()))
        .collect())
}

/// Reads a batch that holds guarded writes. The batch names one database and one key,
/// and edits either that key's list items or its stream entries, not both. Each list
/// item and each deleted entry is named once. Any other command is refused: a command
/// that moves items would shift the positions the guards refer to.
fn guarded_steps(commands: &[Vec<String>]) -> Result<Vec<GuardedStep>, String> {
    let mut steps = Vec::with_capacity(commands.len());
    for tokens in commands {
        let name = tokens[0].to_ascii_uppercase();
        let step = match (name.as_str(), tokens.len()) {
            ("SELECT", 2) => GuardedStep::Select(
                tokens[1]
                    .parse::<u32>()
                    .map_err(|_| "the database must be a number".to_string())?,
            ),
            ("LSETIF", 5) => GuardedStep::SetIf {
                key: tokens[1].clone(),
                index: guard_index(&tokens[2])?,
                expected: tokens[3].clone(),
                value: tokens[4].clone(),
            },
            ("LREMIF", 4) => GuardedStep::RemoveIf {
                key: tokens[1].clone(),
                index: guard_index(&tokens[2])?,
                expected: tokens[3].clone(),
            },
            ("XDELIF", n) if n >= 5 && n % 2 == 1 => GuardedStep::DeleteEntryIf {
                key: tokens[1].clone(),
                id: guard_id(&tokens[2], false)?,
                fields: guard_pairs(&tokens[3..])?,
            },
            ("XADD", n) if n >= 5 && n % 2 == 1 => GuardedStep::AddEntry {
                key: tokens[1].clone(),
                id: guard_id(&tokens[2], true)?,
                fields: guard_pairs(&tokens[3..])?,
            },
            ("LSETIF", _) => {
                return Err(
                    "LSETIF takes a key, an item index, the expected value and the new value"
                        .to_string(),
                );
            }
            ("LREMIF", _) => {
                return Err("LREMIF takes a key, an item index and the expected value".to_string());
            }
            ("XDELIF", _) => {
                return Err(
                    "XDELIF takes a key, an entry ID and the fields the entry holds".to_string(),
                );
            }
            ("XADD", _) => {
                return Err("XADD takes a key, an entry ID or *, and the fields to add".to_string());
            }
            _ => {
                return Err(format!(
                    "a batch that edits a list or a stream may hold only SELECT and those edits, not `{name}`"
                ));
            }
        };
        steps.push(step);
    }
    let saw_list = steps.iter().any(|step| {
        matches!(
            step,
            GuardedStep::SetIf { .. } | GuardedStep::RemoveIf { .. }
        )
    });
    let saw_stream = steps.iter().any(|step| {
        matches!(
            step,
            GuardedStep::DeleteEntryIf { .. } | GuardedStep::AddEntry { .. }
        )
    });
    if saw_list && saw_stream {
        return Err("a batch edits either list items or stream entries, not both".to_string());
    }
    let mut database = None;
    let mut key: Option<&str> = None;
    let mut indexes = BTreeSet::new();
    let mut entries = BTreeSet::new();
    for step in &steps {
        match step {
            GuardedStep::Select(db) => {
                if database.is_some_and(|known| known != *db) {
                    return Err("a batch works in one database".to_string());
                }
                database = Some(*db);
            }
            GuardedStep::SetIf { index, .. } | GuardedStep::RemoveIf { index, .. } => {
                if !indexes.insert(*index) {
                    return Err("an item is named twice in one batch".to_string());
                }
            }
            GuardedStep::DeleteEntryIf { id, .. } => {
                if !entries.insert(id.as_str()) {
                    return Err("an entry is deleted twice in one batch".to_string());
                }
            }
            GuardedStep::AddEntry { .. } => {}
        }
        if let Some(name) = step.key() {
            if key.is_some_and(|known| known != name) {
                return Err("a batch edits one key".to_string());
            }
            key = Some(name);
        }
    }
    Ok(steps)
}

/// The EXEC reply that counts a step: its position, and the command it counts as.
type CountedReply = Option<(usize, &'static str)>;

/// A value no list item holds. Each call returns a new one, so the removals in one
/// batch never match one another.
fn sentinel() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    format!(
        "flashdb:removed:{}:{nanos}:{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The commands a guarded batch runs inside its MULTI, and for each step the reply that
/// counts it. Every list LSET runs before any LREM, since an LREM shifts the items after
/// it and the other guards refer to the positions read before the batch began. A
/// removal first marks its item with a sentinel, then removes the sentinel, so it
/// removes exactly its own item. Stream steps run in the batch's order.
fn plan_exec(
    steps: &[GuardedStep],
    mut sentinel: impl FnMut() -> String,
) -> (Vec<Vec<String>>, Vec<CountedReply>) {
    let mut queued: Vec<Vec<String>> = Vec::new();
    let mut counted: Vec<CountedReply> = vec![None; steps.len()];
    let mut removals: Vec<(usize, Vec<String>)> = Vec::new();
    for (step_no, step) in steps.iter().enumerate() {
        match step {
            GuardedStep::Select(_) => {}
            GuardedStep::SetIf {
                key, index, value, ..
            } => {
                queued.push(vec![
                    "LSET".to_string(),
                    key.clone(),
                    index.to_string(),
                    value.clone(),
                ]);
                counted[step_no] = Some((queued.len() - 1, "LSET"));
            }
            GuardedStep::RemoveIf { key, index, .. } => {
                let mark = sentinel();
                queued.push(vec![
                    "LSET".to_string(),
                    key.clone(),
                    index.to_string(),
                    mark.clone(),
                ]);
                removals.push((
                    step_no,
                    vec!["LREM".to_string(), key.clone(), "1".to_string(), mark],
                ));
            }
            GuardedStep::DeleteEntryIf { key, id, .. } => {
                queued.push(vec!["XDEL".to_string(), key.clone(), id.clone()]);
                counted[step_no] = Some((queued.len() - 1, "XDEL"));
            }
            GuardedStep::AddEntry { key, id, fields } => {
                let mut tokens = vec!["XADD".to_string(), key.clone(), id.clone()];
                for (name, value) in fields {
                    tokens.push(name.clone());
                    tokens.push(value.clone());
                }
                queued.push(tokens);
                counted[step_no] = Some((queued.len() - 1, "XADD"));
            }
        }
    }
    for (step_no, removal) in removals {
        queued.push(removal);
        counted[step_no] = Some((queued.len() - 1, "LREM"));
    }
    (queued, counted)
}

/// Whether the stream `key` still holds the entry `id` with exactly `fields`, in any
/// order. An entry never changes in place, so this checks that it is still there.
async fn entry_holds(
    conn: &mut redis::aio::MultiplexedConnection,
    key: &str,
    id: &str,
    fields: &[(String, String)],
) -> Result<bool, String> {
    let reply: RedisValue = cmd("XRANGE")
        .arg(key)
        .arg(id)
        .arg(id)
        .query_async(conn)
        .await
        .map_err(driver_error)?;
    let entries = redis_items(&reply);
    let [entry] = entries.as_slice() else {
        return Ok(false);
    };
    let RedisValue::Array(parts) = entry else {
        return Ok(false);
    };
    let Some(RedisValue::Array(flat)) = parts.get(1) else {
        return Ok(false);
    };
    let mut held: Vec<(String, String)> = flat
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| (text_of(&pair[0]), text_of(&pair[1])))
        .collect();
    let mut wanted = fields.to_vec();
    held.sort();
    wanted.sort();
    Ok(held == wanted)
}

/// Commands permitted inside an atomic Redis transaction. Transaction control
/// and server-management commands are deliberately excluded so the pipeline's
/// MULTI/EXEC framing cannot be broken by a queued command.
const TRANSACTION_COMMANDS: &[&str] = &[
    "APPEND",
    "BITCOUNT",
    "BITSET",
    "DECR",
    "DECRBY",
    "DEL",
    "EXISTS",
    "EXPIRE",
    "GET",
    "GETBIT",
    "GETRANGE",
    "GETSET",
    "HDEL",
    "HEXISTS",
    "HGET",
    "HGETALL",
    "HINCRBY",
    "HINCRBYFLOAT",
    "HMGET",
    "HMSET",
    "HSET",
    "HSETNX",
    "INCR",
    "INCRBY",
    "KEYS",
    "LLEN",
    "LPOP",
    "LPUSH",
    "LRANGE",
    "LSET",
    "MGET",
    "MSET",
    "MSETNX",
    "PERSIST",
    "PEXPIRE",
    "PFADD",
    "PFCOUNT",
    "PTTL",
    "RENAMENX",
    "XADD",
    "RPOP",
    "RPUSH",
    "SADD",
    "SCAN",
    "SET",
    "SETBIT",
    "SETEX",
    "SETNX",
    "SETRANGE",
    "SISMEMBER",
    "SMEMBERS",
    "SREM",
    "STRLEN",
    "TTL",
    "TYPE",
    "UNLINK",
    "ZADD",
    "ZCARD",
    "ZINCRBY",
    "ZRANGE",
    "ZREM",
    "ZSCORE",
];

/// Validate and flatten renderer-supplied statements into command tokens that
/// can safely be queued in a MULTI/EXEC pipeline.
pub(crate) fn prepare_transaction_commands(
    statements: &[String],
) -> Result<Vec<Vec<String>>, String> {
    let mut commands = Vec::new();
    for statement in statements {
        for command in split_redis_commands(statement) {
            let tokens = tokenize(&command);
            if tokens.is_empty() {
                continue;
            }
            let name = tokens[0].to_ascii_uppercase();
            let allowed = TRANSACTION_COMMANDS.contains(&name.as_str())
                || GUARDED_COMMANDS.contains(&name.as_str())
                || is_database_select(&name, &tokens);
            if !allowed {
                return Err(format!(
                    "Redis command `{name}` is not allowed in a transaction"
                ));
            }
            commands.push(tokens);
        }
    }
    if commands.is_empty() {
        return Err("empty Redis transaction: no valid commands".to_string());
    }
    Ok(commands)
}

/// `SELECT <index>` is allowed in a batch, so a batch can name the database its
/// writes go to. Every other form of SELECT is refused.
fn is_database_select(name: &str, tokens: &[String]) -> bool {
    name == "SELECT"
        && tokens.len() == 2
        && !tokens[1].is_empty()
        && tokens[1].bytes().all(|byte| byte.is_ascii_digit())
}

pub fn split_redis_commands(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let statement = trimmed.strip_suffix(';').unwrap_or(trimmed).trim();
        if !statement.is_empty() {
            out.push(statement.to_string());
        }
    }
    out
}

pub fn tokenize(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        match quote {
            Some(mark) => {
                if ch == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    current.push(match next {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        other => other,
                    });
                    i += 2;
                    continue;
                }
                if ch == mark {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    has_token = true;
                } else if ch == '\\' && i + 1 < chars.len() {
                    current.push(chars[i + 1]);
                    has_token = true;
                    i += 2;
                    continue;
                } else if ch.is_whitespace() {
                    if has_token {
                        tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                } else {
                    current.push(ch);
                    has_token = true;
                }
            }
        }
        i += 1;
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

fn columns_for_type(key_type: &str) -> Vec<Map<String, Value>> {
    let names: &[(&str, &str)] = match key_type {
        "string" => &[("value", "string")],
        "hash" => &[("field", "string"), ("value", "string")],
        "list" => &[("index", "integer"), ("value", "string")],
        "set" => &[("member", "string")],
        "zset" => &[("member", "string"), ("score", "double")],
        "stream" => &[("id", "string"), ("fields", "json")],
        _ => &[],
    };
    names
        .iter()
        .enumerate()
        .map(|(index, (name, data_type))| {
            let mut row = Map::new();
            row.insert(
                "column_name".to_string(),
                Value::String((*name).to_string()),
            );
            row.insert(
                "data_type".to_string(),
                Value::String((*data_type).to_string()),
            );
            row.insert("is_nullable".to_string(), Value::String("YES".to_string()));
            // A list item is always appended, so its index is never typed in.
            let default = if key_type == "list" && *name == "index" {
                Value::String("append".to_string())
            } else {
                Value::Null
            };
            row.insert("column_default".to_string(), default);
            row.insert("character_maximum_length".to_string(), Value::Null);
            row.insert(
                "ordinal_position".to_string(),
                Value::from((index + 1) as i64),
            );
            row
        })
        .collect()
}

fn info_text(value: &RedisValue) -> String {
    match value {
        RedisValue::VerbatimString { text, .. } => text.clone(),
        RedisValue::BulkString(bytes) => String::from_utf8_lossy(bytes).to_string(),
        RedisValue::SimpleString(text) => text.clone(),
        other => text_of(other),
    }
}

fn info_field(text: &str, field: &str) -> Option<String> {
    let prefix = format!("{field}:");
    text.lines().map(str::trim).find_map(|line| {
        line.strip_prefix(&prefix)
            .map(|value| value.trim().to_string())
    })
}

fn redis_items(value: &RedisValue) -> Vec<RedisValue> {
    match value {
        RedisValue::Array(items) | RedisValue::Set(items) => items.clone(),
        RedisValue::Push { data, .. } => data.clone(),
        other => vec![other.clone()],
    }
}

fn redis_pairs(value: &RedisValue) -> Vec<(String, RedisValue)> {
    match value {
        RedisValue::Map(pairs) => pairs
            .iter()
            .map(|(key, value)| (text_of(key), value.clone()))
            .collect(),
        RedisValue::Array(items) => items
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (text_of(&pair[0]), pair[1].clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn zset_entries(value: &RedisValue) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    match value {
        RedisValue::Map(pairs) => {
            for (member, score) in pairs {
                out.push((text_of(member), redis_double(score)));
            }
        }
        RedisValue::Array(items) => {
            let nested = items
                .iter()
                .all(|item| matches!(item, RedisValue::Array(_)));
            if nested && !items.is_empty() {
                for item in items {
                    if let RedisValue::Array(parts) = item
                        && let Some(member) = parts.first()
                    {
                        let score = parts.get(1).map(redis_double).unwrap_or(0.0);
                        out.push((text_of(member), score));
                    }
                }
            } else {
                for pair in items.as_chunks::<2>().0 {
                    out.push((text_of(&pair[0]), redis_double(&pair[1])));
                }
            }
        }
        _ => {}
    }
    out
}

fn redis_int(value: &RedisValue) -> Option<i64> {
    match value {
        RedisValue::Int(number) => Some(*number),
        RedisValue::BulkString(bytes) => String::from_utf8_lossy(bytes).trim().parse().ok(),
        RedisValue::SimpleString(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn redis_double(value: &RedisValue) -> f64 {
    match value {
        RedisValue::Double(number) => *number,
        RedisValue::Int(number) => *number as f64,
        RedisValue::BulkString(bytes) => String::from_utf8_lossy(bytes).parse().unwrap_or(0.0),
        RedisValue::SimpleString(text) => text.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// The items of an array reply. Any other reply has none.
fn reply_items(value: &RedisValue) -> &[RedisValue] {
    match value {
        RedisValue::Array(items) => items,
        _ => &[],
    }
}

fn text_of(value: &RedisValue) -> String {
    match value {
        RedisValue::BulkString(bytes) => String::from_utf8_lossy(bytes).to_string(),
        RedisValue::SimpleString(text) => text.clone(),
        RedisValue::VerbatimString { text, .. } => text.clone(),
        RedisValue::Int(number) => number.to_string(),
        RedisValue::Double(number) => number.to_string(),
        RedisValue::Boolean(flag) => flag.to_string(),
        RedisValue::Okay => "OK".to_string(),
        RedisValue::Nil => String::new(),
        other => format!("{other:?}"),
    }
}

fn scalar_json(value: &RedisValue) -> Value {
    match value {
        RedisValue::Nil => Value::Null,
        RedisValue::Int(number) => Value::from(*number),
        RedisValue::Double(number) => number_json(*number),
        RedisValue::Boolean(flag) => Value::Bool(*flag),
        RedisValue::BulkString(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => Value::String(text.to_string()),
            Err(_) => Value::String(hex_bytes(bytes)),
        },
        RedisValue::SimpleString(text) => Value::String(text.clone()),
        RedisValue::VerbatimString { text, .. } => Value::String(text.clone()),
        RedisValue::Okay => Value::String("OK".to_string()),
        other => value_to_json(other),
    }
}

/// A stream entry's fields as the grid shows them: a JSON object of name to value, or,
/// when a name repeats, the flat list of names and values, since an object would drop
/// one of them.
fn stream_fields_json(fields: &RedisValue) -> Value {
    let RedisValue::Array(items) = fields else {
        return value_to_json(fields);
    };
    let names: Vec<String> = items
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| text_of(&pair[0]))
        .collect();
    let unique: BTreeSet<&String> = names.iter().collect();
    if items.len() % 2 == 0 && unique.len() == names.len() {
        let mut map = Map::new();
        for pair in items.as_chunks::<2>().0 {
            map.insert(text_of(&pair[0]), value_to_json(&pair[1]));
        }
        Value::Object(map)
    } else {
        Value::Array(items.iter().map(value_to_json).collect())
    }
}

fn value_to_json(value: &RedisValue) -> Value {
    match value {
        RedisValue::Nil => Value::Null,
        RedisValue::Int(number) => Value::from(*number),
        RedisValue::Double(number) => number_json(*number),
        RedisValue::Boolean(flag) => Value::Bool(*flag),
        RedisValue::BulkString(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => Value::String(text.to_string()),
            Err(_) => Value::String(hex_bytes(bytes)),
        },
        RedisValue::SimpleString(text) => Value::String(text.clone()),
        RedisValue::VerbatimString { text, .. } => Value::String(text.clone()),
        RedisValue::Okay => Value::String("OK".to_string()),
        RedisValue::Array(items) | RedisValue::Set(items) => {
            Value::Array(items.iter().map(value_to_json).collect())
        }
        RedisValue::Push { data, .. } => Value::Array(data.iter().map(value_to_json).collect()),
        RedisValue::Map(pairs) => {
            let mut map = Map::new();
            for (key, item) in pairs {
                map.insert(text_of(key), value_to_json(item));
            }
            Value::Object(map)
        }
        RedisValue::Attribute { data, .. } => value_to_json(data),
        RedisValue::BigNumber(number) => Value::String(number.to_string()),
        other => Value::String(format!("{other:?}")),
    }
}

fn number_json(number: f64) -> Value {
    serde_json::Number::from_f64(number)
        .map(Value::Number)
        .unwrap_or_else(|| Value::String(number.to_string()))
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::from("\\x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The columns a key of this type shows, in order.
fn key_columns(key_type: &str) -> &'static [&'static str] {
    match key_type {
        "string" => &["key", "value"],
        "hash" => &["key", "field", "value"],
        "list" => &["key", "index", "value"],
        "set" => &["key", "member"],
        "zset" => &["key", "member", "score"],
        "stream" => &["key", "id", "fields"],
        _ => &[],
    }
}

fn rows_output(rows: Vec<Map<String, Value>>, command: String) -> QueryOutput {
    let mut fields: Vec<Field> = Vec::new();
    let mut seen = BTreeSet::new();
    for row in &rows {
        for name in row.keys() {
            if seen.insert(name.clone()) {
                fields.push(Field {
                    name: name.clone(),
                    data_type_id: 0,
                });
            }
        }
    }
    QueryOutput {
        fields,
        rows,
        affected: 0,
        command,
    }
}

fn command_output(command: &str, value: RedisValue) -> QueryOutput {
    let upper = command.to_ascii_uppercase();
    match upper.as_str() {
        "HGETALL" => {
            let rows = redis_pairs(&value)
                .into_iter()
                .map(|(field, item)| {
                    let mut row = Map::new();
                    row.insert("field".to_string(), Value::String(field));
                    row.insert("value".to_string(), scalar_json(&item));
                    row
                })
                .collect();
            rows_output(rows, upper)
        }
        "INFO" => info_rows(info_text(&value), upper),
        "CONFIG" => {
            let rows = redis_pairs(&value)
                .into_iter()
                .map(|(key, item)| {
                    let mut row = Map::new();
                    row.insert("parameter".to_string(), Value::String(key));
                    row.insert("value".to_string(), scalar_json(&item));
                    row
                })
                .collect();
            rows_output(rows, upper)
        }
        "KEYS" => {
            let rows = redis_items(&value)
                .into_iter()
                .map(|item| {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(text_of(&item)));
                    row
                })
                .collect();
            rows_output(rows, upper)
        }
        "SCAN" => {
            let parts = redis_items(&value);
            let cursor = parts.first().map(text_of).unwrap_or_default();
            let rows = parts
                .get(1)
                .map(redis_items)
                .unwrap_or_default()
                .into_iter()
                .map(|item| {
                    let mut row = Map::new();
                    row.insert("key".to_string(), Value::String(text_of(&item)));
                    row.insert("cursor".to_string(), Value::String(cursor.clone()));
                    row
                })
                .collect();
            rows_output(rows, upper)
        }
        "HSCAN" | "SSCAN" | "ZSCAN" => {
            let parts = redis_items(&value);
            let cursor = parts.first().map(text_of).unwrap_or_default();
            let entries = parts
                .get(1)
                .map(redis_pairs)
                .unwrap_or_default()
                .into_iter()
                .map(|(member, item)| {
                    let mut row = Map::new();
                    row.insert("member".to_string(), Value::String(member));
                    row.insert("value".to_string(), scalar_json(&item));
                    row.insert("cursor".to_string(), Value::String(cursor.clone()));
                    row
                })
                .collect();
            rows_output(entries, upper)
        }
        _ => match &value {
            RedisValue::Array(_) | RedisValue::Set(_) | RedisValue::Map(_) => {
                let items = redis_items(&value);
                if items.iter().all(|item| {
                    matches!(
                        item,
                        RedisValue::Int(_)
                            | RedisValue::BulkString(_)
                            | RedisValue::SimpleString(_)
                            | RedisValue::Double(_)
                            | RedisValue::Boolean(_)
                            | RedisValue::Nil
                            | RedisValue::VerbatimString { .. }
                    )
                }) {
                    let rows = items
                        .into_iter()
                        .map(|item| {
                            let mut row = Map::new();
                            row.insert("value".to_string(), scalar_json(&item));
                            row
                        })
                        .collect();
                    rows_output(rows, upper)
                } else {
                    let rows = items
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| {
                            let mut row = Map::new();
                            row.insert("index".to_string(), Value::from(index as i64));
                            row.insert("value".to_string(), value_to_json(&item));
                            row
                        })
                        .collect();
                    rows_output(rows, upper)
                }
            }
            RedisValue::Nil => QueryOutput {
                fields: vec![Field {
                    name: "result".to_string(),
                    data_type_id: 0,
                }],
                rows: Vec::new(),
                affected: 0,
                command: upper,
            },
            other => {
                let mut row = Map::new();
                row.insert("result".to_string(), scalar_json(other));
                QueryOutput {
                    fields: vec![Field {
                        name: "result".to_string(),
                        data_type_id: 0,
                    }],
                    rows: vec![row],
                    affected: 0,
                    command: upper,
                }
            }
        },
    }
}

fn info_rows(text: String, command: String) -> QueryOutput {
    let mut rows = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('#') {
            section = name.trim().to_string();
            continue;
        }
        if let Some(colon) = line.find(':') {
            let mut row = Map::new();
            row.insert("section".to_string(), Value::String(section.clone()));
            row.insert("key".to_string(), Value::String(line[..colon].to_string()));
            row.insert(
                "value".to_string(),
                Value::String(line[colon + 1..].to_string()),
            );
            rows.push(row);
        }
    }
    rows_output(rows, command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::engine::redis_edit;

    #[test]
    fn command_splitting_skips_comments_and_blanks() {
        let text = "# comment\nSET a 1\n\n  GET a;  \n# tail\n";
        assert_eq!(
            split_redis_commands(text),
            vec!["SET a 1".to_string(), "GET a".to_string()]
        );
    }

    #[test]
    fn tokenizer_handles_quotes_and_escapes() {
        assert_eq!(
            tokenize(r#"SET greeting "hello world""#),
            vec!["SET", "greeting", "hello world"]
        );
        assert_eq!(
            tokenize(r#"SET path 'C:\\temp'"#),
            vec!["SET", "path", r"C:\temp"]
        );
        assert_eq!(
            tokenize("HSET user name 'Ada Lovelace'"),
            vec!["HSET", "user", "name", "Ada Lovelace"]
        );
        assert_eq!(tokenize("  "), Vec::<String>::new());
    }

    #[test]
    fn redis_transaction_batch_empty_and_invalid_commands_are_rejected() {
        assert!(prepare_transaction_commands(&[]).is_err());
        assert!(prepare_transaction_commands(&["   ".to_string(), "# only".to_string()]).is_err());
        assert!(prepare_transaction_commands(&["MULTI".to_string()]).is_err());
        assert!(prepare_transaction_commands(&["EXEC".to_string()]).is_err());
        assert!(prepare_transaction_commands(&["EVAL \"return 1\" 0".to_string()]).is_err());
        assert!(prepare_transaction_commands(&["FLUSHALL".to_string()]).is_err());
    }

    #[test]
    fn redis_transaction_batch_flattens_and_validates_commands() {
        let batch = prepare_transaction_commands(&[
            "SET user:1 Ada\nHSET user:2 name Bob".to_string(),
            "# comment\nGET user:1".to_string(),
        ])
        .unwrap();
        assert_eq!(batch.len(), 3);
        assert_eq!(batch[0], vec!["SET", "user:1", "Ada"]);
        assert_eq!(batch[1], vec!["HSET", "user:2", "name", "Bob"]);
        assert_eq!(batch[2], vec!["GET", "user:1"]);
    }

    #[test]
    fn schema_parsing() {
        assert_eq!(parse_db("db3"), Some(3));
        assert_eq!(parse_db("7"), Some(7));
        assert_eq!(parse_db(""), None);
        assert_eq!(parse_db("main"), None);
        assert!(parse_schema("db1").is_ok());
        assert!(parse_schema("public").is_err());
    }

    #[test]
    fn redis_urls_include_credentials_and_tls() {
        let mut config = ConnectionConfig {
            driver: crate::core::model::driver::Driver::Redis,
            host: "cache.local".to_string(),
            port: 6379,
            database: "2".to_string(),
            ..Default::default()
        };
        config.user = "default".to_string();
        config.password = "p@ss word".to_string();
        assert_eq!(
            redis_url(&config).unwrap(),
            "redis://default:p%40ss%20word@cache.local:6379/2"
        );
        config.ssl = Some(crate::core::model::driver::SslSetting::Bool(true));
        assert!(redis_url(&config).unwrap().starts_with("rediss://"));
        assert!(redis_url(&config).unwrap().ends_with("tls=true"));
    }

    #[test]
    fn redis_uri_blocks_tls_downgrade_and_encodes_values() {
        let mut config = ConnectionConfig {
            driver: crate::core::model::driver::Driver::Redis,
            host: "cache.local".to_string(),
            port: 6379,
            ssl: Some(crate::core::model::driver::SslSetting::Bool(true)),
            ..Default::default()
        };
        config
            .options
            .insert("tls".to_string(), "false".to_string());
        config
            .options
            .insert("lib name".to_string(), "a&b".to_string());
        let url = redis_url(&config).unwrap();
        assert!(url.contains("tls=true"));
        assert!(!url.contains("tls=false"));
        assert!(url.contains("lib%20name=a%26b"));

        config.options.insert(
            "tlsAllowInvalidCertificates".to_string(),
            "true".to_string(),
        );
        assert!(redis_url(&config).is_err());
    }

    #[test]
    fn hgetall_flat_and_map_shapes() {
        let flat = RedisValue::Array(vec![
            RedisValue::BulkString(b"name".to_vec()),
            RedisValue::BulkString(b"Ada".to_vec()),
            RedisValue::BulkString(b"role".to_vec()),
            RedisValue::BulkString(b"admin".to_vec()),
        ]);
        assert_eq!(redis_pairs(&flat).len(), 2);
        let map = RedisValue::Map(vec![(
            RedisValue::BulkString(b"name".to_vec()),
            RedisValue::BulkString(b"Ada".to_vec()),
        )]);
        assert_eq!(
            redis_pairs(&map),
            vec![("name".to_string(), RedisValue::BulkString(b"Ada".to_vec()))]
        );
    }

    #[test]
    fn zset_nested_and_flat_shapes() {
        let flat = RedisValue::Array(vec![
            RedisValue::BulkString(b"alpha".to_vec()),
            RedisValue::BulkString(b"1.5".to_vec()),
            RedisValue::BulkString(b"beta".to_vec()),
            RedisValue::BulkString(b"2".to_vec()),
        ]);
        assert_eq!(
            zset_entries(&flat),
            vec![("alpha".to_string(), 1.5), ("beta".to_string(), 2.0)]
        );
        let nested = RedisValue::Array(vec![RedisValue::Array(vec![
            RedisValue::BulkString(b"alpha".to_vec()),
            RedisValue::Double(1.5),
        ])]);
        assert_eq!(zset_entries(&nested), vec![("alpha".to_string(), 1.5)]);
    }

    #[test]
    fn outputs_shape_common_commands() {
        let value = RedisValue::Array(vec![
            RedisValue::BulkString(b"one".to_vec()),
            RedisValue::BulkString(b"two".to_vec()),
        ]);
        let out = command_output("MGET", value);
        assert_eq!(out.fields.len(), 1);
        assert_eq!(out.fields[0].name, "value");
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[1]["value"], Value::String("two".to_string()));

        let info = info_rows(
            "# Server\r\nredis_version:7.2.4\r\n# Clients\r\nconnected_clients:3\r\n".to_string(),
            "INFO".to_string(),
        );
        assert_eq!(info.rows.len(), 2);
        assert_eq!(info.rows[0]["section"], Value::String("Server".to_string()));
        assert_eq!(
            info.rows[0]["key"],
            Value::String("redis_version".to_string())
        );
        assert_eq!(info.rows[1]["value"], Value::String("3".to_string()));
    }

    #[test]
    fn scan_output_exposes_cursor() {
        let value = RedisValue::Array(vec![
            RedisValue::BulkString(b"17".to_vec()),
            RedisValue::Array(vec![
                RedisValue::BulkString(b"user:1".to_vec()),
                RedisValue::BulkString(b"user:2".to_vec()),
            ]),
        ]);
        let out = command_output("SCAN", value);
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[0]["key"], Value::String("user:1".to_string()));
        assert_eq!(out.rows[0]["cursor"], Value::String("17".to_string()));
    }

    #[test]
    fn a_batch_may_select_a_database_by_index_only() {
        assert!(prepare_transaction_commands(&["SELECT 3\nSET a 1".to_string()]).is_ok());
        for refused in [
            "SELECT",
            "SELECT 3 4",
            "SELECT x",
            "SELECT -1",
            "SELECT 3 AS",
        ] {
            assert!(
                prepare_transaction_commands(&[refused.to_string()]).is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_transaction_counts_the_rows_each_command_changed() {
        assert_eq!(changed_rows("HSET", &RedisValue::Int(0)), 1);
        assert_eq!(changed_rows("SET", &RedisValue::Okay), 1);
        assert_eq!(changed_rows("SET", &RedisValue::Nil), 0);
        assert_eq!(changed_rows("UNLINK", &RedisValue::Int(1)), 1);
        assert_eq!(changed_rows("zrem", &RedisValue::Int(0)), 0);
        assert_eq!(changed_rows("SELECT", &RedisValue::Okay), 0);
        assert_eq!(changed_rows("GET", &RedisValue::Okay), 0);
        // EXPIRE, PERSIST and RENAMENX answer 1 or 0 for whether they changed a key.
        assert_eq!(changed_rows("EXPIRE", &RedisValue::Int(0)), 0);
        assert_eq!(changed_rows("EXPIRE", &RedisValue::Int(1)), 1);
        assert_eq!(changed_rows("PERSIST", &RedisValue::Int(0)), 0);
        assert_eq!(changed_rows("renamenx", &RedisValue::Int(0)), 0);
        assert_eq!(changed_rows("RENAMENX", &RedisValue::Int(1)), 1);
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_key_keeps_its_expiry_through_a_rename_and_a_rename_never_overwrites() {
        use crate::core::engine::redis_edit::{
            expire_command, persist_command, rename_command, statement, unlink_command,
        };
        let (session, _serial) = live_session().await;
        let (key, moved, taken) = (
            "flashdb:test:ttl",
            "flashdb:test:ttl:moved",
            "flashdb:test:ttl:taken",
        );
        let clean = format!("SELECT 5\nUNLINK \"{key}\"\nUNLINK \"{moved}\"\nUNLINK \"{taken}\"",);
        session.transaction(&[clean]).await.unwrap();
        session
            .transaction(&[statement(
                5,
                &[
                    format!("SET \"{key}\" \"v\""),
                    format!("SET \"{taken}\" \"other\""),
                ],
            )])
            .await
            .unwrap();

        let info = session.key_info("5", key).await.unwrap();
        assert_eq!(info.key_type, "string");
        assert_eq!(info.ttl_ms, -1, "no expiry at first");

        let counts = session
            .transaction(&[statement(5, &[expire_command(key, 120).unwrap()])])
            .await
            .unwrap();
        assert_eq!(counts, [0, 1], "the SELECT counts 0");
        let missing = session
            .transaction(&[statement(
                5,
                &[expire_command("flashdb:test:ttl:absent", 60).unwrap()],
            )])
            .await
            .unwrap();
        assert_eq!(missing, [0, 0], "EXPIRE on a missing key changes nothing");
        let timed = session.key_info("5", key).await.unwrap();
        assert!(timed.ttl_ms > 0 && timed.ttl_ms <= 120_000, "{timed:?}");

        // RENAMENX refuses an existing target: nothing moves and nothing is lost.
        let refused = session
            .transaction(&[statement(5, &[rename_command(key, taken).unwrap()])])
            .await
            .unwrap();
        assert_eq!(refused, [0, 0]);
        assert_eq!(session.key_info("5", key).await.unwrap().key_type, "string");

        let renamed = session
            .transaction(&[statement(5, &[rename_command(key, moved).unwrap()])])
            .await
            .unwrap();
        assert_eq!(renamed, [0, 1]);
        let after = session.key_info("5", moved).await.unwrap();
        assert!(after.ttl_ms > 0, "RENAME keeps the expiry: {after:?}");
        assert_eq!(session.key_info("5", key).await.unwrap().key_type, "none");

        let persisted = session
            .transaction(&[statement(5, &[persist_command(moved).unwrap()])])
            .await
            .unwrap();
        assert_eq!(persisted, [0, 1]);
        assert_eq!(session.key_info("5", moved).await.unwrap().ttl_ms, -1);
        let again = session
            .transaction(&[statement(5, &[persist_command(moved).unwrap()])])
            .await
            .unwrap();
        assert_eq!(again, [0, 0], "PERSIST without an expiry changes nothing");

        let removed = session
            .transaction(&[statement(5, &[unlink_command(moved).unwrap()])])
            .await
            .unwrap();
        assert_eq!(removed, [0, 1]);
        let gone = session.key_info("5", moved).await.unwrap();
        assert_eq!((gone.key_type.as_str(), gone.ttl_ms), ("none", -2));
        session
            .transaction(&[statement(5, &[unlink_command(taken).unwrap()])])
            .await
            .unwrap();
    }

    /// Writes `names` to DB 5 (`write`), or removes them from it.
    async fn set_or_remove(session: &RedisSession, names: &[String], write: bool) {
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        if write {
            let mut pipe = redis::pipe();
            for name in names {
                pipe.cmd("SET").arg(name.as_str()).arg("x");
            }
            let _: RedisValue = pipe.query_async(&mut *conn).await.unwrap();
        } else {
            let mut unlink = cmd("UNLINK");
            for name in names {
                unlink.arg(name.as_str());
            }
            let _: RedisValue = unlink.query_async(&mut *conn).await.unwrap();
        }
    }

    /// A pattern lists only the keys it matches, and a listing that the cap cut
    /// short says so. The keys are written to DB 5 under a name unique to this
    /// process, and removed again.
    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_pattern_lists_its_keys_and_says_when_the_cap_cut_the_listing() {
        let (session, _serial) = live_session().await;
        let prefix = format!("flashdb:test:scan:{}:", std::process::id());
        let names: Vec<String> = (0..=MAX_SCAN_KEYS)
            .map(|index| format!("{prefix}{index}"))
            .collect();
        set_or_remove(&session, &names, false).await;
        set_or_remove(&session, &names, true).await;

        // One key more than the cap matches: the listing keeps the cap and says it stopped.
        let every = format!("{prefix}*");
        let all = session
            .key_listing("5", Some(every.as_str()))
            .await
            .unwrap();
        assert_eq!(all.rows.len(), MAX_SCAN_KEYS);
        assert!(all.truncated);

        // Keys 1, 10-19, 100-199 and 1000-1999 begin with a 1: 1111 keys, under the cap.
        let ones = format!("{prefix}1*");
        let listed = session.key_listing("5", Some(ones.as_str())).await.unwrap();
        assert_eq!(listed.rows.len(), 1111);
        assert!(!listed.truncated);

        let absent = format!("{prefix}absent*");
        let none = session
            .key_listing("5", Some(absent.as_str()))
            .await
            .unwrap();
        assert!(none.rows.is_empty());
        assert!(!none.truncated);

        set_or_remove(&session, &names, false).await;
    }

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn a_guarded_batch_reads_one_list_each_item_once_and_no_other_command() {
        let batch = |text: &str| prepare_transaction_commands(&[text.to_string()]).unwrap();
        let steps =
            guarded_steps(&batch("SELECT 5\nLSETIF k 1 \"a\" \"b\"\nLREMIF k 2 \"c\"")).unwrap();
        assert_eq!(
            steps,
            vec![
                GuardedStep::Select(5),
                GuardedStep::SetIf {
                    key: "k".into(),
                    index: 1,
                    expected: "a".into(),
                    value: "b".into(),
                },
                GuardedStep::RemoveIf {
                    key: "k".into(),
                    index: 2,
                    expected: "c".into(),
                },
            ]
        );
        // A command that moves items would shift the positions the guards refer to.
        assert!(guarded_steps(&batch("LSETIF k 1 \"a\" \"b\"\nLPUSH k x")).is_err());
        // One list, each item once, and one database.
        assert!(guarded_steps(&batch("LSETIF k 1 \"a\" \"b\"\nLREMIF j 2 \"c\"")).is_err());
        assert!(guarded_steps(&batch("LSETIF k 1 \"a\" \"b\"\nLREMIF k 1 \"a\"")).is_err());
        assert!(guarded_steps(&batch("SELECT 5\nSELECT 6\nLREMIF k 1 \"a\"")).is_err());
        // The arguments of each guard.
        assert!(guarded_steps(&batch("LSETIF k 1 \"a\"")).is_err());
        assert!(guarded_steps(&batch("LREMIF k x \"a\"")).is_err());
    }

    #[test]
    fn a_guarded_batch_sets_every_item_before_it_removes_one() {
        let steps = vec![
            GuardedStep::Select(5),
            GuardedStep::RemoveIf {
                key: "k".into(),
                index: 0,
                expected: "a".into(),
            },
            GuardedStep::SetIf {
                key: "k".into(),
                index: 2,
                expected: "c".into(),
                value: "C".into(),
            },
        ];
        let mut marks = 0;
        let (queued, counted) = plan_exec(&steps, || {
            marks += 1;
            format!("mark{marks}")
        });
        assert_eq!(
            queued,
            vec![
                words("LSET k 0 mark1"),
                words("LSET k 2 C"),
                words("LREM k 1 mark1"),
            ]
        );
        assert_eq!(counted, vec![None, Some((2, "LREM")), Some((1, "LSET"))]);
    }

    /// Makes `key` a list of `values` in DB 5. No values removes the key.
    async fn write_list(session: &RedisSession, key: &str, values: &[&str]) {
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        let _: RedisValue = cmd("DEL").arg(key).query_async(&mut *conn).await.unwrap();
        if !values.is_empty() {
            let mut push = cmd("RPUSH");
            push.arg(key);
            for value in values {
                push.arg(*value);
            }
            let _: RedisValue = push.query_async(&mut *conn).await.unwrap();
        }
    }

    /// The items of the list `key` in DB 5, in order.
    async fn list_items(session: &RedisSession, key: &str) -> Vec<String> {
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        let value: RedisValue = cmd("LRANGE")
            .arg(key)
            .arg(0)
            .arg(-1)
            .query_async(&mut *conn)
            .await
            .unwrap();
        redis_items(&value)
            .into_iter()
            .map(|item| text_of(&item))
            .collect()
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_list_edit_and_delete_land_when_their_items_still_hold_the_values_shown() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:list-guard";
        write_list(&session, key, &["a", "b", "c", "d"]).await;

        let edit = redis_edit::list_update_command(key, "1", "b", "B").unwrap();
        let remove = redis_edit::list_delete_command(key, "2", "c").unwrap();
        let counts = session
            .transaction(&[redis_edit::statement(5, &[edit, remove])])
            .await
            .unwrap();
        assert_eq!(counts, vec![0, 1, 1]);
        assert_eq!(list_items(&session, key).await, ["a", "B", "d"]);

        // The console runs the same guarded delete, and reports the item it removed.
        let again = redis_edit::list_delete_command(key, "2", "d").unwrap();
        let output = session
            .run_query(&redis_edit::statement(5, &[again]))
            .await
            .unwrap();
        assert_eq!(output.affected, 1);
        assert_eq!(list_items(&session, key).await, ["a", "B"]);
        write_list(&session, key, &[]).await;
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_list_write_is_refused_when_the_item_no_longer_holds_the_value_shown() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:list-stale";
        write_list(&session, key, &["a", "b", "", "d"]).await;

        // The grid read "x" for item 1, but the list holds "b".
        let stale = redis_edit::list_update_command(key, "1", "x", "X").unwrap();
        assert_eq!(
            session
                .transaction(&[redis_edit::statement(5, &[stale])])
                .await
                .unwrap_err(),
            ROW_CHANGED
        );
        // An item past the end holds nothing, so a guard on it is refused too.
        let past_end = redis_edit::list_delete_command(key, "9", "d").unwrap();
        assert_eq!(
            session
                .transaction(&[redis_edit::statement(5, &[past_end])])
                .await
                .unwrap_err(),
            ROW_CHANGED
        );
        assert_eq!(list_items(&session, key).await, ["a", "b", "", "d"]);

        // An empty item is guarded like any other: the value it holds is the empty text.
        let empty = redis_edit::list_delete_command(key, "2", "").unwrap();
        assert_eq!(
            session
                .transaction(&[redis_edit::statement(5, &[empty])])
                .await
                .unwrap(),
            vec![0, 1]
        );
        assert_eq!(list_items(&session, key).await, ["a", "b", "d"]);
        write_list(&session, key, &[]).await;
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_list_write_is_refused_when_the_list_changes_before_exec() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:list-race";
        write_list(&session, key, &["a", "b", "c"]).await;
        let edit = redis_edit::list_update_command(key, "1", "b", "B").unwrap();
        let remove = redis_edit::list_delete_command(key, "2", "c").unwrap();
        let commands =
            prepare_transaction_commands(&[redis_edit::statement(5, &[edit, remove])]).unwrap();

        // Another client sets item 0 after the guards are read and before EXEC. Item 0
        // is not guarded, but WATCH covers the whole list, so the batch is refused.
        let outcome = session
            .run_guarded(&commands, |client| async move {
                let mut other = client.get_multiplexed_async_connection().await.unwrap();
                select_on(&mut other, 5).await.unwrap();
                let _: RedisValue = cmd("LSET")
                    .arg(key)
                    .arg(0)
                    .arg("z")
                    .query_async(&mut other)
                    .await
                    .unwrap();
            })
            .await;
        assert_eq!(outcome.unwrap_err(), ROW_CHANGED);
        assert_eq!(list_items(&session, key).await, ["z", "b", "c"]);
        write_list(&session, key, &[]).await;
    }

    /// The `(name, value)` pairs a test expects a stream entry to hold.
    fn field_pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn a_stream_batch_guards_each_delete_and_adds_its_entries() {
        let batch =
            prepare_transaction_commands(&["SELECT 5\nXDELIF s 1-0 a 1\nXADD s * b 2".to_string()])
                .unwrap();
        assert_eq!(
            guarded_steps(&batch).unwrap(),
            vec![
                GuardedStep::Select(5),
                GuardedStep::DeleteEntryIf {
                    key: "s".into(),
                    id: "1-0".into(),
                    fields: field_pairs(&[("a", "1")]),
                },
                GuardedStep::AddEntry {
                    key: "s".into(),
                    id: "*".into(),
                    fields: field_pairs(&[("b", "2")]),
                },
            ]
        );
        // A stream and a list cannot share a batch, an entry is deleted once, a delete
        // names its fields and a whole ID, and one batch edits one key.
        for bad in [
            "XDELIF s 1-0 a 1\nLSETIF s 0 \"a\" \"b\"",
            "XDELIF s 1-0 a 1\nXDELIF s 1-0 a 1",
            "XDELIF s 1-0 a",
            "XDELIF s soon a 1",
            "XADD s not-an-id b 2",
            "XADD s * b",
            "XDELIF s 1-0 a 1\nXADD other * b 2",
        ] {
            let refused = prepare_transaction_commands(&[bad.to_string()])
                .map_or(true, |batch| guarded_steps(&batch).is_err());
            assert!(refused, "{bad}");
        }
        // A plain delete is not in the grid's allow-list, so only a guarded one removes an entry.
        assert!(prepare_transaction_commands(&["XDEL s 1-0".to_string()]).is_err());
    }

    #[test]
    fn a_stream_entry_shows_an_object_unless_a_field_name_repeats() {
        let entry = |items: &[&str]| {
            RedisValue::Array(
                items
                    .iter()
                    .map(|text| RedisValue::BulkString(text.as_bytes().to_vec()))
                    .collect(),
            )
        };
        assert_eq!(
            stream_fields_json(&entry(&["a", "1", "b", "2"])),
            serde_json::json!({"a": "1", "b": "2"})
        );
        assert_eq!(
            stream_fields_json(&entry(&["a", "1", "a", "2"])),
            serde_json::json!(["a", "1", "a", "2"])
        );
        assert_eq!(stream_fields_json(&entry(&["a"])), serde_json::json!(["a"]));
    }

    #[test]
    fn a_stream_reply_counts_its_delete_and_its_add() {
        assert_eq!(changed_rows("XDEL", &RedisValue::Int(1)), 1);
        assert_eq!(changed_rows("XDEL", &RedisValue::Int(0)), 0);
        assert_eq!(
            changed_rows("XADD", &RedisValue::BulkString(b"1-0".to_vec())),
            1
        );
    }

    /// Makes `key` a stream in DB 5 with one entry per item of `entries`, each a flat
    /// list of names and values. No entries removes the key.
    async fn write_stream(session: &RedisSession, key: &str, entries: &[&[&str]]) {
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        let _: RedisValue = cmd("DEL").arg(key).query_async(&mut *conn).await.unwrap();
        for fields in entries {
            let mut add = cmd("XADD");
            add.arg(key).arg("*");
            for part in fields.iter() {
                add.arg(*part);
            }
            let _: RedisValue = add.query_async(&mut *conn).await.unwrap();
        }
    }

    /// The entries of the stream `key` in DB 5, in order, each with its ID and fields.
    async fn stream_entries(
        session: &RedisSession,
        key: &str,
    ) -> Vec<(String, Vec<(String, String)>)> {
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        let value: RedisValue = cmd("XRANGE")
            .arg(key)
            .arg("-")
            .arg("+")
            .query_async(&mut *conn)
            .await
            .unwrap();
        redis_items(&value)
            .iter()
            .map(|entry| {
                let RedisValue::Array(parts) = entry else {
                    panic!("an entry is an ID and its fields");
                };
                let fields = redis_pairs(&parts[1])
                    .into_iter()
                    .map(|(name, value)| (name, text_of(&value)))
                    .collect();
                (text_of(&parts[0]), fields)
            })
            .collect()
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_restore_puts_back_a_hash_field_and_a_set_member_without_overwriting() {
        let (session, _serial) = live_session().await;
        let hash = "flashdb:test:restore-hash";
        let set = "flashdb:test:restore-set";
        // The grid deletes the field and the member, and each key goes with its last item.
        session
            .run_query(&format!(
                "SELECT 5\nDEL {hash} {set}\nHSET {hash} city Hanoi\nPEXPIRE {hash} 60000\nSADD {set} ann\nHDEL {hash} city\nSREM {set} ann"
            ))
            .await
            .unwrap();
        let field = serde_json::json!({"field": "city", "value": "Hanoi"});
        let member = serde_json::json!({"member": "ann"});
        let hash_restore =
            redis_edit::restore_commands(hash, "field", field.as_object().unwrap(), Some(60000))
                .unwrap()
                .unwrap();
        let set_restore =
            redis_edit::restore_commands(set, "member", member.as_object().unwrap(), Some(-1))
                .unwrap()
                .unwrap();
        session
            .run_query(&redis_edit::statement(5, &hash_restore))
            .await
            .unwrap();
        session
            .run_query(&redis_edit::statement(5, &set_restore))
            .await
            .unwrap();
        {
            let mut conn = session.conn.lock().await;
            let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
            let city: String = cmd("HGET")
                .arg(hash)
                .arg("city")
                .query_async(&mut *conn)
                .await
                .unwrap();
            assert_eq!(city, "Hanoi");
            let ttl: i64 = cmd("PTTL").arg(hash).query_async(&mut *conn).await.unwrap();
            assert!(
                ttl > 0 && ttl <= 60000,
                "the key's expiry comes back: {ttl}"
            );
            let is_member: i64 = cmd("SISMEMBER")
                .arg(set)
                .arg("ann")
                .query_async(&mut *conn)
                .await
                .unwrap();
            assert_eq!(is_member, 1);
        }
        // Since then the field changed and the expiry grew: a second restore changes neither.
        session
            .run_query(&format!(
                "SELECT 5\nHSET {hash} city Oslo\nPEXPIRE {hash} 120000"
            ))
            .await
            .unwrap();
        session
            .run_query(&redis_edit::statement(5, &hash_restore))
            .await
            .unwrap();
        session
            .run_query(&redis_edit::statement(5, &set_restore))
            .await
            .unwrap();
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        let city: String = cmd("HGET")
            .arg(hash)
            .arg("city")
            .query_async(&mut *conn)
            .await
            .unwrap();
        assert_eq!(city, "Oslo");
        let ttl: i64 = cmd("PTTL").arg(hash).query_async(&mut *conn).await.unwrap();
        assert!(ttl > 60000, "an expiry that is already set stays: {ttl}");
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_restored_string_keeps_its_expiry_and_never_overwrites() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:restore-string";
        session
            .run_query(&format!("SELECT 5\nDEL {key}"))
            .await
            .unwrap();
        let row = serde_json::json!({"key": key, "value": "first"});
        let restore =
            redis_edit::restore_commands(key, "key", row.as_object().unwrap(), Some(60000))
                .unwrap()
                .unwrap();
        session
            .run_query(&redis_edit::statement(5, &restore))
            .await
            .unwrap();
        {
            let mut conn = session.conn.lock().await;
            let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
            let value: String = cmd("GET").arg(key).query_async(&mut *conn).await.unwrap();
            assert_eq!(value, "first");
            let ttl: i64 = cmd("PTTL").arg(key).query_async(&mut *conn).await.unwrap();
            assert!(ttl > 0 && ttl <= 60000, "the expiry comes back: {ttl}");
        }
        // A value written since then stays, with no expiry, so the restore adds none.
        session
            .run_query(&format!("SELECT 5\nSET {key} second"))
            .await
            .unwrap();
        session
            .run_query(&redis_edit::statement(5, &restore))
            .await
            .unwrap();
        let mut conn = session.conn.lock().await;
        let _: RedisValue = cmd("SELECT").arg(5).query_async(&mut *conn).await.unwrap();
        let value: String = cmd("GET").arg(key).query_async(&mut *conn).await.unwrap();
        assert_eq!(value, "second");
        let ttl: i64 = cmd("PTTL").arg(key).query_async(&mut *conn).await.unwrap();
        assert_eq!(ttl, -1);
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn the_server_overview_reads_the_server_and_its_databases() {
        let (session, _serial) = live_session().await;
        session
            .run_query("SELECT 5\nSET flashdb:test:overview 1 EX 600")
            .await
            .unwrap();
        let overview = session.server_overview().await.unwrap();
        assert!(!overview.version.is_empty());
        assert_eq!(overview.mode, "standalone");
        assert!(
            overview
                .databases
                .iter()
                .any(|db| db.name == "db5" && db.keys >= 1 && db.expires >= 1),
            "db5 shows its key: {:?}",
            overview.databases
        );
        assert!(overview.channels.len() as u64 <= overview.channel_total);
        assert!(overview.slowlog.len() <= 20);
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_stream_entry_is_replaced_only_while_it_holds_the_fields_shown() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:stream-edit";
        write_stream(&session, key, &[&["a", "1", "b", "2"], &["c", "3"]]).await;
        let (first_id, _) = stream_entries(&session, key).await[0].clone();

        // The grid shows the first entry's fields; the edit deletes it and adds the new fields.
        let edit = redis_edit::stream_update_commands(
            key,
            &first_id,
            &serde_json::json!({"a": "1", "b": "2"}),
            &serde_json::json!({"a": "9"}),
        )
        .unwrap();
        let counts = session
            .transaction(&[redis_edit::statement(5, &edit)])
            .await
            .unwrap();
        assert_eq!(counts, vec![0, 1, 1]);
        let after = stream_entries(&session, key).await;
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].1, field_pairs(&[("c", "3")]));
        assert_eq!(after[1].1, field_pairs(&[("a", "9")]));
        assert!(after.iter().all(|(id, _)| *id != first_id));

        // An entry that no longer holds the fields the grid showed is refused, and nothing is added.
        let stale = redis_edit::stream_update_commands(
            key,
            &after[0].0,
            &serde_json::json!({"c": "x"}),
            &serde_json::json!({"c": "y"}),
        )
        .unwrap();
        assert_eq!(
            session
                .transaction(&[redis_edit::statement(5, &stale)])
                .await
                .unwrap_err(),
            ROW_CHANGED
        );
        assert_eq!(stream_entries(&session, key).await, after);

        // A new entry takes a new ID from the server, and the console deletes an entry
        // that holds the fields it names.
        let add = redis_edit::stream_add_command(key, "", &serde_json::json!({"z": "26"})).unwrap();
        assert_eq!(
            session
                .transaction(&[redis_edit::statement(5, &[add])])
                .await
                .unwrap(),
            vec![0, 1]
        );
        let last = stream_entries(&session, key).await.pop().unwrap();
        assert_eq!(last.1, field_pairs(&[("z", "26")]));
        let delete =
            redis_edit::stream_delete_command(key, &last.0, &serde_json::json!({"z": "26"}))
                .unwrap();
        let output = session
            .run_query(&redis_edit::statement(5, &[delete]))
            .await
            .unwrap();
        assert_eq!(output.affected, 1);
        assert_eq!(stream_entries(&session, key).await.len(), 2);
        write_stream(&session, key, &[]).await;
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_stream_write_is_refused_when_its_entry_goes_before_exec() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:stream-race";
        write_stream(&session, key, &[&["c", "3"]]).await;
        let (id, _) = stream_entries(&session, key).await[0].clone();
        let edit = redis_edit::stream_update_commands(
            key,
            &id,
            &serde_json::json!({"c": "3"}),
            &serde_json::json!({"c": "4"}),
        )
        .unwrap();
        let commands = prepare_transaction_commands(&[redis_edit::statement(5, &edit)]).unwrap();

        // Another client deletes the entry after the guard is read and before EXEC.
        let outcome = session
            .run_guarded(&commands, |client| async move {
                let mut other = client.get_multiplexed_async_connection().await.unwrap();
                select_on(&mut other, 5).await.unwrap();
                let _: RedisValue = cmd("XDEL")
                    .arg(key)
                    .arg(id.as_str())
                    .query_async(&mut other)
                    .await
                    .unwrap();
            })
            .await;
        assert_eq!(outcome.unwrap_err(), ROW_CHANGED);
        assert!(stream_entries(&session, key).await.is_empty());
        write_stream(&session, key, &[]).await;
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn the_grid_shows_a_stream_entry_as_an_object_unless_a_name_repeats() {
        let (session, _serial) = live_session().await;
        let key = "flashdb:test:stream-shape";
        write_stream(
            &session,
            key,
            &[&["a", "1", "b", "2"], &["a", "1", "a", "2"]],
        )
        .await;
        let output = session
            .preview("5", key, 10, 0, None, "ASC", None, None, None)
            .await
            .unwrap();
        assert_eq!(output.rows.len(), 2);
        assert_eq!(
            output.rows[0]["fields"],
            serde_json::json!({"a": "1", "b": "2"})
        );
        assert_eq!(
            output.rows[1]["fields"],
            serde_json::json!(["a", "1", "a", "2"])
        );
        write_stream(&session, key, &[]).await;
    }

    /// The server named by `FLASHDB_TEST_REDIS` (and `FLASHDB_TEST_REDIS_PORT`,
    /// when it is not 6379), without a password. The tests write only keys named
    /// `flashdb:test:*`, in databases 5 and 6, and remove them. The live tests
    /// share one server and some of its keys, so each holds this lock for its
    /// whole run and they run one at a time.
    async fn live_session() -> (RedisSession, tokio::sync::MutexGuard<'static, ()>) {
        static SERIAL: std::sync::OnceLock<AsyncMutex<()>> = std::sync::OnceLock::new();
        let serial = SERIAL.get_or_init(|| AsyncMutex::new(())).lock().await;
        let config = ConnectionConfig {
            driver: crate::core::model::driver::Driver::Redis,
            host: std::env::var("FLASHDB_TEST_REDIS").expect("FLASHDB_TEST_REDIS"),
            port: std::env::var("FLASHDB_TEST_REDIS_PORT")
                .ok()
                .and_then(|port| port.parse().ok())
                .unwrap_or(6379),
            database: "5".to_string(),
            ..ConnectionConfig::default()
        };
        (RedisSession::open(&config).await.expect("connects"), serial)
    }

    /// Pages through `key` 1000 at a time and returns the column values read,
    /// failing if a page repeats one.
    async fn every_page(session: &RedisSession, key: &str, column: &str) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut offset = 0;
        loop {
            let page = session
                .preview("db5", key, 1000, offset, None, "asc", None, None, None)
                .await
                .expect("preview");
            if page.rows.is_empty() {
                break;
            }
            for row in &page.rows {
                let text = row[column].as_str().expect("text").to_string();
                assert!(seen.insert(text.clone()), "{text} came back twice");
            }
            offset += 1000;
        }
        seen.into_iter().collect()
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_big_set_and_hash_page_through_every_entry_once() {
        let (session, _serial) = live_session().await;
        let members: Vec<String> = (0..6000).map(|n| format!("m{n:05}")).collect();
        let pairs: Vec<String> = (0..6000).map(|n| format!("f{n:05} v{n:05}")).collect();
        session
            .run_query(&format!(
                "DEL flashdb:test:set flashdb:test:hash\nSADD flashdb:test:set {}\nHSET flashdb:test:hash {}",
                members.join(" "),
                pairs.join(" ")
            ))
            .await
            .expect("seeded");

        let set = every_page(&session, "flashdb:test:set", "member").await;
        assert_eq!(set.len(), 6000);
        let fields = every_page(&session, "flashdb:test:hash", "field").await;
        assert_eq!(fields.len(), 6000);

        let page = session
            .preview(
                "db5",
                "flashdb:test:hash",
                3,
                5998,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        for row in &page.rows {
            let field = row["field"].as_str().expect("field");
            assert_eq!(
                row["value"].as_str(),
                Some(format!("v{}", &field[1..]).as_str())
            );
        }
        session
            .run_query("DEL flashdb:test:set flashdb:test:hash")
            .await
            .expect("cleaned");
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_small_set_is_listed_in_name_order() {
        let (session, _serial) = live_session().await;
        session
            .run_query("DEL flashdb:test:small\nSADD flashdb:test:small c a b")
            .await
            .expect("seeded");
        let members = every_page(&session, "flashdb:test:small", "member").await;
        assert_eq!(members, ["a", "b", "c"]);
        session
            .run_query("DEL flashdb:test:small")
            .await
            .expect("cleaned");
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn a_grid_write_lands_in_the_database_its_table_names() {
        let (session, _serial) = live_session().await;
        session
            .run_query("SELECT 6\nDEL flashdb:test:edit\nHSET flashdb:test:edit field old")
            .await
            .expect("seeded in database 6");

        // The session's own database is 5, so the write must select 6 itself.
        let set = redis_edit::update_command("flashdb:test:edit", "field", "field", "value", "new")
            .expect("update");
        let counts = session
            .transaction(&[redis_edit::statement(6, &[set])])
            .await
            .expect("applied");
        assert_eq!(
            counts,
            vec![0, 1],
            "SELECT changes nothing; the HSET changes one field"
        );
        let six = session
            .preview(
                "db6",
                "flashdb:test:edit",
                10,
                0,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        assert_eq!(six.rows[0]["value"], Value::String("new".to_string()));
        let five = session
            .preview(
                "db5",
                "flashdb:test:edit",
                10,
                0,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        assert!(five.rows.is_empty(), "the write reached database 5");

        let remove = redis_edit::delete_command(
            "flashdb:test:edit",
            "field",
            "field",
            &["key", "field", "value"],
        )
        .expect("delete");
        let counts = session
            .transaction(&[redis_edit::statement(6, &[remove])])
            .await
            .expect("deleted");
        assert_eq!(counts, vec![0, 1], "HDEL removes the one field");
        let gone = session
            .preview(
                "db6",
                "flashdb:test:edit",
                10,
                0,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        assert!(gone.rows.is_empty());
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn each_grid_write_is_accepted_by_the_server() {
        let (session, _serial) = live_session().await;
        session
            .run_query(
                "DEL flashdb:test:ttl flashdb:test:zset flashdb:test:set flashdb:test:list flashdb:test:hash\n\
                 SET flashdb:test:ttl old EX 1000\nZADD flashdb:test:zset 1 a\nSADD flashdb:test:set x y",
            )
            .await
            .expect("seeded");

        // A string edit keeps the key's expiry.
        let edit = redis_edit::update_command(
            "flashdb:test:ttl",
            "key",
            "flashdb:test:ttl",
            "value",
            "new",
        )
        .expect("string edit");
        session
            .transaction(&[redis_edit::statement(5, &[edit])])
            .await
            .expect("string edit applied");
        let ttl = session
            .run_query("TTL flashdb:test:ttl")
            .await
            .expect("ttl");
        assert!(
            ttl.rows[0]["result"]
                .as_i64()
                .is_some_and(|seconds| seconds > 0),
            "the edit dropped the expiry"
        );

        // A score edit moves the member to its new score.
        let score = redis_edit::update_command("flashdb:test:zset", "member", "a", "score", "2.5")
            .expect("score edit");
        session
            .transaction(&[redis_edit::statement(5, &[score])])
            .await
            .expect("score edit applied");
        let zset = session
            .preview(
                "db5",
                "flashdb:test:zset",
                10,
                0,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        assert_eq!(zset.rows[0]["score"].as_f64(), Some(2.5));

        // Rows added to each kind of key, built the way the add-row form builds them.
        let columns = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<String>>()
        };
        let values = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(name, text)| (name.to_string(), text.to_string()))
                .collect::<std::collections::HashMap<String, String>>()
        };
        let added = [
            redis_edit::insert_command(
                "flashdb:test:hash",
                &columns(&["field", "value"]),
                &values(&[("field", "f1"), ("value", "v1")]),
            )
            .expect("hash row"),
            redis_edit::insert_command(
                "flashdb:test:list",
                &columns(&["index", "value"]),
                &values(&[("value", "item")]),
            )
            .expect("list row"),
            redis_edit::insert_command(
                "flashdb:test:set",
                &columns(&["member"]),
                &values(&[("member", "z")]),
            )
            .expect("set row"),
            redis_edit::insert_command(
                "flashdb:test:zset",
                &columns(&["member", "score"]),
                &values(&[("member", "b"), ("score", "3")]),
            )
            .expect("sorted set row"),
        ];
        let counts = session
            .transaction(&[redis_edit::statement(5, &added)])
            .await
            .expect("rows added");
        assert_eq!(counts, vec![0, 1, 1, 1, 1]);

        // Rows removed from a set and from a sorted set.
        let removed = [
            redis_edit::delete_command("flashdb:test:set", "member", "x", &["key", "member"])
                .expect("set row removed"),
            redis_edit::delete_command(
                "flashdb:test:zset",
                "member",
                "a",
                &["key", "member", "score"],
            )
            .expect("sorted set row removed"),
        ];
        let counts = session
            .transaction(&[redis_edit::statement(5, &removed)])
            .await
            .expect("rows removed");
        assert_eq!(counts, vec![0, 1, 1]);

        assert_eq!(
            every_page(&session, "flashdb:test:set", "member").await,
            ["y", "z"]
        );
        assert_eq!(
            every_page(&session, "flashdb:test:zset", "member").await,
            ["b"]
        );
        let hash = session
            .preview(
                "db5",
                "flashdb:test:hash",
                10,
                0,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        assert_eq!(hash.rows[0]["value"], Value::String("v1".to_string()));
        let list = session
            .preview(
                "db5",
                "flashdb:test:list",
                10,
                0,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview");
        assert_eq!(list.rows[0]["value"], Value::String("item".to_string()));

        // A page past the end is empty but still names the columns.
        let past = session
            .preview(
                "db5",
                "flashdb:test:hash",
                10,
                50,
                None,
                "asc",
                None,
                None,
                None,
            )
            .await
            .expect("preview past the end");
        assert!(past.rows.is_empty());
        let names: Vec<&str> = past
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        assert_eq!(names, ["key", "field", "value"]);

        session
            .run_query("DEL flashdb:test:ttl flashdb:test:zset flashdb:test:set flashdb:test:list flashdb:test:hash")
            .await
            .expect("cleaned");
    }

    #[tokio::test]
    #[ignore = "needs a Redis server"]
    async fn each_key_type_names_its_rows_by_one_column() {
        let (session, _serial) = live_session().await;
        session
            .run_query(
                "DEL flashdb:test:s flashdb:test:h flashdb:test:l flashdb:test:set flashdb:test:z flashdb:test:x\n\
                 SET flashdb:test:s value\nHSET flashdb:test:h f v\nRPUSH flashdb:test:l item\n\
                 SADD flashdb:test:set m\nZADD flashdb:test:z 1 m\nXADD flashdb:test:x * a 1",
            )
            .await
            .expect("seeded");
        let names = |key: &str| {
            let key = key.to_string();
            let session = &session;
            async move {
                session
                    .primary_keys("db5", &key)
                    .await
                    .expect("primary keys")
                    .first()
                    .map(|row| row["column_name"].as_str().unwrap_or_default().to_string())
            }
        };
        assert_eq!(names("flashdb:test:s").await.as_deref(), Some("key"));
        assert_eq!(names("flashdb:test:h").await.as_deref(), Some("field"));
        // A list item is named by its index, so the grid can write it by position.
        assert_eq!(names("flashdb:test:l").await.as_deref(), Some("index"));
        assert_eq!(names("flashdb:test:set").await.as_deref(), Some("member"));
        assert_eq!(names("flashdb:test:z").await.as_deref(), Some("member"));
        assert_eq!(names("flashdb:test:x").await.as_deref(), Some("id"));
        session
            .run_query("DEL flashdb:test:s flashdb:test:h flashdb:test:l flashdb:test:set flashdb:test:z flashdb:test:x")
            .await
            .expect("cleaned");
    }
}
