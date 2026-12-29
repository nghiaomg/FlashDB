# Backup and restore

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

"Always backup before run query": the rows an UPDATE or DELETE touches are saved, compressed and encrypted before the statement runs, and can be restored from the History panel.

Main code: `src/core/backup/mod.rs`, `src/core/backup/seal.rs` (AES-256-GCM per frame, random file id bound into AAD, magic `FLDBBK02`, trailing bytes refused), `src/core/backup/restore.rs`, `src/core/service/backup.rs`, `src/core/storage/prefs.rs` (backup index: `push_backup`, `remove_backup`, `claim_restore`), `src/core/sql/dry_run.rs` (`Plan.assigned`), `src/features/query/history.rs` (backup tab), `src/features/transfer/backup.rs`.

## Done

- DONE: Backup before UPDATE and DELETE, with compression and AES-256-GCM encryption (backlog request, commit `1d648c8`).
- DONE: A backup is refused when a key column is updated, or when the writer cannot be planned.
- DONE: Every statement in a script is checked. A script that updates two tables is refused as one; two separate UPDATEs on two tables make two separate backups (live test `two_updates_on_two_tables_make_two_separate_backups`).
- DONE: Each entry records its database (`Entry.database`), whether it was changed (`Entry.changed`), and whether it was restored (`Entry.restored`, claimed with `claim_restore`).
- DONE: Index writes return `Result` and run under a mutex. The index loads entry by entry.
- DONE: Backup ids are validated (`is_id`).
- DONE: Restore honours cancellation through `restore_with_key(backend, run_key, id)`. The Stop button calls `service::query_cancel` with key `restore-{id}`.
- DONE: Backups larger than 1,000,000 rows are refused.
- DONE: Backup tab redesign: flattened confirmation, SQL tooltip, Copy and Trash icons, danger confirmation for delete (`backup.confirmDelete`).
- DONE: A backup without a database name is refused on restore (test `a_backup_without_a_database_name_is_refused_on_restore`).
- DONE: Live tests pass on the test PostgreSQL: 491 passed with the live suite (`bktest`, `bk_big` with 1,000,000 rows).

## Open items

- GAP: Legacy backups that have no database name cannot be restored.
- GAP: Scripts containing `DO` blocks are not split, so their backups are not per statement.
- GAP: Restore has no cancel test for MongoDB or Redis.
- GAP: `json_backups_restore_what_was_deleted` and the Mongo live tests need `FLASHDB_TEST_MONGO`. MongoDB is not installed in this sandbox.
- TODO: Visual check of the Stop button during a restore (not done in the screenshots of 2026-12-29).

## Verification

- Offline: `backup_tests.rs` runs in the default test run.
- Live: PostgreSQL with `bktest` (`bk_shop` 20,000 rows, `bk_big` 1,000,000 rows).
- CI: linux job uses `shop` as the database and skips the debugger tests.

## Next steps

1. Decide whether legacy backups without a database name should be restorable through a prompt for the database.
2. Add Mongo and Redis cancel tests for restore.
3. Visual check of the restore Stop button.
