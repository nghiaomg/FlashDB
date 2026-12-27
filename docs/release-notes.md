# FlashDB 0.1.8

Installers, and updates from inside the app. For those coming from 0.1.3, this
release also brings the safety work of 0.1.7.

## Installing and updating

- A **setup program** for Windows, **FlashDB.app** in a disk image for macOS,
  and an **AppImage** and a **.deb** for Linux. The portable archives are still
  there.
- FlashDB now tells you when a newer release is out. Installed with the Windows
  setup program, as the macOS app or as the AppImage, it downloads the new
  version, installs it and restarts. Otherwise it opens the download page.
- The update waits while a transaction is open, table edits are not yet saved or
  a query is running.
- At start, the app asks GitHub for the newest release. Nothing about your
  databases is sent, and you can turn the check off under *Settings › About*.

**Coming from 0.1.3 or 0.1.7:** those versions do not look for updates, so
download this one yourself.

## Data safety (from 0.1.7)

- **Passwords and the API key** move to the system keychain. Where there is none,
  they stay in the settings file as before.
- **Read-only connections**, on by default for *Production*.
- **Transactions**: begin, commit and roll back from the editor, with a banner
  while one is open.
- **Dry run** before `INSERT` / `UPDATE` / `DELETE`: the statement is tried and
  rolled back, the changed rows are shown as `old → new`, and nothing is written
  until you press *Apply*.

## Daily work (from 0.1.7)

- Tabs, unfinished queries and the connection come back after a restart.
- A script shows one result per statement, and long reads load 1000 rows at a
  time with *Load more*.
- Foreign-key cells in a table open the referenced row (PostgreSQL and MySQL).
- *Test connection* shows each step, its time, and what to check when it fails.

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
- Chat mode: the sidebar buttons are aligned again.

## Upgrading

Passwords moved to the keychain cannot be read by a version older than 0.1.7:
after going back to 0.1.3, type them again.

## Downloads

| System | Installer | Portable |
| ------ | --------- | -------- |
| Windows x64 | `flashdb-windows-x64-setup.exe` | `flashdb-windows-x64.zip` |
| Linux x64 | `flashdb-linux-x64.AppImage`, `flashdb-linux-x64.deb` | `flashdb-linux-x64.tar.gz` |
| macOS (Apple silicon) | `flashdb-macos-arm64.dmg` | `flashdb-macos-arm64.tar.gz` |

The builds carry no code-signing certificate. On Windows, SmartScreen may ask:
*More info › Run anyway*. On macOS, the first start is refused: allow it under
*System Settings › Privacy & Security › Open Anyway*. `SHA256SUMS` lists the
checksum of every file.

## Known limits

- Unsigned builds: macOS may ask again for keychain access after an update.
- Read-only for DuckDB, MongoDB and Redis is checked by the app, not the server.
- The Windows executable has no icon yet.
- Some features of the Tauri build are not ported yet, among them JSON backups
  of SQL databases and copying tables between two kinds of database.
