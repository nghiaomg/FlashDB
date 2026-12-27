# FlashDB

A minimal multi-engine database GUI client. It connects to **PostgreSQL**,
**MySQL/MariaDB**, **DuckDB** (a file or `:memory:`), **MongoDB** and **Redis**
from one interface.

FlashDB is written entirely in Rust. The interface is built with
[GPUI](https://www.gpui.rs/) (the GPU-accelerated UI framework from Zed) and the
[GPUI Component](https://github.com/longbridge/gpui-component) widget set, pulled
in through the `gpui-kit` facade crate. There is no Node.js, web view, or
Tauri runtime.

## Install

Download the archive for your system from the
[latest release](https://github.com/nghiaomg/FlashDB/releases/latest), unpack it
and run `flashdb`.

| System | File | Notes |
| ------ | ---- | ----- |
| Windows x64 | `flashdb-windows-x64.zip` | The build is not signed, so SmartScreen may ask: *More info › Run anyway*. |
| Linux x64 | `flashdb-linux-x64.tar.gz` | Built on Ubuntu 22.04. Needs a Vulkan driver and the usual X11 or Wayland libraries. |
| macOS (Apple silicon) | `flashdb-macos-arm64.tar.gz` | A plain executable, not signed or notarised. Run `xattr -d com.apple.quarantine flashdb` once, then `./flashdb`. |

---

## Two modes

**Chat** (the default): ask in plain words. The model proposes SQL as cards you
run or decline, and the results appear in the conversation. Set it up under
*Settings › AI Agent* with an Anthropic key, or any OpenAI-compatible server
(OpenAI, OpenRouter, Ollama, …). SQL connections only.

- Table and column names are sent to the model. Result rows are not, unless you
  turn on *AI sees results*.
- *Auto-run reads* is off by default. When on, read-only scripts run without
  asking, inside a read-only transaction that the database enforces.
- Database accounts and passwords are not given to the model. Scripts that
  reach for credential catalogs, server files, other sessions or account
  statements are refused, known secrets are cut from everything sent, and
  results and error messages are masked. These checks cannot see into a view or
  function that already exists, so connect the chat with a database login that
  has only the rights it needs.
- The API key and the conversations are saved in the settings file in plain text.

**Classic**: the explorer, query tabs and table grids described below.

## Features

- **Connection profiles** grouped by environment (prod, staging, dev, local,
  custom) with an accent colour per group. Profiles can be created from fields
  or from a connection URL (`postgres://`, `mysql://`, `mariadb://`,
  `mongodb://`, `mongodb+srv://`, `redis://`, `rediss://`, `duckdb://`).
- **Schema explorer**: databases, schemas, and tables are loaded lazily when
  you expand them.
- **Query editor** with SQL formatting, run, and EXPLAIN. Results appear in a
  data grid. Each run is recorded in query history.
- **Table browser**: paged rows (100 per page), a quick text filter across
  columns, and CSV or JSON export.
- **Inline cell editing** for tables with a primary key. Double-click a cell,
  type, and press Enter. Changes are staged, shown in a SQL preview, and then
  applied in one transaction. Primary-key columns are read-only.
- **Snippets**: save a query as a named snippet, organise it into folders, and
  reopen it from the sidebar.
- **Localisation**: English and Vietnamese, switchable at runtime.
- **Light and dark themes.**
- **Query builder**, filter builder, result charts and CSV/JSON/XLSX import and
  export.
- **Sensitive-data masking** in table grids.
- **SSH tunnels** and TLS, including client certificates.
- **Activity log** of what was run, with passwords masked; filter, search and
  export it. Statements that spell out a password are kept out of the query
  history.
- Settings persist as JSON in the platform config directory.

### Tools (Ctrl/Cmd+K)

- **Server monitor** for PostgreSQL, MySQL and Redis sessions.
- **ER diagram** and **schema check**, using the database's own foreign keys.
- **Compare** two schemas or row sets and run the generated SQL.
- **Backup and restore**: SQL databases as scripts (and
  `pg_dump`/`pg_restore`), MongoDB and Redis as JSON files. Each file carries a
  checksum that is verified before a restore.
- **Profile** a result's columns and time a read-only query.
- **PostgreSQL administration**: table and index forms, `ALTER TABLE`, grants,
  roles, `VACUUM`/`REINDEX`, and *impact analysis* of what depends on a table or
  column before it is dropped.
- **MongoDB tools**: documents, sampled schema, indexes (including TTL and
  wildcard), validation rules, explain and an aggregation builder.

Some features of the last Tauri build are not ported yet, among them JSON
backups of SQL databases and copying tables between two kinds of database.

---

## Supported engines

| Engine            | Driver                                   | Notes |
| ----------------- | ---------------------------------------- | ----- |
| PostgreSQL        | `tokio-postgres` 0.7 + `postgres-native-tls` | TLS modes `off`, `prefer`, `require`. Statement and connect timeouts. |
| MySQL / MariaDB   | `mysql_async` 0.34 (minimal features)    | Plans normalised for the grid. |
| DuckDB            | `duckdb` 1 (bundled)                     | Compiles DuckDB from source, which is slow on the first build. |
| MongoDB           | `mongodb` 3.x                            | Collections browsed as tables. |
| Redis             | `redis` 1.x (tokio, connection manager)  | Key browsing via the schema explorer. |

Every engine is reached through one `Conn` enum in
`src/backend/drivers.rs`, so the UI never branches on driver specifics beyond
the dialect helpers in `src/domain/dialect.rs`.

---

## Project layout

```
src/
  main.rs              GPUI entry point
  app/                 GPUI views: window shell, sidebar, query and table tabs,
                       connection dialog, snippets, grid delegate
  backend/             Database access (async, tokio runtime)
    db.rs              Shared types, identifier quoting, value decoding
    drivers.rs         Per-engine connection enum
    service.rs         Command layer returning JSON-shaped replies
    store.rs           JSON settings store with dotted keys
    prefs.rs           Typed accessors over the store
    mongo.rs, redis_driver.rs
  domain/              Pure logic, unit tested
    connection_url.rs  URL parsing and formatting
    profile.rs         Connection profiles and environments
    sql_builders.rs    UPDATE/INSERT/DELETE and filter SQL
    sql_format.rs      SQL formatting (sqlformat crate)
    pg_types.rs        PostgreSQL OID type families
    format.rs          Display formatting (intervals, dates, numbers)
    export.rs          CSV and JSON export
    workspace.rs       Snippets, history, theme, and layout records
  i18n/                en.rs and vi.rs catalogs; t / tv / tp lookups
build.rs               Static C++ runtime for Windows GNU cross-builds
assets/icons/          Application icons
Dockerfile             Linux build and test environment
```

---

## Getting started

### Prerequisites

- Rust stable (edition 2024).
- Linux: the system libraries listed in the `Dockerfile` (fontconfig,
  freetype, xkbcommon, wayland, X11/xcb, vulkan, alsa, zstd, clang, cmake).
- Windows: the MSVC toolchain (Visual Studio Build Tools, C++ workload).
- DuckDB is bundled, so a C++ compiler is required on every platform.

### Build and run

```powershell
cargo run
```

### Tests

```powershell
cargo test
```

Some tests need database servers and are skipped by default. Set
`FLASHDB_TEST_PG` (user `postgres`, password `test`, database `shop`) and
`FLASHDB_TEST_MYSQL` (user `flash`, password `test`, database `shop`) to their
hosts, `FLASHDB_TEST_MONGO` and `FLASHDB_TEST_REDIS` to servers without
authentication (their test databases are emptied), and add `-- --include-ignored`. `.github/workflows/ci.yml` does this on
Linux, and runs the other tests on Windows and macOS.

### Docker (Linux build and tests)

```powershell
docker build -t flashdb-dev .
docker run --rm -v "${PWD}:/work" -v flashdb-target:/cache/target `
  -v flashdb-cargo:/usr/local/cargo/registry flashdb-dev cargo test
```

The image also contains mingw-w64 and the `x86_64-pc-windows-gnu` target, so
the Windows code path can be type-checked from Linux with
`cargo check --target x86_64-pc-windows-gnu`.

---

## Persisted data

Settings are stored as one pretty-printed JSON file:

- Windows: `%APPDATA%\dev.flashdb.app\flashdb.json`
- macOS: `~/Library/Application Support/dev.flashdb.app/flashdb.json`
- Linux: `~/.config/dev.flashdb.app/flashdb.json`

It holds `connections`, `activeConnectionId`, `snippets`, and the `preferences`
group (`queryHistory`, `deleteHistory`, `renameHistory`, `theme`, `language`,
`sidebarWidth`, `sidebarHeight`, `activityLog`). This is the same location the Tauri build
used, so existing profiles are read unchanged.

Passwords are stored in this file in plain text, as they were before.

---

## Localisation

The language is a persisted preference (`preferences.language`) and can be
switched at runtime. Catalogs live in `src/i18n/en.rs` and `src/i18n/vi.rs`.
Every key must exist in both, and the unit tests in `src/i18n/mod.rs` enforce
that. See [docs/i18n.md](docs/i18n.md).

---

## Releases

`.github/workflows/release.yml` builds a release binary for Windows, Linux and
macOS on a `v*` tag and attaches the archives to a draft GitHub release with the
notes in [docs/release-notes.md](docs/release-notes.md). Run by hand
(*workflow_dispatch*), it only builds and keeps the archives as workflow
artifacts.

---

## Changes from the Tauri version

- The Svelte frontend and the Node-based tooling (`dev/`, `scripts/`,
  `npm run i18n:check`) are removed. Their checks are replaced by Rust unit tests.
- SQL formatting uses `sqlformat`, which produces slightly different output
  from `sql-formatter`. Formatting is still deterministic.
- The browser-based dev mock is gone. The app runs as a native window.
- The version shown under *Settings › About* is the one in `Cargo.toml`.

## License

MIT
