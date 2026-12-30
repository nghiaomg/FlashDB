//! What a read-only connection refuses, against real databases.

use super::*;
use crate::core::engine::drivers::RUNS_ONCE;
use crate::core::export::FileFormat;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::{Environment, Profile};
use mysql_async::prelude::Queryable as _;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// A production profile connects read-only, and the database agrees.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn production_connections_refuse_writes() {
    let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
    let path = std::env::temp_dir().join(format!("flashdb-ro-{}.json", std::process::id()));
    let backend = Backend::new(Store::open(path.clone()).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "ro".into(),
            driver: Driver::Postgres,
            host,
            port: 5432,
            database: "shop".into(),
            user: "postgres".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
        env: Environment::Prod,
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "ro").await["ok"], true);

    let read = query_run(&backend, "ro", "SELECT 1 AS one").await;
    assert_eq!(read["ok"], true, "{read}");
    for sql in [
        "CREATE TABLE ro_probe (id int)",
        "SELECT 1; DELETE FROM users",
    ] {
        let reply = query_run(&backend, "ro", sql).await;
        assert_eq!(
            reply["error"],
            crate::core::security::read_only::REFUSED,
            "{sql}"
        );
    }
    let reply = query_transaction(&backend, "ro", &["DELETE FROM users".to_string()]).await;
    assert_eq!(reply["error"], crate::core::security::read_only::REFUSED);
    // Large objects are written by functions, which are refused too.
    let reply = query_run(&backend, "ro", "SELECT lo_create(0)").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"].as_str().unwrap().contains("read-only"),
        "{reply}"
    );
    let _ = std::fs::remove_file(path);
}

/// A script's own `BEGIN` stays open until a later run ends it.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn an_open_transaction_is_reported_and_protected() {
    let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
    let path = std::env::temp_dir().join(format!("flashdb-tx-{}.json", std::process::id()));
    let backend = Backend::new(Store::open(path.clone()).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "tx".into(),
            driver: Driver::Postgres,
            host,
            port: 5432,
            database: "shop".into(),
            user: "postgres".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "tx").await["ok"], true);

    let begun = query_run(&backend, "tx", "BEGIN").await;
    assert_eq!(begun["inTransaction"], true, "{begun}");
    // A form's own batch would commit what the user has not.
    let batch = query_transaction(&backend, "tx", &["SELECT 1".to_string()]).await;
    assert_eq!(
        batch["error"],
        crate::core::engine::drivers::OPEN_TRANSACTION
    );
    let ended = query_run(&backend, "tx", "ROLLBACK").await;
    assert_eq!(ended["inTransaction"], false, "{ended}");
    let _ = std::fs::remove_file(path);
}

/// Every statement answers, and a long read arrives a page at a time.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_script_keeps_every_result_and_pages_long_reads() {
    let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
    let path = std::env::temp_dir().join(format!("flashdb-page-{}.json", std::process::id()));
    let backend = Backend::new(Store::open(path.clone()).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "page".into(),
            driver: Driver::Postgres,
            host,
            port: 5432,
            database: "shop".into(),
            user: "postgres".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "page").await["ok"], true);

    let series = "SELECT n FROM generate_series(1, 2500) n";
    let reply = query_script(&backend, "page", &format!("SELECT 1; {series};")).await;
    let results = reply["results"].as_array().expect("results");
    assert_eq!(results.len(), 2, "{reply}");
    assert_eq!(results[0]["more"], false);
    assert_eq!(results[1]["rowCount"], 1000);
    assert_eq!(results[1]["more"], true);

    let statement = results[1]["statement"].as_str().unwrap().to_string();
    let last = query_page(&backend, "page", &statement, 2000).await;
    assert_eq!(last["rowCount"], 500, "{last}");
    assert_eq!(last["more"], false);

    // A read of one table is paged in key order, wherever its rows lie.
    let table = format!("flashdb_keyed_{}", std::process::id());
    for sql in [
        format!("CREATE TABLE {table} (\"Id\" int PRIMARY KEY, note text)"),
        format!("INSERT INTO {table} SELECT n, 'a' FROM generate_series(1, 1500) n"),
        // Updated rows move to the end of the table.
        format!("UPDATE {table} SET note = 'b' WHERE \"Id\" <= 10"),
    ] {
        assert_eq!(query_run(&backend, "page", &sql).await["ok"], true, "{sql}");
    }
    let read = format!("SELECT * FROM public.{table} t WHERE note <> 'x';");
    let reply = query_script(&backend, "page", &read).await;
    let result = &reply["results"][0];
    assert_eq!(
        result["orderedBy"],
        json!(["Id"]),
        "{}",
        result["statement"]
    );
    assert_eq!(result["rows"][0]["Id"], 1);
    let statement = result["statement"].as_str().unwrap().to_string();
    let last = query_page(&backend, "page", &statement, 1000).await;
    assert_eq!(last["rows"][0]["Id"], 1001, "{last}");
    query_run(&backend, "page", &format!("DROP TABLE {table}")).await;
    let _ = std::fs::remove_file(path);
}

/// Loading more runs a statement again, so one that writes is never paged.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_statement_that_writes_is_not_run_again_for_a_page() {
    let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
    let path = std::env::temp_dir().join(format!("flashdb-again-{}.json", std::process::id()));
    let backend = Backend::new(Store::open(path.clone()).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "again".into(),
            driver: Driver::Postgres,
            host,
            port: 5432,
            database: "shop".into(),
            user: "postgres".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "again").await["ok"], true);
    let table = format!("flashdb_again_{}", std::process::id());
    let made = query_run(&backend, "again", &format!("CREATE TABLE {table} (n int)")).await;
    assert_eq!(made["ok"], true, "{made}");

    let adds = format!(
        "WITH added AS (INSERT INTO {table} SELECT generate_series(1, 1500) RETURNING n) \
         SELECT n FROM added"
    );
    let reply = query_script(&backend, "again", &adds).await;
    let result = &reply["results"][0];
    // Everything at once: there is no second page to ask for.
    assert_eq!(result["rowCount"], 1500, "{reply}");
    assert_eq!(result["more"], false, "{reply}");
    let count = query_run(
        &backend,
        "again",
        &format!("SELECT count(*) AS c FROM {table}"),
    )
    .await;
    query_run(&backend, "again", &format!("DROP TABLE {table}")).await;
    // A bigint comes back as text, so that no digit is lost.
    assert_eq!(count["rows"][0]["c"], "1500", "{count}");
    let _ = std::fs::remove_file(path);
}

/// Ordering a paged read by its key works where the catalog is DuckDB's.
#[tokio::test]
async fn a_long_duckdb_read_is_paged_in_key_order() {
    let directory = std::env::temp_dir().join(format!("flashdb-keyed-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    keyed_paging(
        &backend,
        ConnectionConfig {
            id: "keyed".into(),
            driver: Driver::DuckDb,
            database: ":memory:".into(),
            ..ConnectionConfig::default()
        },
    )
    .await;
}

/// The same on MySQL, which spells the catalog and the quotes its own way.
#[tokio::test]
#[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
async fn a_long_mysql_read_is_paged_in_key_order() {
    let host = std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL");
    let directory = std::env::temp_dir().join(format!("flashdb-keyed-my-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    keyed_paging(
        &backend,
        ConnectionConfig {
            id: "keyed".into(),
            driver: Driver::MySql,
            host,
            port: 3306,
            database: "shop".into(),
            user: "flash".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
    )
    .await;
}

/// And PostgreSQL through the same steps.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_long_postgres_read_is_paged_in_key_order() {
    let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
    let directory = std::env::temp_dir().join(format!("flashdb-keyed-pg-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    keyed_paging(
        &backend,
        ConnectionConfig {
            id: "keyed".into(),
            driver: Driver::Postgres,
            host,
            port: 5432,
            database: "shop".into(),
            user: "postgres".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
    )
    .await;
}

/// Fills a keyed table from the last key down, reads it in two pages, then
/// writes all of it to a file.
async fn keyed_paging(backend: &Backend, config: ConnectionConfig) {
    let rows: Vec<String> = (1..=1500).rev().map(|n| format!("({n})")).collect();
    let fill = format!("INSERT INTO flashdb_keyed VALUES {}", rows.join(","));
    let id = config.id.clone();
    let config_driver = config.driver;
    let profile = Profile {
        config,
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(backend, &id).await["ok"], true);
    for sql in [
        "DROP TABLE IF EXISTS flashdb_keyed",
        "CREATE TABLE flashdb_keyed (id INTEGER PRIMARY KEY)",
        &fill,
    ] {
        let reply = query_run(backend, &id, sql).await;
        assert_eq!(reply["ok"], true, "{reply}");
    }
    let reply = query_script(backend, &id, "SELECT * FROM flashdb_keyed").await;
    let result = &reply["results"][0];
    assert_eq!(
        result["orderedBy"],
        json!(["id"]),
        "{}",
        result["statement"]
    );
    // MySQL answers in text.
    let number = |value: &Value| value.to_string().trim_matches('"').to_string();
    assert_eq!(number(&result["rows"][0]["id"]), "1");
    let statement = result["statement"].as_str().unwrap().to_string();
    let last = query_page(backend, &id, &statement, 1000).await;
    assert_eq!(number(&last["rows"][0]["id"]), "1001", "{last}");
    assert_eq!(last["rowCount"], 500);

    // Everything, not the page on screen.
    let path = std::env::temp_dir().join(format!(
        "flashdb-all-{}-{:?}.csv",
        std::process::id(),
        config_driver
    ));
    let export = async |sql: &str| {
        let format = FileFormat::Csv;
        let rows = ExportRows::query(sql);
        query_export(
            backend,
            "e",
            &id,
            &rows,
            path.clone(),
            format,
            &ExportProgress::default(),
        )
        .await
    };
    let reply = export(&statement).await;
    assert_eq!(reply["rows"], 1500, "{reply}");
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!((lines.len(), lines[0]), (1501, "id"));
    assert_eq!((lines[1], lines[1500]), ("1", "1500"));
    std::fs::remove_file(&path).unwrap();

    // An export runs its statement again, so it takes one read and no more.
    for sql in [
        "DELETE FROM flashdb_keyed",
        "SELECT 1; DELETE FROM flashdb_keyed",
    ] {
        let reply = export(sql).await;
        assert_eq!(reply["ok"], false, "{sql}: {reply}");
        assert!(!path.exists(), "{sql}");
    }
    let reply = export("SELECT * FROM no_such_table").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!path.exists());
    let count = query_run(backend, &id, "SELECT count(*) AS c FROM flashdb_keyed").await;
    assert_eq!(number(&count["rows"][0]["c"]), "1500");
    query_run(backend, &id, "DROP TABLE flashdb_keyed").await;
}

/// Canceling stops the reading of rows part way and leaves no file.
#[tokio::test]
async fn a_canceled_export_leaves_no_file() {
    let directory = std::env::temp_dir().join(format!("flashdb-stop-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "stop".into(),
            driver: Driver::DuckDb,
            database: ":memory:".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "stop").await["ok"], true);
    let (path, part) = (directory.join("big.csv"), directory.join("big.csv.part"));
    let progress = ExportProgress::default();
    let rows = ExportRows::query("SELECT * FROM generate_series(1, 5000000) t(n)");
    let export = query_export(
        &backend,
        "e",
        "stop",
        &rows,
        path.clone(),
        FileFormat::Csv,
        &progress,
    );
    let cancel = async {
        while progress.written.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(query_cancel(&backend, "e").await);
    };
    let (reply, ()) = tokio::join!(export, cancel);
    assert_eq!(reply["error"], "Query canceled", "{reply}");
    for _ in 0..500 {
        if !part.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!part.exists() && !path.exists());
    assert!(progress.written.load(Ordering::Relaxed) < 5_000_000);
    let _ = std::fs::remove_dir_all(directory);
}

/// A whole-table export counts its rows before the first is written, so the
/// progress bar has their total from the start.
#[tokio::test]
async fn a_table_export_counts_its_rows_first() {
    let directory = std::env::temp_dir().join(format!("flashdb-count-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "count".into(),
            driver: Driver::DuckDb,
            database: ":memory:".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "count").await["ok"], true);
    let created = query_run(
        &backend,
        "count",
        "CREATE TABLE counted AS SELECT range AS n FROM range(1500)",
    )
    .await;
    assert_eq!(created["ok"], true, "{created}");
    let table = PreviewRequest {
        schema: "main".into(),
        table: "counted".into(),
        ..PreviewRequest::default()
    };
    let rows = ExportRows::table("SELECT * FROM counted", table);
    let progress = ExportProgress::default();
    let path = directory.join("counted.csv");
    let reply = query_export(
        &backend,
        "e",
        "count",
        &rows,
        path.clone(),
        FileFormat::Csv,
        &progress,
    )
    .await;
    assert_eq!(reply["rows"], 1500, "{reply}");
    assert_eq!(progress.total.load(Ordering::Relaxed), 1500);
    assert_eq!(progress.written.load(Ordering::Relaxed), 1500);
    let _ = std::fs::remove_dir_all(directory);
}

/// A whole-table export writes only the rows and columns the grid shows. It
/// still reads every row of the table, so its progress reaches the total.
#[tokio::test]
async fn a_table_export_follows_the_grid_view() {
    use crate::core::grid_filter::{ColumnFilter, GridView};
    let directory = std::env::temp_dir().join(format!("flashdb-table-view-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "view".into(),
            driver: Driver::DuckDb,
            database: ":memory:".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "view").await["ok"], true);
    let created = query_run(
        &backend,
        "view",
        "CREATE TABLE viewed AS SELECT range AS n, 'x' || range AS label FROM range(1500)",
    )
    .await;
    assert_eq!(created["ok"], true, "{created}");
    let table = PreviewRequest {
        schema: "main".into(),
        table: "viewed".into(),
        ..PreviewRequest::default()
    };
    // Only the label is shown, and only the rows whose n has a 7 in it.
    let view = GridView {
        shown: vec!["label".into()],
        text: String::new(),
        columns: vec![ColumnFilter {
            column: "n".into(),
            text: "7".into(),
        }],
        any_column: false,
    };
    let rows = ExportRows::table("SELECT * FROM viewed", table).with_view(view);
    let progress = ExportProgress::default();
    let path = directory.join("viewed.csv");
    let reply = query_export(
        &backend,
        "v",
        "view",
        &rows,
        path.clone(),
        FileFormat::Csv,
        &progress,
    )
    .await;
    let kept = (0..1500).filter(|n| n.to_string().contains('7')).count();
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_dir_all(directory);
    assert_eq!(reply["rows"], kept, "{reply}");
    assert_eq!(progress.total.load(Ordering::Relaxed), 1500);
    assert_eq!(progress.written.load(Ordering::Relaxed), 1500);
    assert_eq!(text.lines().next(), Some("label"), "{text}");
    assert_eq!(text.lines().count(), kept + 1, "{text}");
    assert!(text.lines().any(|line| line == "x7"), "{text}");
    assert!(!text.lines().any(|line| line == "x8"), "{text}");
}

/// The preview shows old and new values, and nothing is written.
#[tokio::test]
async fn a_dry_run_previews_and_writes_nothing() {
    let directory = std::env::temp_dir().join(format!("flashdb-dry-{}", std::process::id()));
    let backend = Backend::new(Store::open(directory.join("flashdb.json")).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "dry".into(),
            driver: Driver::DuckDb,
            database: ":memory:".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    let opened = connection_connect(&backend, "dry").await;
    assert_eq!(opened["ok"], true, "{opened}");
    for sql in [
        "CREATE TABLE posts (id INTEGER, publish BOOLEAN)",
        "INSERT INTO posts VALUES (1, false), (2, true)",
    ] {
        assert_eq!(query_run(&backend, "dry", sql).await["ok"], true);
    }

    let reply = query_dry_run(&backend, "dry", "UPDATE posts SET publish = true").await;
    assert_eq!(reply["affected"], 2, "{reply}");
    assert_eq!(reply["rows"][0]["publish"], "false → true");
    let after = query_run(&backend, "dry", "SELECT publish FROM posts ORDER BY id").await;
    assert_eq!(after["rows"][0]["publish"], false, "{after}");
    let _ = std::fs::remove_dir_all(directory);
}

/// MySQL rolls back InnoDB only: any other table is never touched.
#[tokio::test]
#[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
async fn a_mysql_dry_run_leaves_every_table_as_it_was() {
    let host = std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL");
    let path = std::env::temp_dir().join(format!("flashdb-drym-{}.json", std::process::id()));
    let backend = Backend::new(Store::open(path.clone()).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "my".into(),
            driver: Driver::MySql,
            host,
            port: 3306,
            database: "shop".into(),
            user: "flash".into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "my").await["ok"], true);

    for (engine, affected) in [("InnoDB", json!(1)), ("MyISAM", Value::Null)] {
        for sql in [
            "DROP TABLE IF EXISTS dry_run",
            &format!("CREATE TABLE dry_run (id INT, n INT) ENGINE={engine}"),
            "INSERT INTO dry_run VALUES (1, 1)",
        ] {
            let reply = query_run(&backend, "my", sql).await;
            assert_eq!(reply["ok"], true, "{reply}");
        }
        let reply = query_dry_run(&backend, "my", "UPDATE dry_run SET n = 2").await;
        assert_eq!(reply["affected"], affected, "{reply}");
        assert_eq!(reply["rows"][0]["n"], "1 → 2", "{reply}");
        let after = query_run(&backend, "my", "SELECT n FROM dry_run").await;
        assert_eq!(after["rows"][0]["n"].to_string().trim_matches('"'), "1");
    }
    query_run(&backend, "my", "DROP TABLE dry_run").await;
    let _ = std::fs::remove_file(path);
}

/// A function of the database's own writes while the statement only says
/// `SELECT`. The statement runs whole and once, however its rows are shown.
async fn a_writer_runs_once(backend: &Backend, setup: &[&str], rows: &str) {
    for sql in setup {
        let reply = query_run(backend, "once", sql).await;
        assert_eq!(reply["ok"], true, "{sql}: {reply}");
    }
    let written = async || {
        let reply = query_run(backend, "once", "SELECT count(*) AS c FROM once_log").await;
        reply["rows"][0]["c"]
            .to_string()
            .trim_matches('"')
            .to_string()
    };
    for (sql, per_run) in [
        (format!("SELECT once_note(n) FROM {rows}"), 1500),
        ("SELECT * FROM once_view".to_string(), 1500),
    ] {
        query_run(backend, "once", "DELETE FROM once_log").await;
        let reply = query_script(backend, "once", &sql).await;
        let result = &reply["results"][0];
        assert_eq!(result["rowCount"], per_run, "{sql}: {reply}");
        assert_eq!(result["more"], false, "{sql}");
        assert_eq!(written().await, per_run.to_string(), "{sql}");
        // Nothing asks for it again on the app's own account either.
        let again = query_page(backend, "once", &sql, 1000).await;
        assert_eq!(again["error"], RUNS_ONCE, "{sql}: {again}");
        assert!(query_may_write(backend, "once", &sql).await, "{sql}");
        assert_eq!(written().await, per_run.to_string(), "{sql}");
    }
    // Inside a transaction the same holds, and so does an export.
    query_run(backend, "once", "DELETE FROM once_log").await;
    assert_eq!(query_run(backend, "once", "BEGIN").await["ok"], true);
    let sql = format!("SELECT once_note(n) FROM {rows}");
    let reply = query_script(backend, "once", &sql).await;
    assert_eq!(reply["results"][0]["rowCount"], 1500, "{reply}");
    let file = std::env::temp_dir().join(format!("flashdb-once-{}.csv", std::process::id()));
    let exported = query_export(
        backend,
        "once",
        "once",
        &ExportRows::query(sql.as_str()),
        file.clone(),
        FileFormat::Csv,
        &ExportProgress::default(),
    )
    .await;
    assert_eq!(exported["error"], RUNS_ONCE, "{exported}");
    assert_eq!(written().await, "1500");
    assert_eq!(query_run(backend, "once", "ROLLBACK").await["ok"], true);

    // A read that calls none of them is still paged.
    let reply = query_script(backend, "once", &format!("SELECT n FROM {rows}")).await;
    assert_eq!(reply["results"][0]["rowCount"], 1000, "{reply}");
    assert_eq!(reply["results"][0]["more"], true);
    assert!(!query_may_write(backend, "once", &format!("SELECT abs(n) FROM {rows}")).await);
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_postgres_read_that_writes_runs_once() {
    let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
    let backend = once_backend("pg", Driver::Postgres, host, 5432, "postgres").await;
    a_writer_runs_once(
        &backend,
        &[
            "DROP VIEW IF EXISTS once_view",
            "DROP TABLE IF EXISTS once_log, once_rows",
            "CREATE TABLE once_log (n int)",
            "CREATE TABLE once_rows (n int PRIMARY KEY)",
            "INSERT INTO once_rows SELECT generate_series(1, 1500)",
            // It swallows what would tell that it may not write.
            "CREATE OR REPLACE FUNCTION once_note(i int) RETURNS int LANGUAGE plpgsql AS \
             $$ BEGIN INSERT INTO once_log VALUES (i); RETURN i; \
             EXCEPTION WHEN OTHERS THEN RETURN -1; END $$",
            "CREATE VIEW once_view AS SELECT once_note(n) AS noted FROM once_rows",
        ],
        "once_rows",
    )
    .await;
    for sql in [
        "DROP VIEW once_view",
        "DROP TABLE once_log, once_rows",
        "DROP FUNCTION once_note(int)",
    ] {
        query_run(&backend, "once", sql).await;
    }
}

#[tokio::test]
#[ignore = "needs MySQL: set FLASHDB_TEST_MYSQL"]
async fn a_mysql_read_that_writes_runs_once() {
    let host = std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL");
    // The app splits a script at every `;`, so the body goes in directly.
    let options = mysql_async::OptsBuilder::default()
        .ip_or_hostname(host.clone())
        .user(Some("flash"))
        .pass(Some("test"))
        .db_name(Some("shop"));
    let mut direct = mysql_async::Conn::new(options).await.expect("connect");
    for sql in [
        "DROP FUNCTION IF EXISTS once_note",
        "CREATE FUNCTION once_note(i int) RETURNS int MODIFIES SQL DATA \
         BEGIN INSERT INTO once_log VALUES (i); RETURN i; END",
    ] {
        direct.query_drop(sql).await.expect(sql);
    }
    direct.disconnect().await.expect("disconnect");
    let backend = once_backend("my", Driver::MySql, host, 3306, "flash").await;
    a_writer_runs_once(
        &backend,
        &[
            "DROP VIEW IF EXISTS once_view",
            "DROP TABLE IF EXISTS once_log, once_rows",
            "CREATE TABLE once_log (n int)",
            "CREATE TABLE once_rows (n int PRIMARY KEY)",
            "INSERT INTO once_rows WITH RECURSIVE s(n) AS \
             (SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < 1000) SELECT n FROM s",
            "INSERT INTO once_rows SELECT n + 1000 FROM once_rows WHERE n <= 500",
            "CREATE VIEW once_view AS SELECT once_note(n) AS noted FROM once_rows",
        ],
        "once_rows",
    )
    .await;
    for sql in [
        "DROP VIEW once_view",
        "DROP TABLE once_log, once_rows",
        "DROP FUNCTION once_note",
    ] {
        query_run(&backend, "once", sql).await;
    }
}

async fn once_backend(tag: &str, driver: Driver, host: String, port: u16, user: &str) -> Backend {
    let path = std::env::temp_dir().join(format!("flashdb-once-{tag}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let backend = Backend::new(Store::open(path).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "once".into(),
            driver,
            host,
            port,
            database: "shop".into(),
            user: user.into(),
            password: "test".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    assert_eq!(connection_connect(&backend, "once").await["ok"], true);
    backend
}
