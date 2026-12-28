//! Backups before writes, and their restore. The unit tests need no server.
//! The live test needs the PostgreSQL the debugger tests use: FLASHDB_TEST_PG
//! names its host and FLASHDB_TEST_PG_DB its database. Run it with
//! `cargo test --locked backup -- --ignored --test-threads=1`.

use super::backup::{
    COMPLEX, FLAG, NO_KEY, ONE_AT_A_TIME, UNSEEN, before_run, check, delete, restore,
};
use super::*;
use crate::core::backup::{self, Entry, Kind};
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::{Environment, Profile};
use crate::core::storage::vault::tests::MemoryVault;

fn store_with_keychain(name: &str) -> Store {
    let path = std::env::temp_dir().join(format!("flashdb-bk-{name}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    Store::open(path)
        .unwrap()
        .with_vault(Box::new(MemoryVault::default()))
}

fn entry(id: &str, kind: Kind) -> Entry {
    Entry {
        id: id.into(),
        connection_id: "c".into(),
        driver: Driver::Postgres,
        sql: "UPDATE t SET a = 1".into(),
        kind,
        schema: None,
        table: "t".into(),
        primary_key: vec!["id".into()],
        rows: 1,
        bytes: 1,
        created_ms: 0,
    }
}

#[test]
fn only_updates_and_deletes_are_planned_for_backup() {
    let pg = Driver::Postgres;
    assert!(
        check(pg, "UPDATE t SET a = 1 WHERE id = 1")
            .unwrap()
            .is_some()
    );
    assert!(check(pg, "DELETE FROM t WHERE id = 1").unwrap().is_some());
    assert!(check(pg, "INSERT INTO t VALUES (1)").unwrap().is_none());
    assert!(check(pg, "SELECT 1").unwrap().is_none());
    assert!(
        check(pg, "WITH x AS (SELECT 1) SELECT * FROM x")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_statement_that_writes_rows_the_backup_cannot_read_is_refused() {
    for sql in [
        "WITH x AS (SELECT 1) UPDATE t SET a = 1",
        "WITH x AS (SELECT 1) DELETE FROM t",
        "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 2",
        "INSERT INTO t VALUES (1) ON DUPLICATE KEY UPDATE a = 2",
        "MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE",
        "REPLACE INTO t VALUES (1)",
    ] {
        assert_eq!(
            check(Driver::Postgres, sql),
            Err(UNSEEN.to_string()),
            "{sql}"
        );
    }
}

#[test]
fn a_script_with_a_write_is_refused_and_a_read_script_is_not() {
    let pg = Driver::Postgres;
    assert_eq!(
        check(
            pg,
            "UPDATE t SET a = 1 WHERE id = 1; DELETE FROM t WHERE id = 2"
        ),
        Err(ONE_AT_A_TIME.to_string())
    );
    assert!(check(pg, "SELECT 1; SELECT 2").unwrap().is_none());
}

#[test]
fn a_write_whose_rows_come_from_a_join_is_refused() {
    assert_eq!(
        check(
            Driver::Postgres,
            "UPDATE t SET a = 1 FROM u WHERE t.id = u.id"
        ),
        Err(COMPLEX.to_string())
    );
}

#[tokio::test]
async fn with_the_setting_off_nothing_is_checked() {
    let backend = Backend::new(store_with_keychain("off"));
    assert!(
        before_run(&backend, "run", "nobody", "UPDATE t SET a = 1")
            .await
            .is_none()
    );
}

#[tokio::test]
async fn with_the_setting_on_a_write_needs_its_connection() {
    let backend = Backend::new(store_with_keychain("on"));
    prefs::set_flag(&backend.store, FLAG, true);
    let reply = before_run(&backend, "run", "nobody", "UPDATE t SET a = 1 WHERE id = 1")
        .await
        .expect("refused without a connection");
    assert_eq!(reply["ok"], false);
}

#[tokio::test]
async fn delete_removes_the_file_and_the_record() {
    let backend = Backend::new(store_with_keychain("delete"));
    let dir = backup::dir(&backend.store);
    std::fs::create_dir_all(&dir).unwrap();
    let id = backup::new_id(1_000).unwrap();
    std::fs::write(backup::file_of(&dir, &id), b"x").unwrap();
    prefs::push_backup(&backend.store, entry(&id, Kind::Update));

    assert_eq!(delete(&backend, &id)["ok"], true);
    assert!(!backup::file_of(&dir, &id).exists());
    assert!(prefs::backups(&backend.store).is_empty());
}

#[test]
fn the_oldest_backups_are_pushed_out_past_the_limit() {
    let store = store_with_keychain("limit");
    let mut dropped = Vec::new();
    for n in 0..=prefs::BACKUP_LIMIT {
        dropped.extend(prefs::push_backup(
            &store,
            entry(&format!("{n:013}-x"), Kind::Delete),
        ));
    }
    assert_eq!(prefs::backups(&store).len(), prefs::BACKUP_LIMIT);
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0].id, "0000000000000-x");
    assert_eq!(
        prefs::backups(&store)[0].id,
        format!("{:013}-x", prefs::BACKUP_LIMIT)
    );
}

async fn connected() -> Backend {
    let path = std::env::temp_dir().join(format!("flashdb-bk-live-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let backend = Backend::new(
        Store::open(path)
            .unwrap()
            .with_vault(Box::new(MemoryVault::default())),
    );
    let profile = Profile {
        config: ConnectionConfig {
            id: "b".into(),
            driver: Driver::Postgres,
            host: std::env::var("FLASHDB_TEST_PG").unwrap_or_default(),
            port: 5432,
            user: "postgres".into(),
            password: "test".into(),
            database: std::env::var("FLASHDB_TEST_PG_DB").unwrap_or_else(|_| "pgtest".into()),
            ..ConnectionConfig::default()
        },
        env: Environment::Dev,
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    let reply = connection_connect(&backend, "b").await;
    assert_eq!(reply["ok"], true, "{reply}");
    prefs::set_flag(&backend.store, FLAG, true);
    backend
}

/// A single number read from `sql`, which must return it as `bigint`.
async fn number(backend: &Backend, sql: &str) -> i64 {
    let conn = active_connection(backend, "b").await.unwrap();
    let out = conn.run_query(sql).await.unwrap();
    out.rows[0]
        .values()
        .next()
        .and_then(|value| match value {
            serde_json::Value::String(text) => text.parse().ok(),
            other => other.as_i64(),
        })
        .unwrap_or_else(|| panic!("{sql} did not return a number"))
}

fn newest(backend: &Backend) -> Entry {
    prefs::backups(&backend.store)
        .into_iter()
        .next()
        .expect("a backup was taken")
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server: FLASHDB_TEST_PG names its host"]
async fn a_million_row_update_and_delete_are_backed_up_and_put_back() {
    let backend = connected().await;
    let conn = active_connection(&backend, "b").await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS bk_big",
        "DROP TABLE IF EXISTS bk_nokey",
        "CREATE TABLE bk_big (id int PRIMARY KEY, status text NOT NULL, total numeric NOT NULL)",
        "INSERT INTO bk_big SELECT g, 'open', g * 1.5 FROM generate_series(1, 1000000) g",
        "CREATE TABLE bk_nokey (a int, b int)",
        "INSERT INTO bk_nokey VALUES (1, 1)",
    ] {
        conn.run_control(sql).await.unwrap();
    }
    let total = number(&backend, "SELECT sum(total)::bigint FROM bk_big").await;
    assert_eq!(
        number(&backend, "SELECT count(*)::bigint FROM bk_big").await,
        1_000_000
    );

    // A script with two writes is refused before either one runs.
    let refused = before_run(
        &backend,
        "run",
        "b",
        "UPDATE bk_big SET status = 'x' WHERE id = 1; DELETE FROM bk_big WHERE id = 2",
    )
    .await
    .expect("refused");
    assert_eq!(refused["ok"], false);
    assert_eq!(
        number(&backend, "SELECT count(*)::bigint FROM bk_big WHERE id = 2").await,
        1
    );

    // An UPDATE that changes most of the table: its rows are backed up first.
    let update = "UPDATE bk_big SET status = 'shipped' WHERE total > 100";
    let reply = before_run(&backend, "run", "b", update).await;
    assert!(reply.is_none(), "{reply:?}");
    let taken = newest(&backend);
    assert_eq!(taken.kind, Kind::Update);
    assert_eq!(taken.rows, 999_934);
    assert_eq!(taken.primary_key, vec!["id".to_string()]);

    let ran = script_cancellable(&backend, "run", "b", update).await;
    assert_eq!(ran["ok"], true, "{ran}");
    assert_eq!(
        number(
            &backend,
            "SELECT count(*)::bigint FROM bk_big WHERE status = 'shipped'"
        )
        .await,
        999_934
    );
    let put_back = restore(&backend, &taken.id).await;
    assert_eq!(put_back["ok"], true, "{put_back}");
    assert_eq!(put_back["rows"], 999_934);
    assert_eq!(
        number(
            &backend,
            "SELECT count(*)::bigint FROM bk_big WHERE status = 'open'"
        )
        .await,
        1_000_000
    );
    assert_eq!(
        number(&backend, "SELECT sum(total)::bigint FROM bk_big").await,
        total
    );

    // A DELETE of the first thousand rows: the rows go back in as they were.
    let removal = "DELETE FROM bk_big WHERE id <= 1000";
    let reply = before_run(&backend, "run", "b", removal).await;
    assert!(reply.is_none(), "{reply:?}");
    let taken = newest(&backend);
    assert_eq!(taken.kind, Kind::Delete);
    assert_eq!(taken.rows, 1000);
    let ran = script_cancellable(&backend, "run", "b", removal).await;
    assert_eq!(ran["ok"], true, "{ran}");
    assert_eq!(
        number(&backend, "SELECT count(*)::bigint FROM bk_big").await,
        999_000
    );
    let put_back = restore(&backend, &taken.id).await;
    assert_eq!(put_back["ok"], true, "{put_back}");
    assert_eq!(
        number(&backend, "SELECT count(*)::bigint FROM bk_big").await,
        1_000_000
    );
    assert_eq!(
        number(&backend, "SELECT sum(total)::bigint FROM bk_big").await,
        total
    );

    // A table without a primary key cannot have its updates backed up.
    let reply = before_run(&backend, "run", "b", "UPDATE bk_nokey SET b = 2")
        .await
        .expect("refused");
    assert_eq!(reply["error"], NO_KEY);
    assert_eq!(
        number(&backend, "SELECT sum(b)::bigint FROM bk_nokey").await,
        1
    );

    for taken in prefs::backups(&backend.store) {
        assert_eq!(delete(&backend, &taken.id)["ok"], true);
    }
    for sql in ["DROP TABLE bk_big", "DROP TABLE bk_nokey"] {
        conn.run_control(sql).await.unwrap();
    }
}
