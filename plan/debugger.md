# Debugger

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

PL/pgSQL debugging through the `plugin_debugger` extension (`pldbgapi`) on PostgreSQL: start a session, step, set breakpoints, and terminate.

Main code: `src/core/service/debugger.rs`, `src/core/service/debugger_tests.rs`, `src/features/debugger/`.

## Done

- DONE: Debugger feature implemented (backlog request "làm debugger đi").
- DONE: `terminate` returns a `Result` and falls back to the shared connection when the debug session is gone.
- DONE: Live tests: all 5 pass when run against the `dbgtest` database on a PostgreSQL server that preloads `plugin_debugger`.

## Open items

- GAP: CI skips the debugger tests (`--skip debugger` in `.github/workflows/ci.yml`), because the `postgres:16` image does not include `pldbgapi`.
- GAP: `FLASHDB_TEST_PG_DB=shop` makes the debugger tests fail. They must run separately against `dbgtest`.
- TODO: Visual check of the debugger screen. Not done in this session.
- TODO: Decide whether CI should run the debugger tests with a custom image that includes `pldbgapi`.

## Verification

- Local: test cluster at `/var/tmp/flashdb-pg/data` with `shared_preload_libraries=plugin_debugger`, database `dbgtest` with `pldbgapi` and functions `dbg_inc`, `dbg_outer`, `dbg_sql`.
- Command: `FLASHDB_TEST_PG=localhost FLASHDB_TEST_PG_DB=dbgtest cargo test --locked debugger -- --include-ignored`.

## Next steps

1. Add a CI job or image with `pldbgapi`, then remove `--skip debugger`.
2. Visual check of the debugger screen.
