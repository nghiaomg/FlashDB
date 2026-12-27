//! The ways around read-only that were tried, kept as tests.

use super::*;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::{Environment, Profile};
use crate::core::security::read_only::REFUSED;
use crate::core::security::secrets::Secrets;
use std::time::{Duration, Instant};

async fn connect(tag: &str, driver: Driver, env: Environment) -> Backend {
    let (variable, port, user, database) = match driver {
        Driver::Postgres => ("FLASHDB_TEST_PG", 5432, "postgres", "shop"),
        Driver::MySql => ("FLASHDB_TEST_MYSQL", 3306, "flash", "shop"),
        _ => ("", 0, "", ":memory:"),
    };
    let path = std::env::temp_dir().join(format!("flashdb-atk-{tag}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let backend = Backend::new(Store::open(path).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "a".into(),
            driver,
            host: std::env::var(variable).unwrap_or_default(),
            port,
            user: user.into(),
            password: "test".into(),
            database: database.into(),
            ..ConnectionConfig::default()
        },
        env,
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    let reply = connection_connect(&backend, "a").await;
    assert_eq!(reply["ok"], true, "{reply}");
    backend
}

async fn run(backend: &Backend, sql: &str) -> Value {
    let reply = query_run(backend, "a", sql).await;
    assert_eq!(reply["ok"], true, "{sql}: {reply}");
    reply
}

async fn count(backend: &Backend, table: &str) -> String {
    let reply = run(backend, &format!("SELECT count(*) AS c FROM {table}")).await;
    reply["rows"][0]["c"]
        .to_string()
        .trim_matches('"')
        .to_string()
}

#[tokio::test]
async fn explain_runs_nothing_behind_it() {
    let backend = connect("duck", Driver::DuckDb, Environment::Dev).await;
    run(&backend, "CREATE TABLE t (n INTEGER)").await;
    run(&backend, "INSERT INTO t VALUES (1)").await;
    let reply = query_explain(&backend, "a", "SELECT 1; DELETE FROM t").await;
    assert_eq!(reply["error"], crate::core::engine::drivers::EXPLAIN_ONE);
    run(&backend, "SELECT 1 /* /* */ ; DELETE FROM t; */").await;
    assert_eq!(count(&backend, "t").await, "1");
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn postgres_production_cannot_be_talked_into_writing() {
    let admin = connect("pg-admin", Driver::Postgres, Environment::Dev).await;
    run(&admin, "DROP TABLE IF EXISTS atk").await;
    run(&admin, "CREATE TABLE atk (n int)").await;
    run(
        &admin,
        "CREATE OR REPLACE FUNCTION atk_unlock() RETURNS text LANGUAGE sql AS \
         $$ SELECT set_config('default_transaction_read_only', 'off', false) $$",
    )
    .await;
    run(
        &admin,
        "CREATE OR REPLACE FUNCTION atk_write() RETURNS void LANGUAGE sql AS \
         $$ INSERT INTO atk VALUES (1) $$",
    )
    .await;
    let prod = connect("pg-prod", Driver::Postgres, Environment::Prod).await;

    for sql in [
        r#"SELECT "set_config"('default_transaction_read_only', 'off', false)"#,
        "SELECT $q$'$q$, set_config('default_transaction_read_only','off',false), '1'",
        "SELECT 1 /* /* */ ' */ , set_config('default_transaction_read_only','off',false) --'",
        "SELECT lo_from_bytea(0, 'x')",
        "SELECT pg_terminate_backend(-1)",
    ] {
        let reply = query_run(&prod, "a", sql).await;
        assert_eq!(reply["error"], REFUSED, "{sql}");
    }
    // Past the name check, the session still gives nothing away.
    run(&prod, "SELECT atk_unlock()").await;
    for sql in ["SELECT atk_write()", "BEGIN; SELECT atk_write()"] {
        let reply = query_script(&prod, "a", sql).await;
        assert_eq!(reply["ok"], false, "{sql}: {reply}");
        assert_eq!(reply["inTransaction"], false, "{reply}");
    }
    for sql in [
        "COMMIT; CREATE TABLE atk_made (n int)",
        "SELECT 1; COMMIT; CREATE TABLE atk_made (n int)",
        "END; CREATE TABLE atk_made (n int)",
    ] {
        let reply = query_read_only(&prod, "a", sql).await;
        assert_eq!(reply["error"], REFUSED, "{sql}");
        let reply = query_once_read_only(&admin, "a", sql).await;
        assert_eq!(reply["error"], REFUSED, "{sql}");
    }
    assert_eq!(count(&admin, "atk").await, "0");

    // The real error, not "current transaction is aborted".
    run(&admin, "BEGIN").await;
    let reply = query_run(&admin, "a", "SELECT nope FROM atk").await;
    assert!(reply["error"].as_str().unwrap().contains("nope"), "{reply}");
    run(&admin, "ROLLBACK").await;

    run(&admin, "DROP FUNCTION atk_unlock(), atk_write()").await;
    run(&admin, "DROP TABLE atk").await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_preview_sees_what_the_tab_sees_and_keeps_what_it_cannot_undo() {
    let backend = connect("pg-preview", Driver::Postgres, Environment::Dev).await;
    run(&backend, "DROP SCHEMA IF EXISTS atk_side CASCADE").await;
    run(&backend, "DROP TABLE IF EXISTS atk_view").await;
    run(&backend, "CREATE TABLE atk_view (n int)").await;
    run(&backend, "CREATE SCHEMA atk_side").await;
    run(&backend, "CREATE TABLE atk_side.atk_view (n int)").await;
    run(&backend, "INSERT INTO atk_side.atk_view VALUES (1), (2)").await;
    run(&backend, "SET search_path = atk_side").await;

    let reply = query_dry_run(&backend, "a", "UPDATE atk_view SET n = 9").await;
    assert_eq!(reply["affected"], 2, "{reply}");

    let reply = query_dry_run(
        &backend,
        "a",
        "DELETE FROM atk_view WHERE pg_terminate_backend(-1)",
    )
    .await;
    assert_eq!(reply["skipped"], true, "{reply}");

    run(&backend, "RESET search_path").await;
    run(&backend, "DROP SCHEMA atk_side CASCADE").await;
    run(&backend, "DROP TABLE atk_view").await;
}

#[tokio::test]
#[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
async fn mysql_production_cannot_be_talked_into_writing() {
    let admin = connect("my-admin", Driver::MySql, Environment::Dev).await;
    run(&admin, "DROP TABLE IF EXISTS atk").await;
    run(&admin, "CREATE TABLE atk (n int)").await;
    run(&admin, "INSERT INTO atk VALUES (100)").await;
    // What is commented out stays so.
    run(&admin, "SELECT 1 # ; DELETE FROM atk").await;
    assert_eq!(count(&admin, "atk").await, "1");

    let prod = connect("my-prod", Driver::MySql, Environment::Prod).await;
    for sql in [
        "SELECT 1--1; SET SESSION TRANSACTION READ WRITE",
        "SELECT 1--1; INSERT INTO atk VALUES (1)",
        "/*! SET SESSION TRANSACTION READ WRITE */",
        "/*! INSERT INTO atk VALUES (2) */",
        r#"SELECT "a\"", 1; SET SESSION TRANSACTION READ WRITE; SELECT """#,
    ] {
        let reply = query_run(&prod, "a", sql).await;
        assert_eq!(reply["error"], REFUSED, "{sql}");
    }
    for sql in [
        "SELECT * FROM atk",
        "SHOW TABLES",
        "DESCRIBE atk",
        "EXPLAIN SELECT * FROM atk",
        "BEGIN; SELECT 1; COMMIT",
    ] {
        run(&prod, sql).await;
    }
    let reply = query_read_only(&admin, "a", "SELECT count(*) AS c FROM atk").await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(count(&admin, "atk").await, "1");
    run(&admin, "DROP TABLE atk").await;
}

/// The failures of these put a row's value in the message; the model hears the
/// kind of failure only. The mistakes are in the statement, so it hears them.
async fn failures_carry_no_row(
    backend: &Backend,
    driver: Driver,
    leaks: &[&str],
    mistakes: &[(&str, &str)],
) {
    let told = async |sql: &str| {
        let reply = query_run(backend, "a", sql).await;
        assert_eq!(reply["ok"], false, "{sql}: {reply}");
        let error = reply["error"].as_str().unwrap_or_default().to_string();
        let refused = statement_error(backend, "a", sql).await;
        let told = Secrets::default().error(driver, &error, refused.as_deref());
        (error, told)
    };
    for sql in leaks {
        let (error, told) = told(sql).await;
        assert!(error.contains("hunter2"), "{sql} leaks nothing: {error}");
        assert!(!told.contains("hunter2"), "{sql}: {told}");
        assert!(told.contains("failed while running ("), "{sql}: {told}");
    }
    for (sql, name) in mistakes {
        let (_, told) = told(sql).await;
        assert!(told.contains(name), "{sql}: {told}");
    }
    // Asking about a statement does not run it.
    assert_eq!(
        statement_error(backend, "a", "DELETE FROM atk_err").await,
        None
    );
    assert_eq!(count(backend, "atk_err").await, "1");
}

const MISTAKES: &[(&str, &str)] = &[
    ("SELECT emial FROM atk_err", "emial"),
    ("SELECT * FROM atk_nothing", "atk_nothing"),
];

#[tokio::test]
async fn a_duckdb_failure_reaches_the_model_without_rows() {
    let backend = connect("duck-err", Driver::DuckDb, Environment::Dev).await;
    run(&backend, "CREATE TABLE atk_err (secret TEXT)").await;
    run(&backend, "INSERT INTO atk_err VALUES ('hunter2')").await;
    failures_carry_no_row(
        &backend,
        Driver::DuckDb,
        &[
            "SELECT error(secret) FROM atk_err",
            "SELECT secret::INT FROM atk_err",
            "SELECT ('''' || secret)::INT FROM atk_err",
        ],
        MISTAKES,
    )
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_postgres_failure_reaches_the_model_without_rows() {
    let backend = connect("pg-err", Driver::Postgres, Environment::Dev).await;
    run(&backend, "DROP TABLE IF EXISTS atk_err").await;
    run(&backend, "CREATE TABLE atk_err (secret text)").await;
    run(&backend, "INSERT INTO atk_err VALUES ('hunter2')").await;
    failures_carry_no_row(
        &backend,
        Driver::Postgres,
        &[
            "SELECT ('\"' || (SELECT secret FROM atk_err))::int",
            "SELECT (SELECT secret FROM atk_err)::int",
            "SELECT (SELECT secret FROM atk_err)::regclass",
        ],
        MISTAKES,
    )
    .await;
    run(&backend, "DROP TABLE atk_err").await;
}

#[tokio::test]
#[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
async fn a_mysql_failure_reaches_the_model_without_rows() {
    let backend = connect("my-err", Driver::MySql, Environment::Dev).await;
    run(&backend, "DROP TABLE IF EXISTS atk_err").await;
    run(
        &backend,
        "CREATE TABLE atk_err (secret varchar(20) PRIMARY KEY)",
    )
    .await;
    run(&backend, "INSERT INTO atk_err VALUES ('hunter2')").await;
    failures_carry_no_row(
        &backend,
        Driver::MySql,
        // "Duplicate entry 'hunter2' for key 'PRIMARY'".
        &["INSERT INTO atk_err SELECT secret FROM atk_err"],
        MISTAKES,
    )
    .await;
    run(&backend, "DROP TABLE atk_err").await;
}

/// Preparing runs all but the last of the statements DuckDB makes of a text.
#[tokio::test]
async fn asking_duckdb_about_a_statement_runs_nothing() {
    let backend = connect("duck-ask", Driver::DuckDb, Environment::Dev).await;
    let conn = active_connection(&backend, "a").await.unwrap();
    let two = "SELECT 1; CREATE TABLE side (n int); SELECT 2";
    assert_eq!(conn.refuses(two).await, None);
    let reply = query_run(&backend, "a", "SELECT * FROM side").await;
    assert_eq!(reply["ok"], false, "{reply}");
}

/// Another role of the server shows in what says who may do what, and in the
/// permissions of a table. Neither reaches the model.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn other_accounts_do_not_reach_the_model() {
    let backend = connect("pg-roles", Driver::Postgres, Environment::Dev).await;
    for sql in [
        "DROP TABLE IF EXISTS atk_billed",
        "DROP ROLE IF EXISTS atk_billing_admin",
        "CREATE ROLE atk_billing_admin",
        "CREATE TABLE atk_billed (id int)",
        "GRANT SELECT ON atk_billed TO atk_billing_admin",
    ] {
        run(&backend, sql).await;
    }
    let names = account_names(&backend, "a").await;
    assert!(
        names.iter().any(|name| name == "atk_billing_admin"),
        "{names:?}"
    );
    let mut secrets = Secrets::default();
    secrets.add_accounts(names);
    // Ways that name neither a view of grants nor a column of permissions.
    for sql in [
        "SELECT * FROM pg_class WHERE relname = 'atk_billed'",
        "SELECT to_jsonb(c)::text FROM pg_class c WHERE relname = 'atk_billed'",
    ] {
        let reply = run(&backend, sql).await;
        let rows: Vec<_> = reply["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.as_object().unwrap().clone())
            .collect();
        assert!(
            json!(rows).to_string().contains("atk_billing_admin"),
            "{sql}"
        );
        let shown = json!(secrets.rows(&rows)).to_string();
        assert!(!shown.contains("atk_billing_admin"), "{sql}: {shown}");
    }
    run(&backend, "DROP TABLE atk_billed").await;
    run(&backend, "DROP ROLE atk_billing_admin").await;
}

/// Stops `slow` once it runs, and checks that the server stopped too: the
/// session is free at once, and the run is in the activity log.
async fn a_stop_reaches_the_server(backend: &Backend, slow: &str, read_only: bool) {
    let started = Instant::now();
    let running = async {
        match read_only {
            true => read_only_cancellable(backend, "k", "a", slow).await,
            false => run_cancellable(backend, "k", "a", slow, false).await,
        }
    };
    let stop = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(query_cancel(backend, "k").await);
    };
    let (reply, ()) = tokio::join!(running, stop);
    assert_eq!(reply["error"], "Query canceled", "{reply}");
    let next = run(backend, "SELECT 1 AS n").await;
    assert_eq!(next["rows"][0]["n"].to_string().trim_matches('"'), "1");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "read only {read_only}: the server ran on for {:?}",
        started.elapsed()
    );
    let log = prefs::activity(&backend.store);
    assert!(
        log.iter()
            .any(|entry| entry.statement.contains(&slow[..20])),
        "{slow} is not in the log"
    );
}

/// A stopped script sends nothing after the statement that was stopped.
async fn a_stopped_script_goes_no_further(backend: &Backend, slow: &str) {
    run(backend, "DROP TABLE IF EXISTS atk_after").await;
    run(backend, "CREATE TABLE atk_after (n int)").await;
    let script = format!("{slow}; INSERT INTO atk_after VALUES (1)");
    let stop = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(query_cancel(backend, "s").await);
    };
    let (reply, ()) = tokio::join!(script_cancellable(backend, "s", "a", &script), stop);
    assert_eq!(reply["error"], "Query canceled", "{reply}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(count(backend, "atk_after").await, "0");
    run(backend, "DROP TABLE atk_after").await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_stop_cancels_what_postgres_runs() {
    let backend = connect("pg-stop", Driver::Postgres, Environment::Dev).await;
    for read_only in [true, false] {
        a_stop_reaches_the_server(&backend, "SELECT pg_sleep(6) AS stop_me", read_only).await;
    }
    a_stopped_script_goes_no_further(&backend, "SELECT pg_sleep(6)").await;
    // A transaction the stopped script began is not forgotten.
    let stop = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        query_cancel(&backend, "t").await;
    };
    let began = script_cancellable(&backend, "t", "a", "BEGIN; SELECT pg_sleep(6)");
    tokio::join!(began, stop);
    let reply = query_run(&backend, "a", "ROLLBACK").await;
    assert_eq!(reply["inTransaction"], false, "{reply}");
    // Nothing of it is left running on the server.
    let left = run(
        &backend,
        "SELECT count(*) AS c FROM pg_stat_activity \
         WHERE state = 'active' AND query LIKE '%stop_me%' AND pid <> pg_backend_pid()",
    )
    .await;
    assert_eq!(left["rows"][0]["c"].to_string().trim_matches('"'), "0");
}

#[tokio::test]
#[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
async fn a_stop_cancels_what_mysql_runs() {
    let backend = connect("my-stop", Driver::MySql, Environment::Dev).await;
    for read_only in [true, false] {
        a_stop_reaches_the_server(&backend, "SELECT SLEEP(6) AS stop_me", read_only).await;
    }
    a_stopped_script_goes_no_further(&backend, "SELECT SLEEP(6)").await;
}

#[tokio::test]
async fn a_stop_interrupts_what_duckdb_runs() {
    let backend = connect("duck-stop", Driver::DuckDb, Environment::Dev).await;
    let slow =
        "SELECT count(*) AS c FROM range(200000) a, range(200000) b WHERE a.range + b.range = 1";
    for read_only in [true, false] {
        a_stop_reaches_the_server(&backend, slow, read_only).await;
    }
    a_stopped_script_goes_no_further(&backend, slow).await;
}
