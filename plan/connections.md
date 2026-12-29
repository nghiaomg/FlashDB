# Connections

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

Home screen connection cards, the sidebar Local and Explorer groups, the connection dialog, connection rename and delete, and session restore.

Main code: `src/app/home.rs` (`render_home_connections`, `tile`, `line`), `src/app/sidebar.rs` (`section_header`, thread-local fold state), `src/features/connections/connection_form.rs`, `src/features/connections/start.rs`, `src/features/connections/connection_fix.rs`, `src/app/session.rs`.

## Done

- DONE: Onboarding: start screen, sample data, slimmer connection dialog, system-language default on first run (backlog #55 to #58).
- DONE: Home connection cards in two equal columns. The add tile fills the row when the count is odd (`col_span_full()` for an even count). Commits `ee0b6e7`, `0932780`, `fa7d5ef`.
- DONE: Card content is left-aligned. `Button` centres its children, so the content is wrapped in a full-width `h_flex` (commit `a8bfa35`). Checked in the app on 2026-12-29.
- DONE: Sidebar section headers (Local, Explorer) fold. Collapse state lives in a thread-local for the session only. Checked in the app.
- DONE: Empty Explorer shows "no schemas" or the connect prompt (`explorer.noSchemas`).
- DONE: Connection rows show a tooltip and an accessible label (`sidebar.connectionActions`). Rows are focusable (`.tab_index(0)`).
- DONE: Delete from the row menu uses a confirmation dialog (`connectionList.deleteTitle`, `connectionList.deleteBody`). Checked in the app with Cancel.
- DONE: Rename (pencil) is always visible.
- DONE: Edit Connection form opens and saves. Checked in the app.
- DONE: Session restore keeps the open tabs (backlog #19).

## Open items

- GAP: "Show all (N)" opens a dialog list. The dialog has not been checked visually, because the test database has only one table.
- GAP: Connection rows are focusable, but keyboard navigation (arrow keys, Enter on a row) has not been tested.
- TODO: Check the sidebar scroll behaviour with many connections (scrollbar is thin and auto-hiding, commit `cbeb537`; not checked with more than one connection).
- GAP: The test connection needs its password typed again in every new sandbox session, because the sandbox keychain does not persist (environment limit, not a product bug).

## Verification

- Offline: `src/app/tests.rs` covers the tab and close behaviour. Connection form tests run in the default suite.
- Visual, 2026-12-29: home cards aligned, Explorer headings and connect state, delete confirmation, Edit Connection form, connected overview.

## Next steps

1. Check "Show all" with a database that has more than the listed number of tables.
2. Test keyboard navigation of the connection list.
