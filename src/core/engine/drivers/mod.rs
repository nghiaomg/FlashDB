//! One live session per connection, whatever the engine: opening it, keeping it
//! read-only and the calls only MongoDB and Redis answer.

mod clickhouse;
mod dry_run;
mod duck;
mod mysql;
mod plan;
mod postgres;
mod run;
mod schema;
mod sqlite;
mod stop;

#[cfg(test)]
pub use plan::EXPLAIN_ONE;
#[cfg(test)]
pub use run::RUNS_ONCE;
pub use run::first_rows;

use self::clickhouse::{ClickHouseSession, open_clickhouse};
use self::duck::{open_duckdb, open_duckdb_for_reading};
use self::mysql::open_mysql;
use self::postgres::{open_postgres, postgres_error};
use self::sqlite::{open_sqlite, open_sqlite_for_reading};
use self::stop::{Canceller, Turn};
use crate::core::engine::mongo::{MongoSession, split_json_statements};
use crate::core::engine::redis_driver::{RedisSession, split_redis_commands, tokenize};
use crate::core::engine::ssh_tunnel::{self, SshTunnel};
use crate::core::engine::types::{SshTunnelSettings, TlsSettings};
use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
use crate::core::security::read_only;
use crate::core::storage::vault;
use mysql_async::prelude::Queryable;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Mutex as AsyncMutex;

pub const OPEN_TRANSACTION: &str = "Commit or roll back the open transaction first";

/// All driver errors cross IPC; strip URI userinfo/passwords before returning.
pub(crate) fn driver_error<E: std::fmt::Display + 'static>(error: E) -> String {
    let text = match (&error as &dyn std::any::Any).downcast_ref::<tokio_postgres::Error>() {
        Some(error) => postgres_error(error),
        None => error.to_string(),
    };
    crate::core::security::redact::redact_credentials(&text)
}

enum ConnKind {
    Postgres(tokio_postgres::Client),
    MySql(Arc<AsyncMutex<mysql_async::Conn>>),
    DuckDb(Arc<StdMutex<duckdb::Connection>>),
    Sqlite(Arc<StdMutex<rusqlite::Connection>>),
    ClickHouse(Arc<ClickHouseSession>),
    Mongo(MongoSession),
    Redis(RedisSession),
}

/// A live database connection plus the optional bastion forwarder that keeps it reachable.
pub struct Conn {
    inner: ConnKind,
    read_only: bool,
    /// Whether the script runs left a transaction open.
    in_transaction: AtomicBool,
    /// Keeps the statements of a PostgreSQL or MySQL session, which every tab
    /// shares, out of one another's transactions and stops.
    turn: Arc<AsyncMutex<()>>,
    canceller: Canceller,
    tunnel: Option<Arc<SshTunnel>>,
}

impl Conn {
    fn new(inner: ConnKind, canceller: Canceller, tunnel: Option<Arc<SshTunnel>>) -> Conn {
        Conn {
            inner,
            read_only: false,
            in_transaction: AtomicBool::new(false),
            turn: Arc::new(AsyncMutex::new(())),
            canceller,
            tunnel,
        }
    }

    pub fn driver(&self) -> Driver {
        match &self.inner {
            ConnKind::Postgres(_) => Driver::Postgres,
            ConnKind::MySql(_) => Driver::MySql,
            ConnKind::DuckDb(_) => Driver::DuckDb,
            ConnKind::Sqlite(_) => Driver::Sqlite,
            ConnKind::ClickHouse(_) => Driver::ClickHouse,
            ConnKind::Mongo(_) => Driver::MongoDb,
            ConnKind::Redis(_) => Driver::Redis,
        }
    }

    pub async fn open(config: &ConnectionConfig) -> Result<Conn, String> {
        Self::connect(config, false).await
    }

    /// A read-only session for a reader other than the user, such as an MCP
    /// app: see also [`open_duckdb_for_reading`].
    pub async fn open_for_reading(config: &ConnectionConfig) -> Result<Conn, String> {
        let mut conn = Self::connect(config, true).await?;
        conn.make_read_only().await?;
        Ok(conn)
    }

    async fn connect(config: &ConnectionConfig, reading: bool) -> Result<Conn, String> {
        let mut config = config.clone().normalized();
        if [
            &config.password,
            &config.ssh_password,
            &config.ssh_passphrase,
        ]
        .iter()
        .any(|secret| *secret == vault::MARK)
        {
            return Err("The password could not be read from the system keychain".to_string());
        }
        let tls = TlsSettings::from_config(&config);
        tls.validate()?;
        if tls.requests_tls() && !config.ssl.as_ref().map(|s| s.is_enabled()).unwrap_or(false) {
            config.ssl = Some(SslSetting::Mode(tls.mode.clone()));
        }
        let mut tunnel = None;
        if config.ssh_enabled {
            let settings = SshTunnelSettings::from_config(&config);
            let forward = ssh_tunnel::start_tunnel(&settings, &config.host, config.port).await?;
            config.host = "127.0.0.1".to_string();
            config.port = forward.local_addr.port();
            tunnel = Some(Arc::new(forward));
        }
        let (inner, canceller) = match config.driver {
            Driver::Postgres => open_postgres(&config).await?,
            Driver::MySql => open_mysql(&config).await?,
            Driver::DuckDb if reading => open_duckdb_for_reading(&config)?,
            Driver::DuckDb => open_duckdb(&config)?,
            Driver::Sqlite if reading => open_sqlite_for_reading(&config)?,
            Driver::Sqlite => open_sqlite(&config)?,
            Driver::ClickHouse => (open_clickhouse(&config).await?, Canceller::None),
            Driver::MongoDb => (
                ConnKind::Mongo(MongoSession::open(&config).await?),
                Canceller::None,
            ),
            Driver::Redis => (
                ConnKind::Redis(RedisSession::open(&config).await?),
                Canceller::None,
            ),
        };
        Ok(Conn::new(inner, canceller, tunnel))
    }

    pub fn in_transaction(&self) -> bool {
        self.in_transaction.load(Ordering::Relaxed)
    }

    /// A batch of its own would commit the transaction the user has open.
    fn require_no_transaction(&self) -> Result<(), String> {
        match self.in_transaction() {
            true => Err(OPEN_TRANSACTION.to_string()),
            false => Ok(()),
        }
    }

    /// Refuses writes from here on, and tells the database to where it can.
    /// Whether the server still answers this session. A session that a
    /// statement is using answers for itself, so it is not asked: its own
    /// errors show anyway. DuckDB is a file on this machine and is not asked.
    pub async fn probe(&self) -> Result<(), String> {
        if matches!(self.inner, ConnKind::DuckDb(_) | ConnKind::Sqlite(_)) {
            return Ok(());
        }
        let Ok(_turn) = self.turn.clone().try_lock_owned() else {
            return Ok(());
        };
        let check = async {
            match &self.inner {
                ConnKind::Postgres(client) => client
                    .simple_query("SELECT 1")
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string()),
                ConnKind::MySql(client) => client
                    .lock()
                    .await
                    .query_drop("SELECT 1")
                    .await
                    .map_err(|error| error.to_string()),
                _ => self.server_version().await.map(|_| ()),
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(8), check)
            .await
            .unwrap_or_else(|_| Err("The server did not answer".to_string()))
    }

    pub async fn make_read_only(&mut self) -> Result<(), String> {
        match &self.inner {
            ConnKind::Postgres(client) => client
                .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
                .await
                .map_err(driver_error)?,
            ConnKind::MySql(client) => client
                .lock()
                .await
                .query_drop("SET SESSION TRANSACTION READ ONLY")
                .await
                .map_err(driver_error)?,
            ConnKind::Sqlite(conn) => {
                // The database itself refuses writes from here on, whatever the script.
                conn.lock()
                    .map_err(|e| driver_error(e.to_string()))?
                    .execute_batch("PRAGMA query_only = ON")
                    .map_err(driver_error)?;
            }
            ConnKind::ClickHouse(session) => session.make_read_only(),
            ConnKind::DuckDb(_) | ConnKind::Mongo(_) | ConnKind::Redis(_) => {}
        }
        self.read_only = true;
        Ok(())
    }

    /// Stops a script that writes before it reaches a read-only connection.
    fn guard(&self, script: &str) -> Result<(), String> {
        if !self.read_only || self.only_reads(script) {
            Ok(())
        } else {
            Err(read_only::REFUSED.to_string())
        }
    }

    fn only_reads(&self, script: &str) -> bool {
        match self.driver() {
            Driver::MongoDb => split_json_statements(script).iter().all(|statement| {
                serde_json::from_str(statement).is_ok_and(|value| read_only::mongo_allowed(&value))
            }),
            Driver::Redis => split_redis_commands(script)
                .iter()
                .all(|command| read_only::redis_allowed(&tokenize(command))),
            driver => read_only::sql_allowed(driver, script),
        }
    }

    pub async fn server_version(&self) -> Result<Option<String>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return Ok(Some(session.server_version().await?)),
            ConnKind::Redis(session) => return Ok(Some(session.server_version().await?)),
            _ => {}
        }
        let version = match self.driver() {
            Driver::Sqlite => "SELECT sqlite_version() AS version",
            _ => "SELECT version() AS version",
        };
        let out = self.run_query(version).await?;
        Ok(out
            .rows
            .first()
            .and_then(|row| row.values().next())
            .and_then(|value| match value {
                Value::String(text) => Some(text.clone()),
                other => Some(other.to_string()),
            }))
    }

    /// A raw command on a MongoDB connection; see `MongoSession::command`.
    pub async fn mongo_command(
        &self,
        database: &str,
        command: Value,
    ) -> Result<Vec<Value>, String> {
        if self.read_only && !read_only::mongo_allowed(&command) {
            return Err(read_only::REFUSED.to_string());
        }
        match &self.inner {
            ConnKind::Mongo(session) => session.command(database, command).await,
            _ => Err("This needs a MongoDB connection".to_string()),
        }
    }

    /// The objects of a MongoDB database or a Redis database, for a backup.
    pub async fn dump(&self, database: &str) -> Result<Vec<Value>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => session.dump(database).await,
            ConnKind::Redis(session) => session.dump().await,
            _ => Err("This needs a MongoDB or Redis connection".to_string()),
        }
    }

    /// Writes dumped objects back: (written, already there).
    pub async fn restore_dump(
        &self,
        database: &str,
        objects: &[Value],
        overwrite: bool,
    ) -> Result<(u64, u64), String> {
        if self.read_only {
            return Err(read_only::REFUSED.to_string());
        }
        match &self.inner {
            ConnKind::Mongo(session) => session.restore(database, objects, overwrite).await,
            ConnKind::Redis(session) => session.restore(objects, overwrite).await,
            _ => Err("This needs a MongoDB or Redis connection".to_string()),
        }
    }
}
