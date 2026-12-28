//! Trying a change out and taking it back.

use super::clickhouse::NO_TRANSACTIONS;
use super::duck::run_duckdb;
use super::mysql::{one_mysql_statement, run_mysql_locked};
use super::postgres::run_pg;
use super::sqlite::run_sqlite_statement;
use super::stop::Stopped;
use super::{Conn, ConnKind, driver_error};
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use crate::core::sql::dialect::string_literal;
use crate::core::sql::dry_run::Plan;
use mysql_async::prelude::Queryable;
use serde_json::Value;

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

impl Conn {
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
                        Some(run_mysql_locked(&mut guard, select, &Stopped::default()).await?)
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
                let done = run_mysql_locked(&mut guard, statement, &Stopped::default()).await;
                guard.query_drop("ROLLBACK").await.map_err(driver_error)?;
                Ok(DryRun::new(before, done?))
            }
            ConnKind::ClickHouse(_) => Err(NO_TRANSACTIONS.to_string()),
            ConnKind::Sqlite(conn) => {
                let (conn, statement) = (conn.clone(), statement.to_string());
                let select = select.map(str::to_string);
                tokio::task::spawn_blocking(move || {
                    let guard = conn.lock().map_err(|e| driver_error(e.to_string()))?;
                    guard.execute_batch("BEGIN").map_err(driver_error)?;
                    let result = (|| {
                        let before = match &select {
                            Some(select) => Some(run_sqlite_statement(&guard, select)?),
                            None => None,
                        };
                        let done = run_sqlite_statement(&guard, &statement)?;
                        Ok::<_, String>(DryRun::new(before, done))
                    })();
                    guard.execute_batch("ROLLBACK").map_err(driver_error)?;
                    result
                })
                .await
                .map_err(driver_error)?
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
}
