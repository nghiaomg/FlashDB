//! Timings of the service endpoints on a large table, for the claim that the
//! slow paths are the ones that move many rows. They need a PostgreSQL server
//! with the table below; without FLASHDB_PERF_PG the tests return at once, so
//! the CI run with `--include-ignored` is unaffected.
//!
//! ```sql
//! CREATE UNLOGGED TABLE perf_orders (
//!     id bigint PRIMARY KEY, customer_id integer NOT NULL,
//!     status text NOT NULL, amount numeric(12,2) NOT NULL,
//!     created_at timestamptz NOT NULL, note text);
//! INSERT INTO perf_orders SELECT g, (random()*199999)::int + 1,
//!     (ARRAY['new','paid','shipped','done'])[1 + (g % 4)],
//!     round((random()*1000)::numeric, 2),
//!     timestamptz '2024-01-01' + g * interval '1 second',
//!     CASE WHEN g % 10 = 0 THEN NULL ELSE 'order note ' || g END
//! FROM generate_series(1, 5000000) g;
//! CREATE INDEX perf_orders_customer_idx ON perf_orders (customer_id);
//! ANALYZE perf_orders;
//! ```
//!
//! FLASHDB_PERF_PG names the host, FLASHDB_PERF_DB the database,
//! FLASHDB_PERF_PASSWORD the password of FLASHDB_PERF_USER (default `postgres`).
//! Each timing is printed as `name<TAB>milliseconds<TAB>peak MB<TAB>status`,
//! and written to FLASHDB_PERF_OUT when that is set. The peak is the largest
//! resident memory of the test process so far, so run one test at a time.
//! A debug build needs a bigger test stack than the default 2 MB, or the
//! backup futures overflow it, so set `RUST_MIN_STACK=268435456` first:
//! `cargo test --locked endpoint_timings -- --ignored --nocapture`, then
//! `cargo test --locked database_dump_timing -- --ignored --nocapture`.

use super::backup::{FLAG, before_run, delete, restore};
use super::*;
use crate::core::export::FileFormat;
use crate::core::model::driver::Driver;
use crate::core::snapshot;
use crate::core::storage::prefs;
use crate::core::storage::vault::tests::MemoryVault;
use crate::features::transfer::backup as transfer;
use serde_json::{Value, json};
use std::future::Future;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Longest one endpoint may run before its timing is recorded as a timeout.
const LIMIT: Duration = Duration::from_secs(900);

/// The peak resident memory of this process, in megabytes.
fn peak_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|rest| {
            rest.trim()
                .trim_end_matches("kB")
                .trim()
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0)
        / 1024
}

/// Runs `call`, prints and records how long it took, the memory peak and how
/// it ended, and returns its reply.
async fn timed<F: Future<Output = Value>>(lines: &mut Vec<String>, name: &str, call: F) -> Value {
    let start = Instant::now();
    let value = match tokio::time::timeout(LIMIT, call).await {
        Ok(value) => value,
        Err(_) => json!({ "ok": false, "error": "timed out" }),
    };
    let ms = start.elapsed().as_millis();
    let status = match value["ok"].as_bool() {
        Some(true) => "ok".to_string(),
        _ => {
            let error = value["error"].as_str().unwrap_or("no reply");
            format!("error: {}", error.chars().take(120).collect::<String>())
        }
    };
    let line = format!("{name}\t{ms}\t{}\t{status}", peak_mb());
    println!("{line}");
    lines.push(line);
    value
}

/// A backend for the server named by the environment, and a folder for its
/// files. `None` when FLASHDB_PERF_PG is not set.
fn backend_from_env() -> Option<(Backend, PathBuf)> {
    let host = std::env::var("FLASHDB_PERF_PG").ok()?;
    let database = std::env::var("FLASHDB_PERF_DB").unwrap_or_else(|_| "perftest".to_string());
    let password = std::env::var("FLASHDB_PERF_PASSWORD").unwrap_or_default();
    let user = std::env::var("FLASHDB_PERF_USER").unwrap_or_else(|_| "postgres".to_string());
    let dir = std::env::temp_dir().join(format!("flashdb-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("perf folder");
    let store = Store::open(dir.join("store.json"))
        .expect("test store")
        .with_vault(Box::new(MemoryVault::default()));
    store
        .set(
            "connections",
            json!([{"id": "perf", "name": "perf", "driver": "postgres", "host": host,
            "port": 5432, "database": database, "user": user, "password": password}]),
        )
        .expect("save profile");
    Some((Backend::new(store), dir))
}

/// A preview of `perf_orders`, one page of 50 rows, ordered by `order_by` as
/// the table tab does, with `id` as the tie-breaker.
fn page(
    order_by: Option<&str>,
    order_dir: Option<&str>,
    offset: i64,
    filter: Option<&str>,
) -> PreviewRequest {
    PreviewRequest {
        schema: "public".to_string(),
        table: "perf_orders".to_string(),
        limit: Some(50),
        offset: Some(offset),
        order_by: order_by.map(str::to_string),
        order_dir: order_dir.map(str::to_string),
        where_clause: filter.map(str::to_string),
        tie_breakers: vec!["id".to_string()],
        ..Default::default()
    }
}

#[test]
#[ignore = "needs PostgreSQL with the 5,000,000-row perf_orders table: set FLASHDB_PERF_PG"]
fn endpoint_timings() {
    let Some((backend, dir)) = backend_from_env() else {
        return;
    };
    let session = tab_session("perf", 1);
    let mut lines = Vec::new();

    crate::app::backend_runtime().block_on(async {
        let t = &mut lines;
        let b = &backend;

        // Connecting and listing.
        timed(t, "connection_connect", connection_connect(b, "perf")).await;
        timed(t, "connection_databases", connection_databases(b, "perf")).await;
        timed(t, "connection_keepalive", connection_keepalive(b, "perf")).await;
        timed(t, "schema_schemas", schema_schemas(b, "perf")).await;
        timed(t, "schema_tables", schema_tables(b, "perf", "public")).await;
        timed(
            t,
            "schema_columns",
            schema_columns(b, "perf", "public", "perf_orders"),
        )
        .await;
        timed(
            t,
            "schema_indexes",
            schema_indexes(b, "perf", "public", "perf_orders"),
        )
        .await;
        timed(
            t,
            "schema_primary_keys",
            schema_primary_keys(b, "perf", "public", "perf_orders"),
        )
        .await;
        timed(t, "schema_routines", schema_routines(b, "perf", "public")).await;
        timed(t, "schema_triggers", schema_triggers(b, "perf", "public")).await;

        // The row count the table tab shows with every page.
        timed(
            t,
            "schema_count",
            schema_count(b, "perf", "public", "perf_orders", None, None),
        )
        .await;
        timed(
            t,
            "schema_count_unindexed_filter",
            schema_count(
                b,
                "perf",
                "public",
                "perf_orders",
                Some("status = 'shipped'"),
                None,
            ),
        )
        .await;
        timed(
            t,
            "schema_count_indexed_filter",
            schema_count(
                b,
                "perf",
                "public",
                "perf_orders",
                Some("customer_id = 42"),
                None,
            ),
        )
        .await;

        // The table tab's grid.
        timed(
            t,
            "schema_export_sql",
            schema_export_sql(b, "perf", &page(None, None, 0, None)),
        )
        .await;
        timed(
            t,
            "preview_first_page",
            schema_preview(b, "perf", &page(None, None, 0, None)),
        )
        .await;
        timed(
            t,
            "preview_deep_offset_4M",
            schema_preview(b, "perf", &page(None, None, 4_000_000, None)),
        )
        .await;
        timed(
            t,
            "preview_sort_unindexed",
            schema_preview(b, "perf", &page(Some("amount"), Some("DESC"), 0, None)),
        )
        .await;
        timed(
            t,
            "preview_filter_indexed",
            schema_preview(b, "perf", &page(None, None, 0, Some("customer_id = 42"))),
        )
        .await;
        timed(
            t,
            "preview_filter_unindexed",
            schema_preview(b, "perf", &page(None, None, 0, Some("note IS NULL"))),
        )
        .await;

        // The editor: runs, scripts and the next pages of a read.
        timed(
            t,
            "query_run_count",
            query_run(b, "perf", "SELECT count(*) FROM perf_orders"),
        )
        .await;
        timed(
            t,
            "query_run_1M_rows",
            query_run(b, "perf", "SELECT * FROM perf_orders WHERE id <= 1000000"),
        )
        .await;
        timed(
            t,
            "query_script_first_page",
            query_script(b, "perf", "SELECT * FROM perf_orders"),
        )
        .await;
        timed(
            t,
            "query_page_offset_1k",
            query_page(b, "perf", "SELECT * FROM perf_orders", 1_000),
        )
        .await;
        timed(
            t,
            "query_page_offset_1M",
            query_page(b, "perf", "SELECT * FROM perf_orders", 1_000_000),
        )
        .await;
        timed(
            t,
            "query_page_offset_4M",
            query_page(b, "perf", "SELECT * FROM perf_orders", 4_000_000),
        )
        .await;
        timed(
            t,
            "query_explain_indexed",
            query_explain(
                b,
                "perf",
                "SELECT * FROM perf_orders WHERE customer_id = 42",
            ),
        )
        .await;
        timed(
            t,
            "query_read_only_aggregate",
            query_read_only(
                b,
                "perf",
                "SELECT status, count(*), sum(amount) FROM perf_orders GROUP BY status",
            ),
        )
        .await;

        // Trying out a write: it runs in a transaction that is rolled back.
        timed(
            t,
            "dry_run_small",
            query_dry_run(
                b,
                "perf",
                "UPDATE perf_orders SET status = 'x' WHERE customer_id = 42",
            ),
        )
        .await;
        timed(
            t,
            "dry_run_1M_rows",
            query_dry_run(
                b,
                "perf",
                "UPDATE perf_orders SET status = 'x' WHERE id <= 1000000",
            ),
        )
        .await;

        // Backups before a write, and their restore.
        prefs::set_flag(&b.store, FLAG, true);
        timed(t, "backup_before_run_small", async {
            before_run(
                b,
                "bk-small",
                &session,
                "UPDATE perf_orders SET status = 'x' WHERE customer_id = 42",
            )
            .await
            .unwrap_or_else(|| json!({ "ok": true }))
        })
        .await;
        timed(t, "backup_before_run_1M_rows", async {
            before_run(
                b,
                "bk-big",
                &session,
                "UPDATE perf_orders SET status = 'x' WHERE id <= 1000000",
            )
            .await
            .unwrap_or_else(|| json!({ "ok": true }))
        })
        .await;
        timed(t, "backup_before_run_5M_rows_refused", async {
            before_run(b, "bk-all", &session, "UPDATE perf_orders SET status = 'x'")
                .await
                .unwrap_or_else(|| json!({ "ok": true }))
        })
        .await;
        prefs::set_flag(&b.store, FLAG, false);
        if let Some(entry) = prefs::backups(&b.store)
            .first()
            .map(|entry| entry.id.clone())
        {
            timed(t, "backup_restore_1M_rows", restore(b, &entry)).await;
            delete(b, &entry);
        }
        for entry in prefs::backups(&b.store) {
            delete(b, &entry.id);
        }

        // Writing a whole result to a file.
        let csv = dir.join("all.csv");
        timed(
            t,
            "export_csv_5M_rows",
            query_export(
                b,
                "exp-csv",
                "perf",
                &ExportRows::query("SELECT * FROM perf_orders"),
                csv.clone(),
                FileFormat::Csv,
                &ExportProgress::default(),
            ),
        )
        .await;
        let _ = std::fs::remove_file(&csv);
        timed(
            t,
            "export_json_1M_rows",
            query_export(
                b,
                "exp-json",
                "perf",
                &ExportRows::query("SELECT * FROM perf_orders WHERE id <= 1000000"),
                dir.join("million.json"),
                FileFormat::Json,
                &ExportProgress::default(),
            ),
        )
        .await;
        timed(
            t,
            "export_xlsx_1M_rows",
            query_export(
                b,
                "exp-xlsx",
                "perf",
                &ExportRows::query("SELECT * FROM perf_orders WHERE id <= 1000000"),
                dir.join("million.xlsx"),
                FileFormat::Xlsx,
                &ExportProgress::default(),
            ),
        )
        .await;

        // What the AI tools read about the database.
        timed(t, "mcp_describe_database", async {
            match snapshot::load(b, "perf", Driver::Postgres, 500).await {
                Ok(_) => json!({ "ok": true }),
                Err(error) => json!({ "ok": false, "error": error }),
            }
        })
        .await;
    });

    if let Ok(out) = std::env::var("FLASHDB_PERF_OUT") {
        std::fs::write(out, lines.join("\n") + "\n").expect("write the timings");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The whole-database SQL dump of the connection, which holds every row of
/// every table. Run it on a database with one large table, to see the cost of
/// that table alone.
#[test]
#[ignore = "needs PostgreSQL with the 5,000,000-row perf_orders table: set FLASHDB_PERF_PG"]
fn database_dump_timing() {
    let Some((backend, dir)) = backend_from_env() else {
        return;
    };
    let mut lines = Vec::new();
    crate::app::backend_runtime().block_on(async {
        let Some(config) = effective_config(&backend, "perf").await else {
            panic!("the perf profile is not saved");
        };
        let reply = connection_connect(&backend, "perf").await;
        assert_eq!(reply["ok"], json!(true), "connect: {reply}");
        let reply = timed(&mut lines, "database_dump_sql", async {
            match transfer::export(&backend, "perf", &config, transfer::Options::default()).await {
                Ok(backup) => {
                    println!(
                        "tables {} rows {} bytes {}",
                        backup.tables,
                        backup.rows,
                        backup.sql.len()
                    );
                    json!({ "ok": true })
                }
                Err(error) => json!({ "ok": false, "error": error }),
            }
        })
        .await;
        assert_eq!(reply["ok"], json!(true), "the dump failed: {reply}");
    });
    if let Ok(out) = std::env::var("FLASHDB_PERF_OUT") {
        std::fs::write(out, lines.join("\n") + "\n").expect("write the timings");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
