//! Query tabs get sessions of their own, and a dropped connection comes back.

use super::*;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::{Environment, Profile};
use std::time::{Duration, Instant};

async fn connected(tag: &str) -> Backend {
    let path = std::env::temp_dir().join(format!("flashdb-sess-{tag}-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let backend = Backend::new(Store::open(path).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "a".into(),
            driver: Driver::Postgres,
            host: std::env::var("FLASHDB_TEST_PG").unwrap_or_default(),
            port: 5432,
            user: "postgres".into(),
            password: "test".into(),
            database: "shop".into(),
            ..ConnectionConfig::default()
        },
        env: Environment::Dev,
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    let reply = connection_connect(&backend, "a").await;
    assert_eq!(reply["ok"], true, "{reply}");
    backend
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_transaction_in_one_tab_stays_in_that_tab() {
    let backend = connected("tx").await;
    let first = tab_session("a", 1);
    let second = tab_session("a", 2);

    let begun = query_script(&backend, &first, "BEGIN; SELECT 1").await;
    assert_eq!(begun["inTransaction"], true, "{begun}");
    let other = query_script(&backend, &second, "SELECT 2").await;
    assert_eq!(other["ok"], true, "{other}");
    assert_eq!(other["inTransaction"], false, "{other}");

    let ended = query_script(&backend, &first, "ROLLBACK").await;
    assert_eq!(ended["inTransaction"], false, "{ended}");
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_slow_statement_in_one_tab_does_not_hold_another() {
    let backend = connected("slow").await;
    let (one, two) = (tab_session("a", 1), tab_session("a", 2));
    let slow = query_run(&backend, &one, "SELECT pg_sleep(3)");
    let quick = async {
        let asked = Instant::now();
        let reply = query_run(&backend, &two, "SELECT 2").await;
        (reply, asked.elapsed())
    };
    let (slow_reply, (quick_reply, took)) = tokio::join!(slow, quick);
    assert_eq!(slow_reply["ok"], true, "{slow_reply}");
    assert_eq!(quick_reply["ok"], true, "{quick_reply}");
    assert!(
        took < Duration::from_secs(2),
        "the quick tab waited {took:?}"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_closed_tab_session_is_opened_again_when_used() {
    let backend = connected("close").await;
    let session = tab_session("a", 7);
    assert_eq!(query_run(&backend, &session, "SELECT 1").await["ok"], true);
    assert!(tab_session_close(&backend, &session).await);
    let again = query_run(&backend, &session, "SELECT 1").await;
    assert_eq!(again["ok"], true, "{again}");
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_healthy_connection_is_kept_and_a_killed_one_is_reopened() {
    let backend = connected("keep").await;
    let session = tab_session("a", 3);
    assert_eq!(query_run(&backend, &session, "SELECT 1").await["ok"], true);

    let alive = connection_keepalive(&backend, "a").await;
    assert_eq!(alive["alive"], true, "{alive}");
    assert_eq!(alive["reopened"], false, "{alive}");

    // The server drops the shared session, as a sleeping laptop or a dropped VPN would.
    let pid =
        query_run(&backend, "a", "SELECT pg_backend_pid() AS pid").await["rows"][0]["pid"].clone();
    let killed = query_run(
        &backend,
        &session,
        &format!("SELECT pg_terminate_backend({pid})"),
    )
    .await;
    assert_eq!(killed["ok"], true, "{killed}");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let back = connection_keepalive(&backend, "a").await;
    assert_eq!(back["alive"], true, "{back}");
    assert_eq!(back["reopened"], true, "{back}");
    // The tab's session died with it, and is opened again when the tab runs.
    let again = query_run(&backend, &session, "SELECT 1").await;
    assert_eq!(again["ok"], true, "{again}");
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn the_explorer_lists_and_shows_views_functions_and_triggers() {
    let backend = connected("objects").await;
    let setup = query_script(
        &backend,
        "a",
        "DROP SCHEMA IF EXISTS flashdb_objects CASCADE; \
         CREATE SCHEMA flashdb_objects; \
         CREATE TABLE flashdb_objects.t (id int PRIMARY KEY, name text); \
         CREATE VIEW flashdb_objects.v AS SELECT id FROM flashdb_objects.t; \
         CREATE FUNCTION flashdb_objects.add_one(x int) RETURNS int LANGUAGE sql AS 'SELECT x + 1'; \
         CREATE FUNCTION flashdb_objects.log_change() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$; \
         CREATE TRIGGER t_log BEFORE INSERT ON flashdb_objects.t FOR EACH ROW EXECUTE FUNCTION flashdb_objects.log_change();",
    )
    .await;
    assert_eq!(setup["ok"], true, "{setup}");

    let routines = super::schema::schema_routines(&backend, "a", "flashdb_objects").await;
    let names: Vec<&str> = routines["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(names, vec!["add_one", "log_change"], "{routines}");

    let triggers = super::schema::schema_triggers(&backend, "a", "flashdb_objects").await;
    assert_eq!(triggers["rows"][0]["table_name"], "t", "{triggers}");
    assert_eq!(triggers["rows"][0]["name"], "t_log", "{triggers}");

    let tables = service_tables(&backend, "flashdb_objects").await;
    assert!(
        tables
            .iter()
            .any(|row| row["table_name"] == "v" && row["table_type"] == "VIEW"),
        "{tables:?}"
    );

    let function =
        super::schema::schema_source(&backend, "a", "function", "flashdb_objects", "", "add_one")
            .await;
    assert!(
        function["sql"]
            .as_str()
            .unwrap()
            .contains("CREATE OR REPLACE FUNCTION flashdb_objects.add_one"),
        "{function}"
    );
    let view =
        super::schema::schema_source(&backend, "a", "view", "flashdb_objects", "", "v").await;
    assert!(
        view["sql"]
            .as_str()
            .unwrap()
            .contains("CREATE OR REPLACE VIEW flashdb_objects.v AS"),
        "{view}"
    );
    let trigger =
        super::schema::schema_source(&backend, "a", "trigger", "flashdb_objects", "t", "t_log")
            .await;
    assert!(
        trigger["sql"]
            .as_str()
            .unwrap()
            .contains("CREATE TRIGGER t_log"),
        "{trigger}"
    );

    let cleaned = query_script(&backend, "a", "DROP SCHEMA flashdb_objects CASCADE").await;
    assert_eq!(cleaned["ok"], true, "{cleaned}");
}

async fn service_tables(
    backend: &Backend,
    schema: &str,
) -> Vec<serde_json::Map<String, serde_json::Value>> {
    let reply = super::schema::schema_tables(backend, "a", schema).await;
    reply["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row.as_object().cloned())
        .collect()
}

#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_connection_switches_database_on_the_same_server_and_keeps_its_profile() {
    let backend = connected("switch").await;
    let listed = connection_databases(&backend, "a").await;
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["current"], "shop", "{listed}");
    let names: Vec<&str> = listed["databases"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|name| name.as_str())
        .collect();
    assert!(names.contains(&"shop"), "{listed}");
    assert!(!names.contains(&"template0"), "{listed}");

    let switched = connection_switch_database(&backend, "a", "postgres").await;
    assert_eq!(switched["ok"], true, "{switched}");
    let now = query_run(&backend, &tab_session("a", 1), "SELECT current_database()").await;
    assert_eq!(now["rows"][0]["current_database"], "postgres", "{now}");
    let after = connection_databases(&backend, "a").await;
    assert_eq!(after["current"], "postgres", "{after}");
    let stored = stored_config(&backend, "a").unwrap();
    assert_eq!(
        stored.database, "shop",
        "the saved profile keeps its database"
    );

    let missing = connection_switch_database(&backend, "a", "no_such_database").await;
    assert_eq!(missing["ok"], false, "{missing}");
    let still = connection_databases(&backend, "a").await;
    assert_eq!(
        still["current"], "postgres",
        "a failed switch keeps the last database"
    );
}

#[tokio::test]
async fn the_effective_config_names_the_database_the_user_switched_to() {
    let path = std::env::temp_dir().join(format!("flashdb-effective-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let backend = Backend::new(Store::open(path).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "e".into(),
            database: "shop".into(),
            ..ConnectionConfig::default()
        },
        ..Profile::default()
    };
    prefs::set_connections(&backend.store, &[profile]);
    let saved = effective_config(&backend, "e").await.unwrap();
    assert_eq!(saved.database, "shop");

    backend
        .picked_databases
        .lock()
        .await
        .insert("e".to_string(), "other".to_string());
    let picked = effective_config(&backend, "e").await.unwrap();
    assert_eq!(picked.database, "other");
    let tab = effective_config(&backend, &tab_session("e", 1))
        .await
        .unwrap();
    assert_eq!(tab.database, "other");
    assert_eq!(stored_config(&backend, "e").unwrap().database, "shop");
}
