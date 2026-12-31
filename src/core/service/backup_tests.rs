//! Backups before writes, and their restore. The unit tests need no server.
//! The live test needs the PostgreSQL the debugger tests use: FLASHDB_TEST_PG
//! names its host and FLASHDB_TEST_PG_DB its database. Run it with
//! `cargo test --locked backup -- --ignored --test-threads=1`.

use super::backup::{
    COMPLEX, FLAG, KEY_CHANGE, NO_KEY, ONE_AT_A_TIME, UNSEEN, before_run, check, delete,
    key_changed, restore,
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
        database: "shop".into(),
        schema: None,
        table: "t".into(),
        primary_key: vec!["id".into()],
        changed: Vec::new(),
        rows: 1,
        bytes: 1,
        created_ms: 0,
        restored: false,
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
    prefs::push_backup(&backend.store, entry(&id, Kind::Update)).unwrap();

    assert_eq!(delete(&backend, &id)["ok"], true);
    assert!(!backup::file_of(&dir, &id).exists());
    assert!(prefs::backups(&backend.store).is_empty());
}

#[test]
fn the_oldest_backups_are_pushed_out_past_the_limit() {
    let store = store_with_keychain("limit");
    let mut dropped = Vec::new();
    for n in 0..=prefs::BACKUP_LIMIT {
        dropped.extend(
            prefs::push_backup(&store, entry(&format!("{n:013}-x"), Kind::Delete)).unwrap(),
        );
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

#[test]
fn a_script_or_statement_that_writes_unplanned_rows_is_refused() {
    let pg = Driver::Postgres;
    for sql in [
        "WITH x AS (SELECT 1) DELETE FROM t; SELECT 1",
        "SELECT 1; TRUNCATE t",
        "DROP TABLE t",
        "TRUNCATE t",
    ] {
        assert_eq!(check(pg, sql), Err(UNSEEN.to_string()), "{sql}");
    }
    assert!(
        check(pg, "SELECT 1; CREATE TABLE u (id int)")
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_update_of_a_key_column_is_refused_whatever_the_case() {
    assert!(key_changed(&["id".into()], &["ID".into()]));
    assert!(key_changed(
        &["a".into(), "b".into()],
        &["x".into(), "b".into()]
    ));
    assert!(!key_changed(&["id".into()], &["status".into()]));
    assert!(KEY_CHANGE.contains("primary key"));
}

#[test]
fn a_restore_is_claimed_once_and_released_on_failure() {
    let store = store_with_keychain("claim");
    prefs::push_backup(
        &store,
        entry("0000000001000-0123456789abcdef", Kind::Delete),
    )
    .unwrap();
    let id = "0000000001000-0123456789abcdef";
    assert!(prefs::claim_restore(&store, id).is_ok());
    assert!(prefs::claim_restore(&store, id).is_err());
    assert!(prefs::backups(&store)[0].restored);
    prefs::release_restore(&store, id).unwrap();
    assert!(prefs::claim_restore(&store, id).is_ok());
}

#[tokio::test]
async fn an_id_that_is_not_ours_is_never_deleted() {
    let backend = Backend::new(store_with_keychain("traversal"));
    assert_eq!(delete(&backend, "../settings")["ok"], false);
    assert_eq!(restore(&backend, "../settings").await["ok"], false);
}

#[test]
fn a_damaged_backup_list_is_never_overwritten() {
    let store = store_with_keychain("damaged");
    store
        .set("preferences.backups", serde_json::json!("oops"))
        .unwrap();
    assert!(
        prefs::push_backup(
            &store,
            entry("0000000001000-0123456789abcdef", Kind::Delete)
        )
        .is_err()
    );
    assert_eq!(store.get("preferences.backups"), serde_json::json!("oops"));
}

#[test]
fn an_unreadable_entry_survives_a_later_save() {
    let store = store_with_keychain("unreadable");
    store
        .set("preferences.backups", serde_json::json!(["garbage"]))
        .unwrap();
    let id = "0000000001000-0123456789abcdef";
    prefs::push_backup(&store, entry(id, Kind::Delete)).unwrap();
    prefs::remove_backup(&store, id).unwrap();
    assert_eq!(
        store.get("preferences.backups"),
        serde_json::json!(["garbage"])
    );
}

#[test]
fn a_deleted_row_with_a_password_is_not_kept() {
    let store = store_with_keychain("history");
    let row = serde_json::json!({"id": 1, "password": "hunter2"})
        .as_object()
        .unwrap()
        .clone();
    let deleted = crate::core::model::workspace::DeleteHistoryEntry {
        id: "del-1".into(),
        schema: "public".into(),
        table: "users".into(),
        row,
        primary_keys: vec!["id".into()],
        fields: Vec::new(),
        deleted_at: 1,
        connection_id: "c".into(),
        sql_used: "DELETE FROM users WHERE id = 1".into(),
        restore: Vec::new(),
    };
    prefs::push_delete_history(&store, deleted);
    assert!(prefs::delete_history(&store).is_empty());
}

#[tokio::test]
async fn a_backup_without_a_database_name_is_refused_on_restore() {
    let store = store_with_keychain("nodb");
    let id = "0000000001000-0123456789abcdef";
    let mut old = entry(id, Kind::Update);
    old.database = String::new();
    prefs::push_backup(&store, old).unwrap();
    let backend = Backend::new(store);
    let reply = restore(&backend, id).await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .unwrap_or_default()
            .contains("does not record its database"),
        "{reply}"
    );
    // Refused before the claim, so the backup is not marked as restored.
    assert!(!prefs::backups(&backend.store)[0].restored);
}

#[test]
fn a_script_that_updates_two_tables_is_refused_as_one() {
    assert_eq!(
        check(
            Driver::Postgres,
            "UPDATE orders SET status = 'x' WHERE id = 1; UPDATE items SET qty = 0 WHERE id = 2"
        ),
        Err(ONE_AT_A_TIME.to_string())
    );
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server: FLASHDB_TEST_PG names its host"]
async fn two_updates_on_two_tables_make_two_separate_backups() {
    let backend = connected().await;
    let conn = active_connection(&backend, "b").await.unwrap();
    for sql in [
        "DROP TABLE IF EXISTS bk_t1",
        "DROP TABLE IF EXISTS bk_t2",
        "CREATE TABLE bk_t1 (id int PRIMARY KEY, v int NOT NULL)",
        "CREATE TABLE bk_t2 (id int PRIMARY KEY, v int NOT NULL)",
        "INSERT INTO bk_t1 VALUES (1, 10), (2, 20)",
        "INSERT INTO bk_t2 VALUES (1, 100), (2, 200)",
    ] {
        conn.run_control(sql).await.unwrap();
    }
    let before = prefs::backups(&backend.store).len();

    let first = "UPDATE bk_t1 SET v = 0 WHERE id = 1";
    assert!(before_run(&backend, "run", "b", first).await.is_none());
    let first_taken = newest(&backend);
    assert_eq!(
        script_cancellable(&backend, "run", "b", first).await["ok"],
        true
    );

    let second = "UPDATE bk_t2 SET v = 0 WHERE id = 2";
    assert!(before_run(&backend, "run", "b", second).await.is_none());
    let second_taken = newest(&backend);
    assert_eq!(
        script_cancellable(&backend, "run", "b", second).await["ok"],
        true
    );

    let all = prefs::backups(&backend.store);
    assert_eq!(all.len(), before + 2);
    assert_ne!(first_taken.id, second_taken.id);
    assert_eq!(first_taken.table, "bk_t1");
    assert_eq!(second_taken.table, "bk_t2");
    assert_eq!(first_taken.rows, 1);
    assert_eq!(second_taken.rows, 1);

    // Each backup puts back only its own table's rows.
    assert_eq!(restore(&backend, &second_taken.id).await["ok"], true);
    assert_eq!(
        number(&backend, "SELECT v::bigint FROM bk_t2 WHERE id = 2").await,
        200
    );
    assert_eq!(
        number(&backend, "SELECT v::bigint FROM bk_t1 WHERE id = 1").await,
        0
    );
    assert_eq!(restore(&backend, &first_taken.id).await["ok"], true);
    assert_eq!(
        number(&backend, "SELECT v::bigint FROM bk_t1 WHERE id = 1").await,
        10
    );

    for taken in prefs::backups(&backend.store) {
        assert_eq!(delete(&backend, &taken.id)["ok"], true);
    }
    for sql in ["DROP TABLE bk_t1", "DROP TABLE bk_t2"] {
        conn.run_control(sql).await.unwrap();
    }
}
