# FlashDB 0.1.7

Safer work on real data, and fewer steps in daily use.

## Data safety

- **Passwords and the API key** move to the system keychain. Where there is none,
  they stay in the settings file as before.
- **Read-only connections**, on by default for *Production*.
- **Transactions**: begin, commit and roll back from the editor, with a banner
  while one is open.
- **Dry run** before `INSERT` / `UPDATE` / `DELETE`: the statement is tried and
  rolled back, the changed rows are shown as `old → new`, and nothing is written
  until you press *Apply*.

## Fixed since 0.1.3

- *Explain* on a script of several statements ran the later ones for real. It
  now takes one statement.
- MySQL: a statement commented out with `#` still ran, and `1--1` was read as a
  comment.
- Chat mode: a comment in front of `COPY`, `DO`, `CALL` and similar statements
  got them past the check that guards accounts and passwords.
- CSV export: cells that a spreadsheet would run as a formula now start with
  `'`, which FlashDB removes again on import.
- The API key is no longer sent over plain HTTP, except to this computer.
- A `LIKE` filter finds values that contain a quote.

## Daily work

- Tabs, unfinished queries and the connection come back after a restart.
- A script shows one result per statement, and long reads load 1000 rows at a
  time with *Load more*.
- Foreign-key cells in a table open the referenced row (PostgreSQL and MySQL).
- *Test connection* shows each step, its time, and what to check when it fails.
- Chat mode: the sidebar buttons are aligned again.

## Upgrading

Passwords moved to the keychain cannot be read by an older version: after going
back to 0.1.3, type them again.

## Downloads

| System | File |
| ------ | ---- |
| Windows x64 | `flashdb-windows-x64.zip` |
| Linux x64 | `flashdb-linux-x64.tar.gz` |
| macOS (Apple silicon) | `flashdb-macos-arm64.tar.gz` |

These are plain archives, not installers, and the builds are not signed. See the
README for how to start them.

## Known limits

- Unsigned builds: macOS may ask again for keychain access after an update.
- Read-only for DuckDB, MongoDB and Redis is checked by the app, not the server.
- The Windows executable has no icon yet.
- Some features of the Tauri build are not ported yet, among them JSON backups
  of SQL databases and copying tables between two kinds of database.
