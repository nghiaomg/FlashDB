# FlashDB 0.1.3

The first release of FlashDB rewritten in Rust with GPUI. It replaces the Tauri
and Svelte app and reads its existing connection profiles.

## Highlights

- **Chat mode**: ask in plain words, review the SQL, run it. The AI agent is not
  given database accounts or passwords.
- **Classic mode**: explorer, query editor, table grids, charts, import and
  export.
- **PostgreSQL**: table and index forms, `ALTER TABLE`, grants, roles,
  maintenance and impact analysis.
- **MongoDB**: documents, schema, indexes, validation rules, explain and
  aggregation builder.
- **Data safety**: backups with a checksum (SQL, `pg_dump`, MongoDB and Redis as
  JSON) and an activity log with passwords masked.
- English and Vietnamese, light and dark.

## Downloads

| System | File |
| ------ | ---- |
| Windows x64 | `flashdb-windows-x64.zip` |
| Linux x64 | `flashdb-linux-x64.tar.gz` |
| macOS (Apple silicon) | `flashdb-macos-arm64.tar.gz` |

These are plain archives, not installers, and the builds are not signed. See the
README for how to start them.

## Known limits

- Passwords of saved connections are stored in the settings file in plain text.
- The Windows executable has no icon yet.
- Some features of the Tauri build are not ported yet, among them JSON backups
  of SQL databases and copying tables between two kinds of database.
