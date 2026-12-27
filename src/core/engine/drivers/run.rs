//! Running statements and scripts, in pages and in transactions.

use super::duck::{duckdb_transaction, run_duckdb_all, run_duckdb_async, run_duckdb_statement};
use super::mysql::{mysql_transaction, one_mysql_statement, run_mysql_all, run_mysql_locked};
use super::postgres::{pg_transaction, run_pg, run_pg_all};
use super::{Conn, ConnKind, driver_error};
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use crate::core::security::read_only;
use crate::core::sql::query_guard::{page_query, transaction_after};
use mysql_async::prelude::Queryable;
use std::sync::atomic::Ordering;

/// How many rows of one read a script run loads at a time.
pub const PAGE_ROWS: usize = 1000;

/// The page of `statement`, when it may be run again for the next one: a
/// statement that writes (in a `WITH`, say) must run once, whole.
fn page_of(driver: Driver, statement: &str, limit: usize, offset: usize) -> Option<String> {
    read_only::is_read_only(driver, statement)
        .then(|| page_query(driver, statement, limit, offset))
        .flatten()
}

/// What one statement of a script gave back.
pub struct StatementResult {
    pub output: QueryOutput,
    pub statement: String,
    /// Whether the statement was cut at [`PAGE_ROWS`].
    pub more: bool,
}

impl Conn {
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
            .map(|statement| page_of(self.driver(), statement, PAGE_ROWS + 1, 0))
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
        let paged = page_of(self.driver(), statement, PAGE_ROWS + 1, offset)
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
