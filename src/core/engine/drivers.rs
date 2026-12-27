use crate::core::engine::mongo::{MongoSession, split_json_statements};
use crate::core::engine::redis_driver::{RedisSession, split_redis_commands, tokenize};
use crate::core::engine::ssh_tunnel::{self, SshTunnel};
use crate::core::engine::types::{SshTunnelSettings, TlsSettings};
use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
use crate::core::model::query::{Field, QueryOutput};
use crate::core::security::read_only;
use crate::core::sql::dialect::string_literal;
use crate::core::sql::dry_run::Plan;
use crate::core::sql::query_guard::{page_query, transaction_after};
use crate::core::storage::vault;
use mysql_async::prelude::Queryable;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio_postgres::SimpleQueryMessage;

pub const OPEN_TRANSACTION: &str = "Commit or roll back the open transaction first";

/// All driver errors cross IPC; strip URI userinfo/passwords before returning.
pub(crate) fn driver_error<E: std::fmt::Display + 'static>(error: E) -> String {
    let text = match (&error as &dyn std::any::Any).downcast_ref::<tokio_postgres::Error>() {
        Some(error) => postgres_error(error),
        None => error.to_string(),
    };
    crate::core::security::redact::redact_credentials(&text)
}

/// `tokio_postgres` prints a server error as just "db error": take the message
/// the server sent, or the cause of a client-side failure.
fn postgres_error(error: &tokio_postgres::Error) -> String {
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

enum ConnKind {
    Postgres(tokio_postgres::Client),
    MySql(AsyncMutex<mysql_async::Conn>),
    DuckDb(Arc<StdMutex<duckdb::Connection>>),
    Mongo(MongoSession),
    Redis(RedisSession),
}

/// A live database connection plus the optional bastion forwarder that keeps it reachable.
pub struct Conn {
    inner: ConnKind,
    read_only: bool,
    /// Whether the script runs left a transaction open.
    in_transaction: AtomicBool,
    /// Keeps the statements of a read-only PostgreSQL client, which every tab
    /// shares, out of one another's transactions.
    read_only_turn: AsyncMutex<()>,
    _tunnel: Option<Arc<SshTunnel>>,
}

impl Conn {
    fn new(inner: ConnKind, tunnel: Option<Arc<SshTunnel>>) -> Conn {
        Conn {
            inner,
            read_only: false,
            in_transaction: AtomicBool::new(false),
            read_only_turn: AsyncMutex::new(()),
            _tunnel: tunnel,
        }
    }

    pub fn driver(&self) -> Driver {
        match &self.inner {
            ConnKind::Postgres(_) => Driver::Postgres,
            ConnKind::MySql(_) => Driver::MySql,
            ConnKind::DuckDb(_) => Driver::DuckDb,
            ConnKind::Mongo(_) => Driver::MongoDb,
            ConnKind::Redis(_) => Driver::Redis,
        }
    }

    pub async fn open(config: &ConnectionConfig) -> Result<Conn, String> {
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
        let inner = match config.driver {
            Driver::Postgres => open_postgres(&config).await?,
            Driver::MySql => open_mysql(&config).await?,
            Driver::DuckDb => open_duckdb(&config)?,
            Driver::MongoDb => ConnKind::Mongo(MongoSession::open(&config).await?),
            Driver::Redis => ConnKind::Redis(RedisSession::open(&config).await?),
        };
        Ok(Conn::new(inner, tunnel))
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
            ConnKind::DuckDb(_) | ConnKind::Mongo(_) | ConnKind::Redis(_) => {}
        }
        self.read_only = true;
        Ok(())
    }

    /// Stops a script that writes before it reaches a read-only connection.
    fn guard(&self, script: &str) -> Result<(), String> {
        if !self.read_only {
            return Ok(());
        }
        let allowed = match self.driver() {
            Driver::MongoDb => split_json_statements(script).iter().all(|statement| {
                serde_json::from_str(statement).is_ok_and(|value| read_only::mongo_allowed(&value))
            }),
            Driver::Redis => split_redis_commands(script)
                .iter()
                .all(|command| read_only::redis_allowed(&tokenize(command))),
            driver => read_only::sql_allowed(driver, script),
        };
        if allowed {
            Ok(())
        } else {
            Err(read_only::REFUSED.to_string())
        }
    }

    pub async fn run_query(&self, sql: &str) -> Result<QueryOutput, String> {
        self.guard(sql)?;
        let result = self.send(sql).await;
        // A read-only connection leaves no transaction behind.
        if self.driver().is_sql() && !self.read_only {
            let open =
                transaction_after(self.driver(), sql, self.in_transaction(), result.is_err());
            self.in_transaction.store(open, Ordering::Relaxed);
        }
        result
    }

    /// Whether `sql` may be tried out and undone here.
    pub fn check_dry_run(&self, sql: &str) -> Result<(), String> {
        self.guard(sql)?;
        self.require_no_transaction()
    }

    /// The settings of this session that decide what a statement means, as
    /// statements that give another session the same.
    pub async fn session_settings(&self) -> Result<Vec<String>, String> {
        let driver = self.driver();
        let asked = match driver {
            Driver::Postgres => {
                "SELECT current_setting('search_path') AS path, current_setting('role') AS role"
            }
            Driver::MySql => "SELECT DATABASE() AS path, @@SESSION.sql_mode AS role",
            _ => return Ok(Vec::new()),
        };
        let out = self.run_query(asked).await?;
        let value = |name: &str| {
            out.rows
                .first()
                .and_then(|row| row.get(name))
                .and_then(Value::as_str)
        };
        let mut settings = Vec::new();
        match (driver, value("path"), value("role")) {
            (Driver::Postgres, path, role) => {
                if let Some(path) = path {
                    let path = string_literal(driver, path);
                    settings.push(format!("SELECT set_config('search_path', {path}, false)"));
                }
                if let Some(role) = role.filter(|role| *role != "none") {
                    settings.push(format!(
                        "SET ROLE {}",
                        crate::core::sql::quote::quote_ident(driver, role)
                    ));
                }
            }
            (_, database, mode) => {
                if let Some(database) = database {
                    settings.push(format!(
                        "USE {}",
                        crate::core::sql::quote::quote_ident(driver, database)
                    ));
                }
                if let Some(mode) = mode {
                    let mode = string_literal(driver, mode);
                    settings.push(format!("SET SESSION sql_mode = {mode}"));
                }
            }
        }
        Ok(settings)
    }

    /// Runs the statement of `plan` in a transaction that is rolled back.
    ///
    /// PostgreSQL and MySQL clients are shared by every tab, so call this on a
    /// session opened for it alone: see [`crate::core::service::query_dry_run`].
    pub async fn dry_run(&self, plan: &Plan) -> Result<DryRun, String> {
        // PostgreSQL can show what an INSERT adds.
        let returning = matches!(self.inner, ConnKind::Postgres(_))
            && plan.insert
            && !has_returning(&plan.statement);
        if returning || plan.select.is_some() {
            let statement = match returning {
                // On its own line, past any comment the statement ends with.
                true => format!("{}\nRETURNING *", plan.statement),
                false => plan.statement.clone(),
            };
            let tried = self.try_and_undo(plan, &statement, plan.select.as_deref());
            if let Ok(outcome) = tried.await {
                return Ok(outcome);
            }
        }
        // The rows could not be read: the statement alone says whether it works.
        self.try_and_undo(plan, &plan.statement, None).await
    }

    async fn try_and_undo(
        &self,
        plan: &Plan,
        statement: &str,
        select: Option<&str>,
    ) -> Result<DryRun, String> {
        match &self.inner {
            ConnKind::Postgres(client) => {
                client
                    .batch_execute("BEGIN; SET LOCAL lock_timeout = '5s'")
                    .await
                    .map_err(driver_error)?;
                let result = async {
                    let before = match select {
                        Some(select) => Some(run_pg(client, select).await?),
                        None => None,
                    };
                    let done = run_pg(client, statement).await?;
                    Ok::<_, String>(DryRun::new(before, done))
                }
                .await;
                client
                    .batch_execute("ROLLBACK")
                    .await
                    .map_err(driver_error)?;
                result
            }
            ConnKind::MySql(client) => {
                let mut guard = client.lock().await;
                // More than one statement could commit what is only tried.
                one_mysql_statement(&mut guard, statement).await?;
                let before = match select {
                    Some(select) => {
                        one_mysql_statement(&mut guard, select).await?;
                        Some(run_mysql_locked(&mut guard, select).await?)
                    }
                    None => None,
                };
                // Only a transactional table gives the change back.
                if !mysql_rolls_back(&mut guard, plan).await? {
                    return Ok(DryRun {
                        rows: before,
                        affected: None,
                    });
                }
                guard
                    .query_drop("SET SESSION innodb_lock_wait_timeout = 5")
                    .await
                    .map_err(driver_error)?;
                guard
                    .query_drop("START TRANSACTION")
                    .await
                    .map_err(driver_error)?;
                let done = run_mysql_locked(&mut guard, statement).await;
                guard.query_drop("ROLLBACK").await.map_err(driver_error)?;
                Ok(DryRun::new(before, done?))
            }
            ConnKind::DuckDb(conn) => {
                let (conn, statement) = (conn.clone(), statement.to_string());
                let select = select.map(str::to_string);
                tokio::task::spawn_blocking(move || {
                    let guard = conn.lock().map_err(|e| driver_error(e.to_string()))?;
                    guard
                        .execute_batch("BEGIN TRANSACTION")
                        .map_err(driver_error)?;
                    let result = (|| {
                        let before = match &select {
                            Some(select) => Some(run_duckdb(&guard, select)?),
                            None => None,
                        };
                        let done = run_duckdb(&guard, &statement)?;
                        Ok::<_, String>(DryRun::new(before, done))
                    })();
                    guard.execute_batch("ROLLBACK").map_err(driver_error)?;
                    result
                })
                .await
                .map_err(driver_error)?
            }
            ConnKind::Mongo(_) | ConnKind::Redis(_) => {
                Err("A dry run needs a SQL connection".to_string())
            }
        }
    }

    /// [`Conn::run_query`] that keeps the result of every statement and loads
    /// only the first page of an unbounded read.
    pub async fn run_script(&self, sql: &str) -> Result<Vec<StatementResult>, String> {
        self.guard(sql)?;
        if !self.driver().is_sql() {
            let output = self.send(sql).await?;
            return Ok(vec![StatementResult {
                output,
                statement: sql.to_string(),
                more: false,
            }]);
        }
        let statements = crate::core::sql::split::split_sql_statements(self.driver(), sql);
        let pages: Vec<Option<String>> = statements
            .iter()
            // One row past the page tells whether there are more.
            .map(|statement| page_query(self.driver(), statement, PAGE_ROWS + 1, 0))
            .collect();
        let sent: Vec<String> = pages
            .iter()
            .zip(&statements)
            .map(|(page, statement)| page.as_ref().unwrap_or(statement).clone())
            .collect();
        let result = self.send_all(&sent).await;
        if !self.read_only {
            let open =
                transaction_after(self.driver(), sql, self.in_transaction(), result.is_err());
            self.in_transaction.store(open, Ordering::Relaxed);
        }
        Ok(result?
            .into_iter()
            .zip(statements)
            .zip(pages)
            .map(|((mut output, statement), page)| {
                let more = page.is_some() && output.rows.len() > PAGE_ROWS;
                if more {
                    output.rows.truncate(PAGE_ROWS);
                }
                StatementResult {
                    output,
                    statement,
                    more,
                }
            })
            .collect())
    }

    /// The page of `statement` that starts after `offset` rows, and whether
    /// another follows.
    pub async fn run_page(
        &self,
        statement: &str,
        offset: usize,
    ) -> Result<(QueryOutput, bool), String> {
        let paged = page_query(self.driver(), statement, PAGE_ROWS + 1, offset)
            .ok_or_else(|| "This statement cannot be paged".to_string())?;
        self.guard(&paged)?;
        let mut output = self.send(&paged).await?;
        let more = output.rows.len() > PAGE_ROWS;
        output.rows.truncate(PAGE_ROWS);
        Ok((output, more))
    }

    async fn send_all(&self, statements: &[String]) -> Result<Vec<QueryOutput>, String> {
        if self.read_only {
            return self.send_read_only(statements).await;
        }
        match &self.inner {
            ConnKind::Postgres(client) => run_pg_all(client, statements).await,
            ConnKind::MySql(client) => {
                let mut guard = client.lock().await;
                run_mysql_all(&mut guard, statements).await
            }
            ConnKind::DuckDb(conn) => {
                let (conn, statements) = (conn.clone(), statements.to_vec());
                tokio::task::spawn_blocking(move || {
                    let guard = conn.lock().map_err(|e| driver_error(e.to_string()))?;
                    run_duckdb_all(&guard, &statements)
                })
                .await
                .map_err(driver_error)?
            }
            ConnKind::Mongo(_) | ConnKind::Redis(_) => {
                Err("Scripts need a SQL connection".to_string())
            }
        }
    }

    /// Runs each statement in a transaction of its own that the database keeps
    /// from writing, and rolls it back: what a statement sets is given back,
    /// and no script can leave the transaction.
    async fn send_read_only(&self, statements: &[String]) -> Result<Vec<QueryOutput>, String> {
        match &self.inner {
            ConnKind::Postgres(client) => {
                let _turn = self.read_only_turn.lock().await;
                let mut outputs = Vec::new();
                for statement in statements {
                    // A run that was canceled may have left one open.
                    client
                        .batch_execute("ROLLBACK; BEGIN READ ONLY")
                        .await
                        .map_err(driver_error)?;
                    let result = run_pg_all(client, std::slice::from_ref(statement)).await;
                    client
                        .batch_execute("ROLLBACK")
                        .await
                        .map_err(driver_error)?;
                    outputs.extend(result?);
                }
                Ok(outputs)
            }
            ConnKind::MySql(client) => {
                let mut guard = client.lock().await;
                let mut outputs = Vec::new();
                for statement in statements {
                    if self.read_only {
                        guard
                            .query_drop("SET SESSION TRANSACTION READ ONLY")
                            .await
                            .map_err(driver_error)?;
                    }
                    one_mysql_statement(&mut guard, statement).await?;
                    guard
                        .query_drop("START TRANSACTION READ ONLY")
                        .await
                        .map_err(driver_error)?;
                    let result = run_mysql_all(&mut guard, std::slice::from_ref(statement)).await;
                    guard.query_drop("ROLLBACK").await.map_err(driver_error)?;
                    outputs.extend(result?);
                }
                Ok(outputs)
            }
            ConnKind::DuckDb(conn) => {
                let (conn, statements) = (conn.clone(), statements.to_vec());
                tokio::task::spawn_blocking(move || {
                    let guard = conn.lock().map_err(|e| driver_error(e.to_string()))?;
                    let mut outputs = Vec::new();
                    for statement in &statements {
                        guard
                            .execute_batch("BEGIN TRANSACTION READ ONLY")
                            .map_err(driver_error)?;
                        let result = run_duckdb_statement(&guard, statement);
                        guard.execute_batch("ROLLBACK").map_err(driver_error)?;
                        outputs.push(result?);
                    }
                    Ok(outputs)
                })
                .await
                .map_err(driver_error)?
            }
            ConnKind::Mongo(_) | ConnKind::Redis(_) => {
                Err("Scripts need a SQL connection".to_string())
            }
        }
    }

    async fn send(&self, sql: &str) -> Result<QueryOutput, String> {
        if self.read_only && self.driver().is_sql() {
            let statements = crate::core::sql::split::split_sql_statements(self.driver(), sql);
            let outputs = self.send_read_only(&statements).await?;
            return Ok(QueryOutput::last_row_output(outputs));
        }
        match &self.inner {
            ConnKind::Postgres(client) => run_pg(client, sql).await,
            ConnKind::MySql(client) => {
                let mut guard = client.lock().await;
                run_mysql_locked(&mut guard, sql).await
            }
            ConnKind::DuckDb(conn) => run_duckdb_async(conn.clone(), sql.to_string()).await,
            ConnKind::Mongo(session) => session.run_query(sql).await,
            ConnKind::Redis(session) => session.run_query(sql).await,
        }
    }

    /// Runs a script nobody has reviewed: it must only read, and the database
    /// is told so too.
    ///
    /// A PostgreSQL or MySQL client is shared by every tab, so call this on a
    /// session opened for it alone: see [`crate::core::service::query_read_only`].
    pub async fn run_read_only(&self, sql: &str) -> Result<QueryOutput, String> {
        if !self.driver().is_sql() {
            return Err("Read-only runs need a SQL connection".to_string());
        }
        if !read_only::sql_allowed(self.driver(), sql) {
            return Err(read_only::REFUSED.to_string());
        }
        self.require_no_transaction()?;
        let statements = crate::core::sql::split::split_sql_statements(self.driver(), sql);
        let outputs = self.send_read_only(&statements).await?;
        Ok(QueryOutput::last_row_output(outputs))
    }

    pub async fn transaction(&self, statements: &[String]) -> Result<Vec<u64>, String> {
        if self.read_only {
            return Err(read_only::REFUSED.to_string());
        }
        self.require_no_transaction()?;
        match &self.inner {
            ConnKind::Postgres(client) => pg_transaction(client, statements).await,
            ConnKind::MySql(client) => {
                let mut guard = client.lock().await;
                mysql_transaction(&mut guard, statements).await
            }
            ConnKind::DuckDb(conn) => duckdb_transaction(conn.clone(), statements.to_vec()).await,
            ConnKind::Mongo(session) => session.transaction(statements).await,
            ConnKind::Redis(session) => session.transaction(statements).await,
        }
    }

    pub async fn server_version(&self) -> Result<Option<String>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return Ok(Some(session.server_version().await?)),
            ConnKind::Redis(session) => return Ok(Some(session.server_version().await?)),
            _ => {}
        }
        let out = self.run_query("SELECT version() AS version").await?;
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

    pub async fn explain(&self, sql: &str) -> Result<Value, String> {
        // `EXPLAIN` covers the first statement only: the rest would run for real.
        let driver = self.driver();
        if driver.is_sql() {
            let statements = crate::core::sql::split::split_sql_statements(driver, sql);
            let [statement] = statements.as_slice() else {
                return Err(EXPLAIN_ONE.to_string());
            };
            if let ConnKind::MySql(client) = &self.inner {
                one_mysql_statement(&mut *client.lock().await, statement).await?;
            }
        }
        match self.driver() {
            Driver::MongoDb => Err("EXPLAIN is not available for MongoDB".to_string()),
            Driver::Redis => Err("EXPLAIN is not available for Redis".to_string()),
            Driver::Postgres => {
                let out = self
                    .run_query(&format!("EXPLAIN (FORMAT JSON) {sql}"))
                    .await?;
                let raw = first_value(&out);
                match raw {
                    Value::String(text) => serde_json::from_str(&text).map_err(driver_error),
                    other => Ok(other),
                }
            }
            Driver::MySql => {
                if let Ok(out) = self.run_query(&format!("EXPLAIN FORMAT=JSON {sql}")).await {
                    if let Some(parsed) = out.rows.first().and_then(json_candidate) {
                        return Ok(normalize_mysql_plan(&parsed));
                    }
                }
                self.plain_explain(sql).await
            }
            Driver::DuckDb => {
                if let Ok(out) = self
                    .run_query(&format!("EXPLAIN (FORMAT JSON) {sql}"))
                    .await
                {
                    if let Some(parsed) = out.rows.first().and_then(json_candidate) {
                        return Ok(normalize_duckdb_plan(&parsed));
                    }
                }
                self.plain_explain(sql).await
            }
        }
    }

    async fn plain_explain(&self, sql: &str) -> Result<Value, String> {
        let out = self.run_query(&format!("EXPLAIN {sql}")).await?;
        let text = out
            .rows
            .iter()
            .map(|row| {
                row.values()
                    .filter_map(|value| value.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(text_plan_node(&text))
    }

    pub async fn schemas(&self) -> Result<Vec<String>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.databases().await,
            ConnKind::Redis(session) => return session.schemas().await,
            _ => {}
        }
        let sql = match self.driver() {
            Driver::Postgres => "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('pg_catalog', 'information_schema') AND schema_name NOT LIKE 'pg_toast%' ORDER BY schema_name".to_string(),
            Driver::MySql => "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') ORDER BY schema_name".to_string(),
            Driver::DuckDb => "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('information_schema', 'pg_catalog') ORDER BY schema_name".to_string(),
            Driver::MongoDb | Driver::Redis => unreachable!(),
        };
        let out = self.run_query(&sql).await?;
        Ok(single_column_strings(&out))
    }

    pub async fn tables(&self, schema: &str) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.tables(schema).await,
            ConnKind::Redis(session) => return session.tables(schema).await,
            _ => {}
        }
        let driver = self.driver();
        let columns = ["table_schema", "table_name", "table_type"]
            .iter()
            .map(|name| aliased(driver, name))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {columns} FROM information_schema.tables WHERE table_schema = {} ORDER BY table_type, table_name",
            crate::core::sql::quote::string_literal(driver, schema)
        );
        let out = self.run_query(&sql).await?;
        Ok(out.rows)
    }

    pub async fn columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.columns(schema, table).await,
            ConnKind::Redis(session) => return session.columns(schema, table).await,
            _ => {}
        }
        let driver = self.driver();
        let columns = [
            "column_name",
            "data_type",
            "is_nullable",
            "column_default",
            "character_maximum_length",
            "ordinal_position",
        ]
        .iter()
        .map(|name| aliased(driver, name))
        .collect::<Vec<_>>()
        .join(", ");
        let sql = format!(
            "SELECT {columns} FROM information_schema.columns WHERE table_schema = {} AND table_name = {} ORDER BY ordinal_position",
            crate::core::sql::quote::string_literal(driver, schema),
            crate::core::sql::quote::string_literal(driver, table)
        );
        let out = self.run_query(&sql).await?;
        Ok(out.rows)
    }

    pub async fn indexes(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.indexes(schema, table).await,
            ConnKind::Redis(session) => return session.indexes(schema, table).await,
            _ => {}
        }
        let driver = self.driver();
        let sql = match driver {
            Driver::Postgres => format!(
                "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = {} AND tablename = {} ORDER BY indexname",
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::MySql => format!(
                "SELECT index_name AS {}, CONCAT('CREATE ', IF(non_unique = 0, 'UNIQUE ', ''), 'INDEX ', index_name, ' ON ', table_name, ' (', GROUP_CONCAT(column_name ORDER BY seq_in_index SEPARATOR ', '), ')') AS {} FROM information_schema.statistics WHERE table_schema = {} AND table_name = {} GROUP BY index_name, non_unique, table_name ORDER BY index_name",
                crate::core::sql::quote::quote_ident(driver, "indexname"),
                crate::core::sql::quote::quote_ident(driver, "indexdef"),
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::DuckDb => format!(
                "SELECT index_name AS {}, sql AS {} FROM duckdb_indexes() WHERE schema_name = {} AND table_name = {} ORDER BY index_name",
                crate::core::sql::quote::quote_ident(driver, "indexname"),
                crate::core::sql::quote::quote_ident(driver, "indexdef"),
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::MongoDb | Driver::Redis => unreachable!(),
        };
        match self.run_query(&sql).await {
            Ok(out) => Ok(out.rows),
            Err(_) if driver == Driver::DuckDb => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    pub async fn primary_keys(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.primary_keys(schema, table).await,
            ConnKind::Redis(session) => return session.primary_keys(schema, table).await,
            _ => {}
        }
        let driver = self.driver();
        let sql = format!(
            "SELECT kcu.column_name AS {} FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema AND tc.table_name = kcu.table_name WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = {} AND tc.table_name = {} ORDER BY kcu.ordinal_position",
            crate::core::sql::quote::quote_ident(driver, "column_name"),
            crate::core::sql::quote::string_literal(driver, schema),
            crate::core::sql::quote::string_literal(driver, table)
        );
        let mut rows = self.run_query(&sql).await?.rows;
        if rows.is_empty() && driver == Driver::Postgres {
            let type_sql = format!(
                "SELECT table_type AS {} FROM information_schema.tables WHERE table_schema = {} AND table_name = {}",
                crate::core::sql::quote::quote_ident(driver, "table_type"),
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            );
            if let Ok(out) = self.run_query(&type_sql).await {
                let table_type = out
                    .rows
                    .first()
                    .and_then(|row| row.get("table_type"))
                    .and_then(|value| value.as_str())
                    .unwrap_or_default();
                if table_type == "BASE TABLE" || table_type == "PARTITIONED TABLE" {
                    let mut map = Map::new();
                    map.insert("column_name".to_string(), json!("ctid"));
                    rows.push(map);
                }
            }
        }
        Ok(rows)
    }

    pub async fn count(
        &self,
        schema: &str,
        table: &str,
        where_clause: Option<&str>,
        join_clause: Option<&str>,
    ) -> Result<i64, String> {
        match &self.inner {
            ConnKind::Mongo(session) => {
                return session
                    .count(schema, table, where_clause, join_clause)
                    .await;
            }
            ConnKind::Redis(session) => {
                return session
                    .count(schema, table, where_clause, join_clause)
                    .await;
            }
            _ => {}
        }
        let driver = self.driver();
        let join = clause(join_clause)?;
        let filter = where_suffix(where_clause)?;
        let sql = format!(
            "SELECT COUNT(*) AS {} FROM {}{join}{filter}",
            crate::core::sql::quote::quote_ident(driver, "total"),
            crate::core::sql::quote::quote_qualified(driver, &[schema, table])
        );
        let out = self.run_query(&sql).await?;
        Ok(out
            .rows
            .first()
            .and_then(|row| row.get("total").or_else(|| row.values().next()))
            .map(crate::core::pg_values::parse_pg_count)
            .unwrap_or(0))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn preview(
        &self,
        schema: &str,
        table: &str,
        limit: i64,
        offset: i64,
        order_by: Option<&str>,
        order_dir: &str,
        where_clause: Option<&str>,
        select_fields: Option<&[String]>,
        join_clause: Option<&str>,
    ) -> Result<QueryOutput, String> {
        match &self.inner {
            ConnKind::Mongo(session) => {
                return session
                    .preview(
                        schema,
                        table,
                        limit,
                        offset,
                        order_by,
                        order_dir,
                        where_clause,
                        select_fields,
                        join_clause,
                    )
                    .await;
            }
            ConnKind::Redis(session) => {
                return session
                    .preview(
                        schema,
                        table,
                        limit,
                        offset,
                        order_by,
                        order_dir,
                        where_clause,
                        select_fields,
                        join_clause,
                    )
                    .await;
            }
            _ => {}
        }
        let driver = self.driver();
        let select_clause = match select_fields {
            Some(fields) if !fields.is_empty() => fields
                .iter()
                .map(|field| {
                    if field.contains('.') {
                        let parts: Vec<&str> = field.split('.').collect();
                        format!(
                            "{} AS {}",
                            crate::core::sql::quote::quote_qualified(driver, &parts),
                            crate::core::sql::quote::quote_ident(driver, field)
                        )
                    } else {
                        crate::core::sql::quote::quote_ident(driver, field)
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
            _ => "*".to_string(),
        };
        let join = clause(join_clause)?;
        let filter = where_suffix(where_clause)?;
        let order = crate::core::sql::quote::order_by_clause(driver, order_by, order_dir)
            .unwrap_or_default();
        let safe_limit = limit.clamp(1, 1000);
        let safe_offset = offset.max(0);
        let sql = format!(
            "SELECT {select_clause} FROM {}{join}{filter}{order} LIMIT {safe_limit} OFFSET {safe_offset}",
            crate::core::sql::quote::quote_qualified(driver, &[schema, table])
        );
        let mut out = self.run_query(&sql).await?;
        out.fields.retain(|field| field.name != "ctid");
        Ok(out)
    }
}

fn first_value(out: &QueryOutput) -> Value {
    out.rows
        .first()
        .and_then(|row| row.values().next())
        .cloned()
        .unwrap_or(Value::Null)
}

fn json_candidate(row: &Map<String, Value>) -> Option<Value> {
    row.values().find_map(|value| match value {
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(|parsed| parsed.is_object() || parsed.is_array()),
        other if other.is_object() || other.is_array() => Some(other.clone()),
        _ => None,
    })
}

fn aliased(driver: Driver, name: &str) -> String {
    format!(
        "{name} AS {}",
        crate::core::sql::quote::quote_ident(driver, name)
    )
}

fn clause(value: Option<&str>) -> Result<String, String> {
    match crate::core::sql::quote::validate_sql_fragment("joinClause", value)? {
        Some(text) => Ok(format!(" {text}")),
        None => Ok(String::new()),
    }
}

fn where_suffix(value: Option<&str>) -> Result<String, String> {
    match crate::core::sql::quote::validate_sql_fragment("whereClause", value)? {
        Some(text) => Ok(format!(" WHERE {text}")),
        None => Ok(String::new()),
    }
}

fn single_column_strings(out: &QueryOutput) -> Vec<String> {
    out.rows
        .iter()
        .filter_map(|row| row.values().next())
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect()
}

async fn open_postgres(config: &ConnectionConfig) -> Result<ConnKind, String> {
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
    let client = if policy != crate::core::model::driver::TlsPolicy::Disabled {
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
        let (client, connection) = pg.connect(connector).await.map_err(driver_error)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client
    } else {
        pg.ssl_mode(tokio_postgres::config::SslMode::Disable);
        let (client, connection) = pg
            .connect(tokio_postgres::NoTls)
            .await
            .map_err(driver_error)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client
    };

    let timeout = config.statement_timeout.unwrap_or(30000);
    client
        .batch_execute(&format!("SET statement_timeout = {timeout}"))
        .await
        .map_err(driver_error)?;
    Ok(ConnKind::Postgres(client))
}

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

async fn open_mysql(config: &ConnectionConfig) -> Result<ConnKind, String> {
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
    let conn = tokio::time::timeout(timeout, mysql_async::Conn::new(opts))
        .await
        .map_err(|_| "connection timed out".to_string())?
        .map_err(driver_error)?;
    Ok(ConnKind::MySql(AsyncMutex::new(conn)))
}

fn open_duckdb(config: &ConnectionConfig) -> Result<ConnKind, String> {
    let connection = match crate::core::engine::duckdb::duckdb_target(&config.database)? {
        crate::core::engine::duckdb::DuckDbTarget::Memory => duckdb::Connection::open_in_memory(),
        crate::core::engine::duckdb::DuckDbTarget::File(path) => {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(driver_error)?;
                }
            }
            duckdb::Connection::open(&path)
        }
    }
    .map_err(driver_error)?;
    Ok(ConnKind::DuckDb(Arc::new(StdMutex::new(connection))))
}

/// How many rows of one read a script run loads at a time.
pub const PAGE_ROWS: usize = 1000;

pub const EXPLAIN_ONE: &str = "EXPLAIN takes one statement at a time";

/// What one statement of a script gave back.
pub struct StatementResult {
    pub output: QueryOutput,
    pub statement: String,
    /// Whether the statement was cut at [`PAGE_ROWS`].
    pub more: bool,
}

/// What a dry run saw: the rows before the change (or the rows an `INSERT`
/// would add), and how many rows the statement changed, if it was tried.
pub struct DryRun {
    pub rows: Option<QueryOutput>,
    pub affected: Option<u64>,
}

impl DryRun {
    fn new(before: Option<QueryOutput>, done: QueryOutput) -> DryRun {
        let affected = Some(done.affected);
        DryRun {
            rows: before.or_else(|| (!done.fields.is_empty()).then_some(done)),
            affected,
        }
    }
}

fn has_returning(statement: &str) -> bool {
    crate::core::sql::lexer::tokenize(Driver::Postgres, statement)
        .iter()
        .any(|(_, text)| text.eq_ignore_ascii_case("returning"))
}

/// Whether the table `plan` changes is one whose changes can be rolled back.
async fn mysql_rolls_back(conn: &mut mysql_async::Conn, plan: &Plan) -> Result<bool, String> {
    let Some((schema, table)) = &plan.table else {
        return Ok(false);
    };
    let schema = match schema {
        Some(schema) => string_literal(Driver::MySql, schema),
        None => "DATABASE()".to_string(),
    };
    let sql = format!(
        "SELECT engine FROM information_schema.tables \
         WHERE table_schema = {schema} AND table_name = {}",
        string_literal(Driver::MySql, table)
    );
    let engine: Option<Option<String>> = conn.query_first(sql).await.map_err(driver_error)?;
    Ok(engine
        .flatten()
        .is_some_and(|engine| engine.eq_ignore_ascii_case("InnoDB")))
}

async fn run_pg(client: &tokio_postgres::Client, sql: &str) -> Result<QueryOutput, String> {
    let statements = crate::core::sql::split::split_sql_statements(Driver::Postgres, sql);
    let outputs = run_pg_all(client, &statements).await?;
    Ok(QueryOutput::last_row_output(outputs))
}

async fn run_pg_all(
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
        let messages = client.simple_query(statement).await.map_err(driver_error)?;
        let mut fields = prepared_fields;
        let mut rows = Vec::new();
        let mut affected = 0u64;
        for message in messages {
            match message {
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
                SimpleQueryMessage::Row(row) => {
                    let mut map = Map::new();
                    for (index, column) in row.columns().iter().enumerate() {
                        let value = match row.get(index) {
                            Some(text) => {
                                let oid = fields
                                    .get(index)
                                    .map(|field| field.data_type_id.max(0) as u32)
                                    .unwrap_or(0);
                                crate::core::pg_values::decode_pg_text(oid, text)
                            }
                            None => Value::Null,
                        };
                        map.insert(column.name().to_string(), value);
                    }
                    rows.push(map);
                }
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

async fn pg_transaction(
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

/// Refuses text MySQL reads as more than one statement: preparing it fails
/// then. Error 1295 says a single statement cannot be prepared.
async fn one_mysql_statement(conn: &mut mysql_async::Conn, statement: &str) -> Result<(), String> {
    match conn.prep(statement).await {
        Ok(prepared) => conn.close(prepared).await.map_err(driver_error),
        Err(mysql_async::Error::Server(error)) if error.code == 1295 => Ok(()),
        Err(error) => Err(driver_error(error)),
    }
}

async fn run_mysql_locked(conn: &mut mysql_async::Conn, sql: &str) -> Result<QueryOutput, String> {
    let statements = crate::core::sql::split::split_sql_statements(Driver::MySql, sql);
    let outputs = run_mysql_all(conn, &statements).await?;
    Ok(QueryOutput::last_row_output(outputs))
}

async fn run_mysql_all(
    conn: &mut mysql_async::Conn,
    statements: &[String],
) -> Result<Vec<QueryOutput>, String> {
    let mut outputs = Vec::new();
    for statement in statements {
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
            let mut map = Map::new();
            for (index, (name, column_type)) in columns.iter().enumerate() {
                let value = match row.as_ref(index) {
                    Some(value) => decode_mysql_value(value, *column_type),
                    None => Value::Null,
                };
                map.insert(name.clone(), value);
            }
            rows.push(map);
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

async fn mysql_transaction(
    conn: &mut mysql_async::Conn,
    statements: &[String],
) -> Result<Vec<u64>, String> {
    conn.query_drop("BEGIN").await.map_err(driver_error)?;
    let mut counts = Vec::new();
    let mut primary_error = None;
    for statement in statements {
        match run_mysql_locked(conn, statement).await {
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

async fn run_duckdb_async(
    connection: Arc<StdMutex<duckdb::Connection>>,
    sql: String,
) -> Result<QueryOutput, String> {
    tokio::task::spawn_blocking(move || {
        let guard = connection.lock().map_err(|e| driver_error(e.to_string()))?;
        run_duckdb(&guard, &sql)
    })
    .await
    .map_err(driver_error)?
}

async fn duckdb_transaction(
    connection: Arc<StdMutex<duckdb::Connection>>,
    statements: Vec<String>,
) -> Result<Vec<u64>, String> {
    tokio::task::spawn_blocking(move || {
        let guard = connection.lock().map_err(|e| driver_error(e.to_string()))?;
        guard
            .execute_batch("BEGIN TRANSACTION")
            .map_err(driver_error)?;
        let mut counts = Vec::new();
        for statement in &statements {
            match run_duckdb_statement(&guard, statement) {
                Ok(out) => counts.push(out.affected),
                Err(err) => {
                    let _ = guard.execute_batch("ROLLBACK");
                    return Err(err);
                }
            }
        }
        if let Err(err) = guard.execute_batch("COMMIT") {
            let _ = guard.execute_batch("ROLLBACK");
            return Err(err.to_string());
        }
        Ok(counts)
    })
    .await
    .map_err(driver_error)?
}

fn run_duckdb(conn: &duckdb::Connection, sql: &str) -> Result<QueryOutput, String> {
    let statements = crate::core::sql::split::split_sql_statements(Driver::DuckDb, sql);
    let outputs = run_duckdb_all(conn, &statements)?;
    Ok(QueryOutput::last_row_output(outputs))
}

fn run_duckdb_all(
    conn: &duckdb::Connection,
    statements: &[String],
) -> Result<Vec<QueryOutput>, String> {
    statements
        .iter()
        .map(|statement| run_duckdb_statement(conn, statement))
        .collect()
}

fn run_duckdb_statement(conn: &duckdb::Connection, statement: &str) -> Result<QueryOutput, String> {
    let keyword = crate::core::sql::split::leading_keyword(statement).unwrap_or_default();
    let row_returning = matches!(
        keyword.as_str(),
        "SELECT"
            | "WITH"
            | "SHOW"
            | "PRAGMA"
            | "EXPLAIN"
            | "DESCRIBE"
            | "VALUES"
            | "TABLE"
            | "SUMMARIZE"
    );
    if row_returning {
        let mut prepared = conn.prepare(statement).map_err(driver_error)?;
        let mut rows = prepared.query([]).map_err(driver_error)?;
        let columns: Vec<String> = rows
            .as_ref()
            .map(|stmt| stmt.column_names())
            .unwrap_or_default();
        let mut out_rows = Vec::new();
        while let Some(row) = rows.next().map_err(driver_error)? {
            let mut map = Map::new();
            for (index, name) in columns.iter().enumerate() {
                let value = row.get_ref(index).map_err(driver_error)?;
                map.insert(name.clone(), decode_duckdb_value(&value));
            }
            out_rows.push(map);
        }
        let fields = columns
            .into_iter()
            .map(|name| Field {
                name,
                data_type_id: 0,
            })
            .collect();
        Ok(QueryOutput {
            fields,
            rows: out_rows,
            affected: 0,
            command: keyword,
        })
    } else {
        let mut prepared = conn.prepare(statement).map_err(driver_error)?;
        let affected = prepared.execute([]).map_err(driver_error)? as u64;
        Ok(QueryOutput {
            fields: Vec::new(),
            rows: Vec::new(),
            affected,
            command: keyword,
        })
    }
}

fn decode_duckdb_value(value: &duckdb::types::ValueRef<'_>) -> Value {
    use duckdb::types::ValueRef;
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Boolean(v) => Value::Bool(*v),
        ValueRef::TinyInt(v) => Value::from(*v as i64),
        ValueRef::SmallInt(v) => Value::from(*v as i64),
        ValueRef::Int(v) => Value::from(*v as i64),
        ValueRef::UTinyInt(v) => Value::from(*v as u64),
        ValueRef::USmallInt(v) => Value::from(*v as u64),
        ValueRef::UInt(v) => Value::from(*v as u64),
        ValueRef::BigInt(v) => Value::String(v.to_string()),
        ValueRef::HugeInt(v) => Value::String(v.to_string()),
        ValueRef::UBigInt(v) => Value::String(v.to_string()),
        ValueRef::UHugeInt(v) => Value::String(v.to_string()),
        ValueRef::Float(v) => serde_json::Number::from_f64(*v as f64)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Double(v) => serde_json::Number::from_f64(*v)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Decimal(v) => Value::String(v.to_string()),
        ValueRef::Timestamp(unit, v) => Value::String(
            crate::core::pg_values::format_timestamp_micros(unit_micros(*unit, *v)),
        ),
        ValueRef::Time64(unit, v) => Value::String(crate::core::pg_values::format_time_micros(
            unit_micros(*unit, *v),
        )),
        ValueRef::Date32(v) => Value::String(crate::core::pg_values::format_date_days(*v)),
        ValueRef::Interval {
            months,
            days,
            nanos,
        } => crate::core::pg_values::interval_json(*months as i64, *days as i64, *nanos / 1000),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).to_string()),
        ValueRef::Blob(bytes) => Value::String(crate::core::pg_values::hex_bytes(bytes)),
        ValueRef::Geometry(bytes) => Value::String(crate::core::pg_values::hex_bytes(bytes)),
        other => Value::String(format!("{other:?}")),
    }
}

fn unit_micros(unit: duckdb::types::TimeUnit, value: i64) -> i64 {
    match unit {
        duckdb::types::TimeUnit::Second => value.saturating_mul(1_000_000),
        duckdb::types::TimeUnit::Millisecond => value.saturating_mul(1_000),
        duckdb::types::TimeUnit::Microsecond => value,
        duckdb::types::TimeUnit::Nanosecond => value / 1_000,
    }
}

pub fn title_case_operator(name: &str) -> String {
    name.split(|c| c == '_' || c == ' ')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let lower = word.to_ascii_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn duckdb_node_type(name: &str) -> String {
    if name.eq_ignore_ascii_case("EXPLAIN") {
        "Query Plan".to_string()
    } else {
        title_case_operator(name)
    }
}

fn json_number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn duckdb_plan_node(node: &Value) -> Value {
    let name = node
        .get("name")
        .or_else(|| node.get("operator"))
        .or_else(|| node.get("operator_type"))
        .and_then(|value| value.as_str())
        .unwrap_or("Operator");
    let extra = node.get("extra_info").cloned();
    let plan_rows = json_number(node.get("operator_cardinality"))
        .or_else(|| json_number(node.get("estimated_cardinality")))
        .or_else(|| {
            extra
                .as_ref()
                .and_then(|info| info.get("Estimated Cardinality"))
                .and_then(|value| json_number(Some(value)))
        })
        .unwrap_or(0.0);
    let total_cost = json_number(node.get("operator_cost"))
        .or_else(|| {
            extra
                .as_ref()
                .and_then(|info| info.get("Operator Cost").or_else(|| info.get("Total Cost")))
                .and_then(|value| json_number(Some(value)))
        })
        .unwrap_or(0.0);
    let relation = node
        .get("table_name")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .or_else(|| {
            extra
                .as_ref()
                .and_then(|info| info.get("Table"))
                .and_then(|value| value.as_str())
                .map(|table| table.rsplit('.').next().unwrap_or(table).to_string())
        });
    let children = node
        .get("children")
        .and_then(|value| value.as_array())
        .map(|items| items.iter().map(duckdb_plan_node).collect::<Vec<_>>())
        .unwrap_or_default();

    let mut map = Map::new();
    map.insert("Node Type".to_string(), json!(duckdb_node_type(name)));
    map.insert("Total Cost".to_string(), json!(total_cost));
    map.insert("Plan Rows".to_string(), json!(plan_rows as i64));
    map.insert("Plan Width".to_string(), json!(0));
    if let Some(relation) = relation {
        map.insert("Relation Name".to_string(), json!(relation));
    }
    if let Some(extra) = extra {
        if extra.is_object() {
            map.insert("Extra Info".to_string(), extra);
        }
    }
    if !children.is_empty() {
        map.insert("Plans".to_string(), Value::Array(children));
    }
    Value::Object(map)
}

pub fn normalize_duckdb_plan(raw: &Value) -> Value {
    let root = match raw {
        Value::Array(items) => items.first().unwrap_or(raw),
        other => other,
    };
    json!([{ "Plan": duckdb_plan_node(root) }])
}

fn mysql_cost(value: &Value) -> Option<f64> {
    if let Some(cost_info) = value.get("cost_info") {
        for key in ["query_cost", "prefix_cost", "read_cost", "eval_cost"] {
            if let Some(cost) = json_number(cost_info.get(key)) {
                return Some(cost);
            }
        }
    }
    json_number(value.get("cost"))
}

fn mysql_table_node(table: &Value) -> Value {
    let access = table
        .get("access_type")
        .and_then(|value| value.as_str())
        .unwrap_or("ALL");
    let node_type = if access.eq_ignore_ascii_case("ALL") || access.eq_ignore_ascii_case("fulltext")
    {
        "Seq Scan"
    } else {
        "Index Scan"
    };
    let rows = json_number(table.get("rows_examined_per_scan"))
        .or_else(|| json_number(table.get("rows_produced_per_join")))
        .unwrap_or(0.0);
    let mut map = Map::new();
    map.insert("Node Type".to_string(), json!(node_type));
    map.insert(
        "Total Cost".to_string(),
        json!(mysql_cost(table).unwrap_or(0.0)),
    );
    map.insert("Plan Rows".to_string(), json!(rows as i64));
    map.insert("Plan Width".to_string(), json!(0));
    if let Some(relation) = table.get("table_name").and_then(|value| value.as_str()) {
        map.insert("Relation Name".to_string(), json!(relation));
    }
    map.insert("Access Type".to_string(), json!(access));
    if let Some(subquery) = table.get("materialized_from_subquery") {
        map.insert(
            "Plans".to_string(),
            Value::Array(vec![mysql_query_block_node(subquery)]),
        );
    }
    Value::Object(map)
}

fn mysql_query_block_node(block: &Value) -> Value {
    let body = block.get("query_block").unwrap_or(block);
    let mut children = Vec::new();
    if let Some(table) = body.get("table") {
        children.push(mysql_table_node(table));
    }
    if let Some(loops) = body.get("nested_loop").and_then(|value| value.as_array()) {
        for item in loops {
            if let Some(table) = item.get("table") {
                children.push(mysql_table_node(table));
            }
        }
    }
    for (key, label) in [
        ("ordering_operation", "Sort"),
        ("grouping_operation", "Aggregate"),
        ("duplicates_removal", "Unique"),
    ] {
        if let Some(inner) = body.get(key) {
            let mut inner_children = Vec::new();
            if let Some(table) = inner.get("table") {
                inner_children.push(mysql_table_node(table));
            }
            if let Some(loops) = inner.get("nested_loop").and_then(|value| value.as_array()) {
                for item in loops {
                    if let Some(table) = item.get("table") {
                        inner_children.push(mysql_table_node(table));
                    }
                }
            }
            if let Some(inner_block) = inner.get("query_block") {
                inner_children.push(mysql_query_block_node(inner_block));
            }
            let mut node = Map::new();
            node.insert("Node Type".to_string(), json!(label));
            node.insert(
                "Total Cost".to_string(),
                json!(mysql_cost(inner).unwrap_or(0.0)),
            );
            node.insert("Plan Rows".to_string(), json!(0));
            node.insert("Plan Width".to_string(), json!(0));
            if !inner_children.is_empty() {
                node.insert("Plans".to_string(), Value::Array(inner_children));
            }
            children.push(Value::Object(node));
        }
    }
    if let Some(union) = body.get("union_result") {
        if let Some(specs) = union
            .get("query_specifications")
            .and_then(|value| value.as_array())
        {
            for spec in specs {
                if spec.get("query_block").is_some() {
                    children.push(mysql_query_block_node(spec));
                }
            }
        }
    }
    if let Some(subqueries) = body
        .get("attached_subqueries")
        .and_then(|value| value.as_array())
    {
        for subquery in subqueries {
            if subquery.get("query_block").is_some() {
                children.push(mysql_query_block_node(subquery));
            }
        }
    }

    let mut node = Map::new();
    node.insert("Node Type".to_string(), json!("Query Block"));
    node.insert(
        "Total Cost".to_string(),
        json!(mysql_cost(body).unwrap_or(0.0)),
    );
    node.insert("Plan Rows".to_string(), json!(0));
    node.insert("Plan Width".to_string(), json!(0));
    if !children.is_empty() {
        node.insert("Plans".to_string(), Value::Array(children));
    }
    Value::Object(node)
}

pub fn normalize_mysql_plan(raw: &Value) -> Value {
    json!([{ "Plan": mysql_query_block_node(raw) }])
}

pub fn text_plan_node(text: &str) -> Value {
    json!([{
        "Plan": {
            "Node Type": "Query Plan",
            "Total Cost": 0.0,
            "Plan Rows": 0,
            "Plan Width": 0,
            "Output": [text]
        }
    }])
}

#[cfg(test)]
mod tests {
    /// The server, not our reading of a script, keeps a read-only run to one
    /// statement: text the splitter took for one and the server does not stops.
    #[tokio::test]
    #[ignore = "needs PostgreSQL and MySQL: set FLASHDB_TEST_PG and FLASHDB_TEST_MYSQL"]
    async fn a_read_only_run_takes_one_statement_at_a_time() {
        for (variable, driver, port, user) in [
            ("FLASHDB_TEST_PG", Driver::Postgres, 5432, "postgres"),
            ("FLASHDB_TEST_MYSQL", Driver::MySql, 3306, "flash"),
        ] {
            let config = ConnectionConfig {
                id: "one".into(),
                driver,
                host: std::env::var(variable).expect(variable),
                port,
                user: user.into(),
                password: "test".into(),
                database: "shop".into(),
                ..ConnectionConfig::default()
            };
            let mut conn = Conn::open(&config).await.unwrap();
            conn.make_read_only().await.unwrap();
            let smuggled = ["SELECT 1; COMMIT; SELECT 2".to_string()];
            assert!(conn.send_read_only(&smuggled).await.is_err(), "{driver:?}");
        }
    }

    use super::*;

    #[test]
    fn intervals_are_locale_neutral_on_the_wire() {
        let value = decode_duckdb_value(&duckdb::types::ValueRef::Interval {
            months: 14,
            days: 3,
            nanos: 14_706_789_000_000,
        });
        assert_eq!(
            value,
            json!({"__interval": {"months": 14, "days": 3, "micros": 14_706_789_000i64}})
        );
        assert_eq!(
            decode_duckdb_value(&duckdb::types::ValueRef::Interval {
                months: -1,
                days: 0,
                nanos: -3_600_000_000_000,
            }),
            json!({"__interval": {"months": -1, "days": 0, "micros": -3_600_000_000i64}})
        );
    }

    #[test]
    fn mysql_plan_normalization() {
        let raw = json!({
            "query_block": {
                "select_id": 1,
                "cost_info": { "query_cost": "12.50" },
                "nested_loop": [
                    { "table": {
                        "table_name": "customers",
                        "access_type": "ALL",
                        "rows_examined_per_scan": 10,
                        "cost_info": {
                            "read_cost": "1.20",
                            "eval_cost": "0.10",
                            "prefix_cost": "1.30"
                        }
                    }},
                    { "table": {
                        "table_name": "orders",
                        "access_type": "ref",
                        "rows_examined_per_scan": 3,
                        "cost_info": {
                            "read_cost": "2.00",
                            "eval_cost": "0.30",
                            "prefix_cost": "3.60"
                        }
                    }}
                ]
            }
        });
        let plan = normalize_mysql_plan(&raw);
        assert_eq!(plan[0]["Plan"]["Node Type"], json!("Query Block"));
        assert_eq!(plan[0]["Plan"]["Total Cost"], json!(12.5));
        let children = plan[0]["Plan"]["Plans"].as_array().unwrap();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0]["Node Type"], json!("Seq Scan"));
        assert_eq!(children[0]["Relation Name"], json!("customers"));
        assert_eq!(children[1]["Node Type"], json!("Index Scan"));
        assert_eq!(children[1]["Relation Name"], json!("orders"));
    }

    #[test]
    fn duckdb_plan_normalization() {
        let raw = json!({
            "name": "PROJECTION",
            "operator_cardinality": 5,
            "children": [{
                "name": "SEQ_SCAN",
                "operator_cardinality": 5,
                "extra_info": { "Table": "main.items" }
            }]
        });
        let plan = normalize_duckdb_plan(&raw);
        assert_eq!(plan[0]["Plan"]["Node Type"], json!("Projection"));
        assert_eq!(plan[0]["Plan"]["Plan Rows"], json!(5));
        let child = &plan[0]["Plan"]["Plans"][0];
        assert_eq!(child["Node Type"], json!("Seq Scan"));
        assert_eq!(child["Relation Name"], json!("items"));
    }

    #[test]
    fn duckdb_title_casing() {
        assert_eq!(title_case_operator("SEQ_SCAN"), "Seq Scan");
        assert_eq!(title_case_operator("NESTED_LOOP_JOIN"), "Nested Loop Join");
        assert_eq!(title_case_operator("PROJECTION"), "Projection");
        assert_eq!(duckdb_node_type("EXPLAIN"), "Query Plan");
    }

    #[test]
    fn text_plan_fallback() {
        let plan = text_plan_node("Seq Scan on items");
        assert_eq!(plan[0]["Plan"]["Node Type"], json!("Query Plan"));
        assert_eq!(plan[0]["Plan"]["Output"][0], json!("Seq Scan on items"));
    }

    #[tokio::test]
    async fn duckdb_session_end_to_end() {
        let config = ConnectionConfig {
            id: "test".to_string(),
            name: "test".to_string(),
            driver: Driver::DuckDb,
            database: ":memory:".to_string(),
            ..Default::default()
        };
        let conn = Conn::open(&config).await.unwrap();

        conn.run_query("CREATE TABLE items (id INTEGER PRIMARY KEY, name VARCHAR, span INTERVAL)")
            .await
            .unwrap();
        let insert = conn
            .run_query(
                "INSERT INTO items VALUES (1, 'alpha', INTERVAL 1 YEAR), (2, 'beta', INTERVAL 2 DAY)",
            )
            .await
            .unwrap();
        assert_eq!(insert.affected, 2);

        let out = conn
            .run_query("SELECT id, name, span FROM items ORDER BY id")
            .await
            .unwrap();
        assert_eq!(out.rows.len(), 2);
        assert_eq!(out.rows[0]["id"], json!(1));
        assert_eq!(out.rows[0]["name"], json!("alpha"));
        assert_eq!(
            out.rows[0]["span"],
            json!({"__interval": {"months": 12, "days": 0, "micros": 0}})
        );
        assert_eq!(
            out.rows[1]["span"],
            json!({"__interval": {"months": 0, "days": 2, "micros": 0}})
        );

        let schemas = conn.schemas().await.unwrap();
        assert!(schemas.iter().any(|schema| schema == "main"));
        let tables = conn.tables("main").await.unwrap();
        assert!(
            tables
                .iter()
                .any(|table| table["table_name"] == json!("items"))
        );
        let columns = conn.columns("main", "items").await.unwrap();
        assert_eq!(columns.len(), 3);
        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 2);

        let preview = conn
            .preview("main", "items", 1, 1, Some("id"), "ASC", None, None, None)
            .await
            .unwrap();
        assert_eq!(preview.rows.len(), 1);
        assert_eq!(preview.rows[0]["name"], json!("beta"));

        let rollback = conn
            .transaction(&[
                "INSERT INTO items VALUES (3, 'gamma', NULL)".to_string(),
                "SELECT * FROM missing_table".to_string(),
            ])
            .await;
        assert!(rollback.is_err());
        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 2);

        let counts = conn
            .transaction(&[
                "INSERT INTO items VALUES (3, 'gamma', NULL)".to_string(),
                "UPDATE items SET name = 'beta2' WHERE id = 2".to_string(),
            ])
            .await
            .unwrap();
        assert_eq!(counts, vec![1, 1]);
        assert_eq!(conn.count("main", "items", None, None).await.unwrap(), 3);

        let plan = conn.explain("SELECT * FROM items").await.unwrap();
        assert!(plan[0]["Plan"]["Node Type"].is_string());
    }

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

    #[test]
    fn sql_fragment_helpers_reject_stacked_statements() {
        assert_eq!(clause(None).unwrap(), "");
        assert_eq!(where_suffix(None).unwrap(), "");
        assert_eq!(where_suffix(Some("id > 10")).unwrap(), " WHERE id > 10");
        assert!(clause(Some("JOIN t ON t.id = a.id")).is_ok());
        assert!(where_suffix(Some("1=1; DROP TABLE users")).is_err());
        assert!(clause(Some("JOIN t ON 1=1; DELETE FROM users")).is_err());
        assert!(where_suffix(Some("id = 1 -- comment")).is_err());
    }
}
