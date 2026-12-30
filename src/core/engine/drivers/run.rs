//! Running statements and scripts, in pages and in transactions.

use super::clickhouse::{NO_TRANSACTIONS, export_clickhouse, run_clickhouse_script};
use super::duck::{duckdb_transaction, export_duckdb, run_duckdb_async, run_duckdb_statement};
use super::mysql::{
    export_mysql, mysql_transaction, one_mysql_statement, run_mysql_all, run_mysql_locked,
};
use super::postgres::{export_pg, pg_transaction, run_pg, run_pg_all};
use super::sqlite::{export_sqlite, run_sqlite_script, sqlite_transaction};
use super::stop::{on_local_db, on_mysql};
use super::{Conn, ConnKind, Turn, driver_error};
use crate::core::export::RowWriter;
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use crate::core::security::read_only;
use crate::core::sql::paging;
use crate::core::sql::query_guard::{page_query, transaction_after};
use crate::core::sql::quote::string_literal;
use mysql_async::prelude::Queryable;
use std::sync::atomic::Ordering;

/// How many rows of one read a script run loads at a time.
pub const PAGE_ROWS: usize = 1000;

pub const RUNS_ONCE: &str = "This statement may change data, so it is not run again";

/// The page of `statement`, when it may be run again for the next one: a
/// statement that writes (in a `WITH`, say) must run once, whole.
fn page_of(driver: Driver, statement: &str, limit: usize, offset: usize) -> Option<String> {
    (read_only::is_read_only(driver, statement) && !read_only::calls_a_writer(driver, statement))
        .then(|| page_query(driver, statement, limit, offset))
        .flatten()
}

/// `script` cut to its first `limit` rows, when it is one read that can be.
pub fn first_rows(driver: Driver, script: &str, limit: usize) -> Option<String> {
    match crate::core::sql::split::split_sql_statements(driver, script).as_slice() {
        [statement] if driver.is_sql() => page_of(driver, statement, limit, 0),
        _ => None,
    }
}

/// What one statement of a script gave back.
pub struct StatementResult {
    pub output: QueryOutput,
    pub statement: String,
    /// Whether the statement was cut at [`PAGE_ROWS`].
    pub more: bool,
    /// The key columns the statement was ordered by to keep its pages apart.
    pub ordered_by: Option<Vec<String>>,
}

impl Conn {
    /// Runs a statement the app wrote itself, such as the debugger's calls. The
    /// read-only guard judges what a user types; a read-only session is already
    /// read-only at the database, so the statements it runs cannot write.
    pub async fn run_control(&self, sql: &str) -> Result<QueryOutput, String> {
        self.send(sql).await
    }

    /// Runs statements that write and return nothing, in order. PostgreSQL
    /// takes them in one request rather than one request each.
    pub async fn run_batch(&self, statements: &[String]) -> Result<(), String> {
        match &self.inner {
            ConnKind::Postgres(client) if !self.read_only => {
                let mut turn = Turn::take(&self.turn).await;
                turn.start(&self.canceller, &self.tunnel);
                let result = client
                    .batch_execute(&statements.join(";\n"))
                    .await
                    .map_err(driver_error);
                turn.done();
                result
            }
            _ => {
                for statement in statements {
                    self.run_control(statement).await?;
                }
                Ok(())
            }
        }
    }

    pub async fn run_query(&self, sql: &str) -> Result<QueryOutput, String> {
        self.guard(sql)?;
        self.expect_transaction(sql);
        let result = self.send(sql).await;
        // A read-only connection leaves no transaction behind.
        if self.driver().is_sql() && !self.read_only {
            let open =
                transaction_after(self.driver(), sql, self.in_transaction(), result.is_err());
            self.in_transaction.store(open, Ordering::Relaxed);
        }
        result
    }

    /// A run that is stopped never says how it left the session: one that
    /// begins a transaction is taken to have left it open.
    fn expect_transaction(&self, sql: &str) {
        if self.driver().is_sql() && !self.read_only {
            let begins = transaction_after(self.driver(), sql, false, true);
            self.in_transaction.fetch_or(begins, Ordering::Relaxed);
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
                ordered_by: None,
            }]);
        }
        let statements = crate::core::sql::split::split_sql_statements(self.driver(), sql);
        let mut pages = Vec::with_capacity(statements.len());
        // What an earlier statement creates, the catalog cannot show yet.
        let mut created = false;
        for statement in &statements {
            // One row past the page tells whether there are more.
            let mut page = page_of(self.driver(), statement, PAGE_ROWS + 1, 0);
            if page.is_some()
                && self.repeats_could_write()
                && (created || self.may_write(statement).await)
            {
                page = None;
            }
            created |= paging::changes_schema(self.driver(), statement);
            pages.push(page);
        }
        let sent: Vec<String> = pages
            .iter()
            .zip(&statements)
            .map(|(page, statement)| page.as_ref().unwrap_or(statement).clone())
            .collect();
        self.expect_transaction(sql);
        let result = self.send_all(&sent).await;
        if !self.read_only {
            let open =
                transaction_after(self.driver(), sql, self.in_transaction(), result.is_err());
            self.in_transaction.store(open, Ordering::Relaxed);
        }
        let mut results: Vec<StatementResult> = result?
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
                    ordered_by: None,
                }
            })
            .collect();
        for result in results.iter_mut().filter(|result| result.more) {
            self.order_by_key(result).await;
        }
        Ok(results)
    }

    /// Whether a statement run here could reach a function that writes. A
    /// read-only session cannot, and DuckDB has no such functions.
    fn repeats_could_write(&self) -> bool {
        !self.read_only && matches!(self.driver(), Driver::Postgres | Driver::MySql)
    }

    /// The names of the server's accounts and roles, so that they can be kept
    /// from the chat's model; never to be shown to it. Empty where there are
    /// none or the login may not list them.
    pub async fn account_names(&self) -> Vec<String> {
        let lists: &[&str] = match self.driver() {
            // The built-in `pg_…` roles are nobody's account.
            Driver::Postgres => &["SELECT rolname AS name FROM pg_roles WHERE rolname !~ '^pg_'"],
            Driver::MySql => &[
                "SELECT DISTINCT User AS name FROM mysql.user",
                "SELECT DISTINCT SUBSTRING_INDEX(GRANTEE, '@', 1) AS name \
                 FROM information_schema.USER_PRIVILEGES",
            ],
            _ => &[],
        };
        for list in lists {
            if let Ok(output) = self.run_query(list).await {
                return output
                    .rows
                    .iter()
                    .filter_map(|row| row.get("name")?.as_str())
                    .map(|name| name.trim_matches('\'').to_string())
                    .collect();
            }
        }
        Vec::new()
    }

    /// Whether running `statement` may change data through a function of the
    /// database's own. Such a read is run once, whole: a page of it would cut
    /// what it does, and the next page repeat it. Not knowing counts as yes.
    pub async fn may_write(&self, statement: &str) -> bool {
        if !self.repeats_could_write() {
            return false;
        }
        let Some(check) = paging::writer_check(self.driver(), statement) else {
            return false;
        };
        let answer = self.run_query(&check).await;
        !answer.is_ok_and(|output| {
            output
                .rows
                .first()
                .and_then(|row| row.get("writes"))
                .and_then(|writes| writes.as_str())
                == Some("no")
        })
    }

    /// Reads the first page again in primary-key order, for a plain read of one
    /// table that has more pages: without an order, the next ones could repeat
    /// or skip rows. A result that cannot be ordered is left as it came.
    async fn order_by_key(&self, result: &mut StatementResult) {
        let driver = self.driver();
        // Inside a transaction a refused statement would abort it.
        if self.in_transaction() {
            return;
        }
        let Some(source) = paging::plain_read(driver, &result.statement) else {
            return;
        };
        let keys = self.key_of(&source).await;
        let Some(ordered) = source.ordered_by(driver, &keys) else {
            return;
        };
        if let Ok((output, more)) = self.run_page(&ordered, 0).await {
            result.output = output;
            result.more = more;
            result.statement = ordered;
            result.ordered_by = Some(keys);
        }
    }

    /// The primary-key columns of the table `source` reads, if it has a key.
    async fn key_of(&self, source: &paging::Source) -> Vec<String> {
        let driver = self.driver();
        let text = |value: &str| string_literal(driver, value);
        let table = text(&paging::unquoted(
            source.name.last().map(String::as_str).unwrap_or_default(),
        ));
        let schema = match source.name.as_slice() {
            [schema, _] => text(&paging::unquoted(schema)),
            _ => "NULL".to_string(),
        };
        let sql = match driver {
            // The server reads the name as written: its case and search path.
            Driver::Postgres => format!(
                "SELECT a.attname AS name FROM pg_index i JOIN pg_attribute a \
                 ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey) \
                 WHERE i.indisprimary AND i.indrelid = to_regclass({}) \
                 ORDER BY array_position(i.indkey::int2[], a.attnum)",
                text(&source.name.join("."))
            ),
            Driver::MySql => format!(
                "SELECT column_name AS name FROM information_schema.key_column_usage \
                 WHERE constraint_name = 'PRIMARY' AND table_name = {table} \
                 AND table_schema = COALESCE({schema}, DATABASE()) ORDER BY ordinal_position"
            ),
            Driver::DuckDb => format!(
                "SELECT unnest(constraint_column_names) AS name FROM duckdb_constraints() \
                 WHERE constraint_type = 'PRIMARY KEY' AND database_name = current_database() \
                 AND lower(table_name) = lower({table}) \
                 AND lower(schema_name) = lower(COALESCE({schema}, current_schema()))"
            ),
            // SQLite has one schema, `main`, and its key is the columns with `pk` set.
            Driver::Sqlite => {
                format!("SELECT name FROM pragma_table_info({table}) WHERE pk > 0 ORDER BY pk")
            }
            Driver::ClickHouse => format!(
                "SELECT name FROM system.columns WHERE database = COALESCE({schema}, currentDatabase()) \
                 AND table = {table} AND is_in_primary_key = 1"
            ),
            Driver::MongoDb | Driver::Redis => return Vec::new(),
        };
        let Ok(output) = self.run_query(&sql).await else {
            return Vec::new();
        };
        output
            .rows
            .iter()
            .filter_map(|row| row.get("name").and_then(|name| name.as_str()))
            .map(str::to_string)
            .collect()
    }

    /// The page of `statement` that starts after `offset` rows, and whether
    /// another follows.
    pub async fn run_page(
        &self,
        statement: &str,
        offset: usize,
    ) -> Result<(QueryOutput, bool), String> {
        let paged = page_of(self.driver(), statement, PAGE_ROWS + 1, offset)
            .ok_or_else(|| "This statement cannot be paged".to_string())?;
        if self.may_write(statement).await {
            return Err(RUNS_ONCE.to_string());
        }
        self.guard(&paged)?;
        let mut output = self.send(&paged).await?;
        let more = output.rows.len() > PAGE_ROWS;
        output.rows.truncate(PAGE_ROWS);
        Ok((output, more))
    }

    /// Writes every row of one read to `writer`'s file and returns how many
    /// there were.
    pub async fn export_rows(&self, statement: &str, mut writer: RowWriter) -> Result<u64, String> {
        let driver = self.driver();
        if !driver.is_sql() {
            return Err("Read-only runs need a SQL connection".to_string());
        }
        // It runs again, outside what was reviewed on screen: one read only.
        let statements = crate::core::sql::split::split_sql_statements(driver, statement);
        let [statement] = statements.as_slice() else {
            return Err(read_only::REFUSED.to_string());
        };
        let statement = statement.as_str();
        if !read_only::is_read_only(driver, statement) {
            return Err(read_only::REFUSED.to_string());
        }
        let read_only = self.read_only;
        // On a session that can write, nothing else keeps a change from
        // happening a second time.
        if !read_only
            && (read_only::calls_a_writer(driver, statement) || self.may_write(statement).await)
        {
            return Err(RUNS_ONCE.to_string());
        }
        match &self.inner {
            ConnKind::Postgres(client) => {
                let mut turn = Turn::take(&self.turn).await;
                turn.start(&self.canceller, &self.tunnel);
                if read_only {
                    client
                        .batch_execute("ROLLBACK; BEGIN READ ONLY")
                        .await
                        .map_err(driver_error)?;
                }
                let result = export_pg(client, statement, &mut writer).await;
                if read_only {
                    client
                        .batch_execute("ROLLBACK")
                        .await
                        .map_err(driver_error)?;
                }
                turn.done();
                result?;
            }
            ConnKind::MySql(client) => {
                let turn = Turn::take(&self.turn).await;
                let statement = statement.to_string();
                return on_mysql(
                    client,
                    turn,
                    &self.canceller,
                    &self.tunnel,
                    move |mut guard, stopped| async move {
                        one_mysql_statement(&mut guard, &statement).await?;
                        if read_only {
                            guard
                                .query_drop("START TRANSACTION READ ONLY")
                                .await
                                .map_err(driver_error)?;
                        }
                        let result = match stopped.check() {
                            Ok(()) => export_mysql(&mut guard, &statement, &mut writer).await,
                            Err(error) => Err(error),
                        };
                        if read_only {
                            guard.query_drop("ROLLBACK").await.map_err(driver_error)?;
                        }
                        result?;
                        stopped.check()?;
                        writer.finish()
                    },
                )
                .await;
            }
            ConnKind::Sqlite(conn) => {
                let statement = statement.to_string();
                return on_local_db(conn.clone(), &self.canceller, move |guard, run| {
                    let result = run.statement(|| export_sqlite(guard, &statement, &mut writer));
                    result?;
                    writer.finish()
                })
                .await;
            }
            ConnKind::DuckDb(conn) => {
                let statement = statement.to_string();
                return on_local_db(conn.clone(), &self.canceller, move |guard, run| {
                    if read_only {
                        guard
                            .execute_batch("BEGIN TRANSACTION READ ONLY")
                            .map_err(driver_error)?;
                    }
                    let result = run.statement(|| export_duckdb(guard, &statement, &mut writer));
                    if read_only {
                        guard.execute_batch("ROLLBACK").map_err(driver_error)?;
                    }
                    result?;
                    writer.finish()
                })
                .await;
            }
            ConnKind::ClickHouse(session) => {
                export_clickhouse(session, statement, &mut writer).await?;
            }
            ConnKind::Mongo(_) | ConnKind::Redis(_) => {}
        }
        writer.finish()
    }

    async fn send_all(&self, statements: &[String]) -> Result<Vec<QueryOutput>, String> {
        if self.read_only {
            return self.send_read_only(statements).await;
        }
        match &self.inner {
            ConnKind::Postgres(client) => {
                let mut turn = Turn::take(&self.turn).await;
                turn.start(&self.canceller, &self.tunnel);
                let result = run_pg_all(client, statements).await;
                turn.done();
                result
            }
            ConnKind::MySql(client) => {
                let turn = Turn::take(&self.turn).await;
                let statements = statements.to_vec();
                on_mysql(
                    client,
                    turn,
                    &self.canceller,
                    &self.tunnel,
                    move |mut guard, stopped| async move {
                        run_mysql_all(&mut guard, &statements, &stopped).await
                    },
                )
                .await
            }
            ConnKind::Sqlite(conn) => {
                run_sqlite_script(conn.clone(), &self.canceller, statements.to_vec()).await
            }
            // Each statement is its own request; the server refuses writes when the session is read-only.
            ConnKind::ClickHouse(session) => run_clickhouse_script(session, statements).await,
            ConnKind::DuckDb(conn) => {
                let statements = statements.to_vec();
                on_local_db(conn.clone(), &self.canceller, move |guard, run| {
                    statements
                        .iter()
                        .map(|statement| run.statement(|| run_duckdb_statement(guard, statement)))
                        .collect()
                })
                .await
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
                let mut turn = Turn::take(&self.turn).await;
                turn.start(&self.canceller, &self.tunnel);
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
                turn.done();
                Ok(outputs)
            }
            ConnKind::MySql(client) => {
                let turn = Turn::take(&self.turn).await;
                let (statements, read_only) = (statements.to_vec(), self.read_only);
                on_mysql(
                    client,
                    turn,
                    &self.canceller,
                    &self.tunnel,
                    move |mut guard, stopped| async move {
                        let mut outputs = Vec::new();
                        for statement in &statements {
                            if read_only {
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
                            let one = std::slice::from_ref(statement);
                            let result = run_mysql_all(&mut guard, one, &stopped).await;
                            guard.query_drop("ROLLBACK").await.map_err(driver_error)?;
                            outputs.extend(result?);
                        }
                        Ok(outputs)
                    },
                )
                .await
            }
            ConnKind::Sqlite(conn) => {
                // `PRAGMA query_only` set by `make_read_only` keeps the file unwritten.
                run_sqlite_script(conn.clone(), &self.canceller, statements.to_vec()).await
            }
            ConnKind::ClickHouse(session) => run_clickhouse_script(session, statements).await,
            ConnKind::DuckDb(conn) => {
                let statements = statements.to_vec();
                on_local_db(conn.clone(), &self.canceller, move |guard, run| {
                    let mut outputs = Vec::new();
                    for statement in &statements {
                        guard
                            .execute_batch("BEGIN TRANSACTION READ ONLY")
                            .map_err(driver_error)?;
                        let result = run.statement(|| run_duckdb_statement(guard, statement));
                        guard.execute_batch("ROLLBACK").map_err(driver_error)?;
                        outputs.push(result?);
                    }
                    Ok(outputs)
                })
                .await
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
            ConnKind::Postgres(client) => {
                let mut turn = Turn::take(&self.turn).await;
                turn.start(&self.canceller, &self.tunnel);
                let result = run_pg(client, sql).await;
                turn.done();
                result
            }
            ConnKind::MySql(client) => {
                let turn = Turn::take(&self.turn).await;
                let sql = sql.to_string();
                on_mysql(
                    client,
                    turn,
                    &self.canceller,
                    &self.tunnel,
                    move |mut guard, stopped| async move {
                        run_mysql_locked(&mut guard, &sql, &stopped).await
                    },
                )
                .await
            }
            ConnKind::Sqlite(conn) => {
                let statements = crate::core::sql::split::split_sql_statements(Driver::Sqlite, sql);
                let outputs = run_sqlite_script(conn.clone(), &self.canceller, statements).await?;
                Ok(QueryOutput::last_row_output(outputs))
            }
            ConnKind::ClickHouse(session) => {
                let statements =
                    crate::core::sql::split::split_sql_statements(Driver::ClickHouse, sql);
                let outputs = run_clickhouse_script(session, &statements).await?;
                Ok(QueryOutput::last_row_output(outputs))
            }
            ConnKind::DuckDb(conn) => {
                run_duckdb_async(conn.clone(), &self.canceller, sql.to_string()).await
            }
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
            // MongoDB and Redis have no read-only session to ask for, so the
            // names of the commands are the guard.
            if !self.only_reads(sql) {
                return Err(read_only::REFUSED.to_string());
            }
            return self.send(sql).await;
        }
        if !read_only::sql_allowed(self.driver(), sql) {
            return Err(read_only::REFUSED.to_string());
        }
        self.require_no_transaction()?;
        let statements = crate::core::sql::split::split_sql_statements(self.driver(), sql);
        let outputs = self.send_read_only(&statements).await?;
        Ok(QueryOutput::last_row_output(outputs))
    }

    /// What the database has against `statement` before running it: bad
    /// syntax, or a name or a type it does not take. It makes these from the
    /// statement and the catalog, reading no row. `None` when it accepts the
    /// statement, or cannot be asked without running part of it.
    pub async fn refuses(&self, statement: &str) -> Option<String> {
        match &self.inner {
            ConnKind::Postgres(client) => client
                .prepare(statement)
                .await
                .err()
                .filter(|error| error.as_db_error().is_some())
                .map(driver_error),
            ConnKind::MySql(client) => one_mysql_statement(&mut *client.lock().await, statement)
                .await
                .err()
                .filter(|error| error.starts_with("Server error: ")),
            ConnKind::ClickHouse(_) => None,
            ConnKind::Sqlite(conn) => {
                if statement.contains(';') {
                    return None;
                }
                let (conn, statement) = (conn.clone(), statement.to_string());
                let refused = tokio::task::spawn_blocking(move || {
                    let guard = conn.lock().ok()?;
                    guard.prepare(&statement).err().map(driver_error)
                });
                refused
                    .await
                    .ok()?
                    .filter(|error| error.starts_with("near ") || error.starts_with("no such "))
            }
            ConnKind::DuckDb(conn) => {
                // Preparing runs all but the last of the statements DuckDB
                // makes of the text: of a PIVOT it makes several, and a `;`
                // the splitter passed over may be one to DuckDB.
                if statement.contains(';') || statement.to_ascii_lowercase().contains("pivot") {
                    return None;
                }
                let (conn, statement) = (conn.clone(), statement.to_string());
                let refused = tokio::task::spawn_blocking(move || {
                    let guard = conn.lock().ok()?;
                    guard.prepare(&statement).err().map(driver_error)
                });
                refused.await.ok()?.filter(|error| {
                    ["Parser Error", "Binder Error", "Catalog Error"]
                        .iter()
                        .any(|kind| error.starts_with(kind))
                })
            }
            ConnKind::Mongo(_) | ConnKind::Redis(_) => None,
        }
    }

    pub async fn transaction(&self, statements: &[String]) -> Result<Vec<u64>, String> {
        if self.read_only {
            return Err(read_only::REFUSED.to_string());
        }
        self.require_no_transaction()?;
        // Nothing of another tab's goes between the statements of the batch.
        let _turn = Turn::take(&self.turn).await;
        match &self.inner {
            ConnKind::Postgres(client) => pg_transaction(client, statements).await,
            ConnKind::MySql(client) => {
                let mut guard = client.lock().await;
                mysql_transaction(&mut guard, statements).await
            }
            ConnKind::Sqlite(conn) => sqlite_transaction(conn.clone(), statements.to_vec()).await,
            ConnKind::ClickHouse(_) => Err(NO_TRANSACTIONS.to_string()),
            ConnKind::DuckDb(conn) => duckdb_transaction(conn.clone(), statements.to_vec()).await,
            ConnKind::Mongo(session) => session.transaction(statements).await,
            ConnKind::Redis(session) => session.transaction(statements).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::driver::{ConnectionConfig, Driver};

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
}
