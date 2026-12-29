# Query editor and results

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

The SQL and NoSQL editor, the dry run and preview before running a write, the result grid and its export, query history, transactions, and tabs.

Main code: `src/app/mod.rs` (`close_tab`, tab strip), `src/features/query/` (`history.rs`), `src/core/sql/dry_run.rs`, `src/core/sql/paging.rs`, `src/core/sql/dialect.rs`, `src/core/security/read_only.rs`, `src/core/service/query.rs`, `src/features/table/`.

## Done

- DONE: Read-only mode per connection, on by default for production (backlog #17). `query_read_only` and `query_once_read_only` set the session read-only and run the guard (#22, #23).
- DONE: Read-only bypass through quoted names and side-effect functions is blocked (#22).
- DONE: Formulas are neutralised in CSV export (#24).
- DONE: The Apply button is disabled when the dry run fails (#25). Real errors are not hidden inside a transaction.
- DONE: The preview shows the exact statement that will run. A warning says that a dry run cannot be undone (#26).
- DONE: Transaction controls and affected-row preview (#18).
- DONE: Multiple result tabs, row limit, and load more (#20).
- DONE: A tab with an open transaction in its own session cannot be closed. The status says `messages.openTransaction`. Test `a_tab_with_an_open_transaction_stays_open`.
- DONE: Tab strip scrolls horizontally, each tab has a maximum width of 220 px with an ellipsis, and "+" stays outside the strip.
- DONE: SQL and NoSQL editors are highlighted (backlog "Câu query thiếu highlight" and NoSQL highlight, commit `58caa3c`).
- DONE: Full SQL tooltip in history. Copy and Trash icons. Danger confirmation for deleting history (`history.confirmDelete`, `history.delete`). Rows are buttons.
- DONE: `effective_config` uses the saved profile plus the database the user picked (`src/core/service/mod.rs`), used by export and query.
- DONE: "Always backup before run" setting (see `backup.md`).

## Open items

- TODO: Visual check of the history panel, delete confirmation, and tab strip with many tabs. The tab strip has not been checked with overflow in the app.
- GAP: The `Apply` disabled state is covered by a test but has not been checked visually.
- GAP: Mongo and Redis read-only and dry run coverage is thinner than SQL (see `chat.md` for NoSQL destructive checks).

## Verification

- Offline: read-only, dry run and paging tests in the default suite.
- Live: 491 live tests passed on PostgreSQL and MySQL/Redis (`--include-ignored`, excluding debugger and Mongo).

## Next steps

1. Visual check of tab overflow and history delete confirmation.
2. Add NoSQL dry-run coverage.
