//! Live PL/pgSQL debugging. Needs a PostgreSQL server with `pldbgapi` loaded
//! through `shared_preload_libraries=plugin_debugger`, and a superuser:
//! FLASHDB_TEST_PG names its host, and FLASHDB_TEST_PG_DB the database that
//! holds these functions:
//!
//! ```sql
//! CREATE EXTENSION pldbgapi;
//! CREATE FUNCTION dbg_inc(v int) RETURNS int LANGUAGE plpgsql AS $$
//! BEGIN RETURN v + 1; END $$;
//! CREATE FUNCTION dbg_outer(a int) RETURNS int LANGUAGE plpgsql AS $$
//! DECLARE y int;
//! BEGIN y := dbg_inc(a); y := y * 10; RETURN y; END $$;
//! CREATE FUNCTION dbg_sql(a int) RETURNS int LANGUAGE sql AS 'SELECT a + 1';
//! ```

use super::*;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::{Environment, Profile};
use crate::core::service::debugger::Reply;
use crate::core::sql::pldebug::{Routine, Step};

async fn connected() -> Backend {
    let path = std::env::temp_dir().join(format!("flashdb-dbg-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let backend = Backend::new(Store::open(path).unwrap());
    let profile = Profile {
        config: ConnectionConfig {
            id: "d".into(),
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
    let reply = connection_connect(&backend, "d").await;
    assert_eq!(reply["ok"], true, "{reply}");
    backend
}

async fn routine(backend: &Backend, name: &str) -> Routine {
    debugger::routines(backend, "d")
        .await
        .unwrap()
        .into_iter()
        .find(|routine| routine.name == name)
        .unwrap_or_else(|| panic!("{name} is not listed"))
}

fn paused(reply: Reply) -> (u64, debugger::Snapshot) {
    match reply {
        Reply::Paused { id, snapshot } => (id, snapshot),
        other => panic!("expected a stop, got {other:?}"),
    }
}

fn line_of(snapshot: &debugger::Snapshot, text: &str) -> u32 {
    snapshot
        .source
        .iter()
        .position(|line| line.contains(text))
        .map(|index| index as u32 + 1)
        .unwrap_or_else(|| panic!("{text} is not in the source"))
}

#[tokio::test]
#[ignore = "needs PostgreSQL with pldbgapi: set FLASHDB_TEST_PG"]
async fn lists_plpgsql_routines_only() {
    let backend = connected().await;
    let names: Vec<String> = debugger::routines(&backend, "d")
        .await
        .unwrap()
        .into_iter()
        .map(|routine| routine.name)
        .collect();
    assert!(names.contains(&"dbg_outer".to_string()), "{names:?}");
    assert!(!names.contains(&"dbg_sql".to_string()), "{names:?}");
}

#[tokio::test]
#[ignore = "needs PostgreSQL with pldbgapi: set FLASHDB_TEST_PG"]
async fn steps_into_a_call_and_returns_the_value() {
    let backend = connected().await;
    let outer = routine(&backend, "dbg_outer").await;
    let started = debugger::start(&backend, "d", &outer, &[Some("4".into())])
        .await
        .unwrap();
    let (id, entry) = paused(started);
    assert_eq!(entry.frames.len(), 1, "{entry:?}");
    assert_eq!(entry.level, 0);
    assert_eq!(entry.oid, outer.oid);
    assert_eq!(entry.line, line_of(&entry, "y := dbg_inc(a);"));

    let into = paused(debugger::step(&backend, id, Step::Into).await.unwrap());
    let inner = into.1;
    assert_eq!(inner.frames.len(), 2, "{inner:?}");
    assert_eq!(inner.frames[0].name, "dbg_inc(integer)");
    assert_eq!(inner.frames[0].line, line_of(&inner, "RETURN v + 1"));
    let args = inner.vars.iter().find(|var| var.name == "v").unwrap();
    assert_eq!(args.value.as_deref(), Some("4"));

    let outer_view = paused(debugger::show_frame(&backend, id, 1).await.unwrap()).1;
    assert_eq!(outer_view.oid, outer.oid);
    assert_eq!(outer_view.level, 1);

    let finished = debugger::step(&backend, id, Step::Continue).await.unwrap();
    assert_eq!(finished, Reply::Finished(Ok("50".to_string())));
}

#[tokio::test]
#[ignore = "needs PostgreSQL with pldbgapi: set FLASHDB_TEST_PG"]
async fn breakpoints_stop_the_routine_on_their_line() {
    let backend = connected().await;
    let outer = routine(&backend, "dbg_outer").await;
    let (id, entry) = paused(
        debugger::start(&backend, "d", &outer, &[Some("4".into())])
            .await
            .unwrap(),
    );
    let target = line_of(&entry, "y := y * 10");
    debugger::set_breakpoint(&backend, id, outer.oid, target, true)
        .await
        .unwrap();
    let (_, stopped) = paused(debugger::step(&backend, id, Step::Continue).await.unwrap());
    assert_eq!(stopped.line, target);
    let y = stopped.vars.iter().find(|var| var.name == "y").unwrap();
    assert_eq!(y.value.as_deref(), Some("5"));

    debugger::set_breakpoint(&backend, id, outer.oid, target, false)
        .await
        .unwrap();
    let finished = debugger::step(&backend, id, Step::Continue).await.unwrap();
    assert_eq!(finished, Reply::Finished(Ok("50".to_string())));
}

#[tokio::test]
#[ignore = "needs PostgreSQL with pldbgapi: set FLASHDB_TEST_PG"]
async fn a_sql_function_never_stops_and_still_returns() {
    let backend = connected().await;
    let sql_routine = Routine {
        oid: 0,
        schema: "public".into(),
        name: "dbg_sql".into(),
        arguments: "a integer".into(),
        arg_names: vec!["a".into()],
    };
    let reply = debugger::start(&backend, "d", &sql_routine, &[Some("41".into())])
        .await
        .unwrap();
    assert_eq!(reply, Reply::Finished(Ok("42".to_string())));
}

#[tokio::test]
#[ignore = "needs PostgreSQL with pldbgapi: set FLASHDB_TEST_PG"]
async fn stop_ends_a_routine_that_is_paused() {
    let backend = connected().await;
    let outer = routine(&backend, "dbg_outer").await;
    let (id, _) = paused(
        debugger::start(&backend, "d", &outer, &[Some("4".into())])
            .await
            .unwrap(),
    );
    debugger::stop(&backend, id).await.unwrap();
    let after = debugger::step(&backend, id, Step::Over).await;
    assert!(after.is_err(), "{after:?}");
}
