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
