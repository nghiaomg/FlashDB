# Export and transfer

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

Exporting full result sets (CSV, JSON, and others), stable paging, export from the chat, and the temporary files used while writing.

Main code: `src/core/export.rs`, `src/core/copy.rs`, `src/core/format.rs`, `src/core/snapshot.rs`, `src/features/export/`, `src/features/transfer/`, `src/core/engine/drivers/clickhouse.rs` (streaming export), `src/core/storage/store.rs` (temporary file).

## Done

- DONE: Export of the full result, not only the visible page (backlog #37).
- DONE: Stable paging for export.
- DONE: Formulas are neutralised in CSV (#24).
- DONE: Export from chat with charts (#38).
- DONE: ClickHouse export streams `JSONCompactEachRowWithNamesAndTypes` through `chunk()`. Offline tests pass.
- DONE: Store writes go to a temporary file created with `create_new`, mode 0600 on Unix, `sync_all` before rename (`store.rs`).

## Open items

- GAP: The ClickHouse streaming format is not verified against a live ClickHouse server. No ClickHouse is installed in this sandbox.
- TODO: Check the export dialog in the app (not done in this session).
- TODO: Check file permissions of the temporary file on Windows (the 0600 mode applies only to Unix).

## Verification

- Offline: export and format tests in the default suite.
- Live: PostgreSQL and MySQL export tests in the live suite.

## Next steps

1. Run the ClickHouse export against a live server.
2. Check the export dialog in the app.
