# Schema, ER diagram and table tools

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

Browsing tables, the ER diagram, table design (ALTER TABLE, foreign keys, roles, GRANT on PostgreSQL), schema comparison, the table health check, and migration impact analysis.

Main code: `src/features/schema/`, `src/features/table/`, `src/features/admin/`, `src/features/analyze/` (migration impact), `src/features/transfer/`.

## Done

- DONE: PostgreSQL administration: ALTER TABLE, foreign keys, role creation, GRANT (backlog #10).
- DONE: Migration impact analysis (backlog #13).
- DONE: Table cell viewer, sample data generation, sensitive-data masking (backlog #6).
- DONE: Foreign-key navigation: open a cell by its foreign key (backlog #21).
- DONE: ER diagram opens in a tab (`classic`). The request was "ER diagram in a tab instead of a dialog" (backlog #63, status pending in the task list). The screen is present; the visual check is not complete, so the backlog item is still open.
- DONE: Home screen "Tables (N)" panel lists the first tables and a "Show all" button that opens a searchable dialog (`TableListDelegate`).
- DONE: Table panel rows are left-aligned (commit `a8bfa35`). Checked in the app on 2026-12-29: `public / bk_shop`.

## Open items

- TODO: Backlog #63 (ER diagram in a tab). Close it after a visual check of the ER tab with a schema that has foreign keys.
- GAP: "Show all" dialog not visually checked (the test database has one table).
- GAP: Migration impact analysis has no visual check in this session.

## Verification

- Offline: schema tests in the default suite.
- Live: PostgreSQL tests against `shop` and `bktest`.

## Next steps

1. Create a second table with a foreign key in the test database and check the ER tab and "Show all".
2. Close backlog #63 when both pass.
