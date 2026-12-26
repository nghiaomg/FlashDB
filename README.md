# FlashPostgre

A minimal multi-engine database GUI client. It connects to **PostgreSQL**,
**MySQL/MariaDB**, **DuckDB** (a file or `:memory:`), **MongoDB** and **Redis**
from one interface.

FlashPostgre is written entirely in Rust. The interface is built with
[GPUI](https://www.gpui.rs/) (the GPU-accelerated UI framework from Zed) and the
[GPUI Component](https://github.com/longbridge/gpui-component) widget set, pulled
in through the `gpui-kit` facade crate. There is no Node.js, web view, or
Tauri runtime.

---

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
- Settings persist as JSON in the platform config directory.

### Feature status

The GPUI port covers the core workflow above, including add row, CSV import,
header sorting, row delete, the advanced filter builder (filter groups, sort
order and joins), the PostgreSQL diagnostics tab (active queries, locks,
slow queries, table sizes, unused indexes, cache hit rates, cancel and
terminate, live refresh), the query history panel with its deleted-row and
rename tabs (copy, reopen in the editor, and rollback statements), and table and column
rename dialogs. The following features from the earlier Tauri build are
**not yet ported**, and are tracked as follow-up work:

- Rich EXPLAIN plan visualiser (the text plan tree is in place).
- Drag-and-drop of a CSV file onto the import dialog (choosing a file works).
- The newest/oldest sort toggle in the table toolbar.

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
    pg_types.rs        PostgreSQL OID labels and colours
    format.rs          Display formatting (intervals, dates, numbers)
    export.rs          CSV and JSON export
    workspace.rs       Snippets, history, theme, and layout records
  i18n/                en.rs and vi.rs catalogs; t / tv / tp lookups
build.rs               Writes the version string and build counter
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

### Docker (Linux build and tests)

```powershell
docker build -t flashpostgre-dev .
docker run --rm -v "${PWD}:/work" -v flashpostgre-target:/cache/target `
  -v flashpostgre-cargo:/usr/local/cargo/registry flashpostgre-dev cargo test
```

The image also contains mingw-w64 and the `x86_64-pc-windows-gnu` target, so
the Windows code path can be type-checked from Linux with
`cargo check --target x86_64-pc-windows-gnu`.

---

## Persisted data

Settings are stored as one pretty-printed JSON file:

- Windows: `%APPDATA%\dev.flashpostgre.app\flashpostgre.json`
- macOS: `~/Library/Application Support/dev.flashpostgre.app/flashpostgre.json`
- Linux: `~/.config/dev.flashpostgre.app/flashpostgre.json`

It holds `connections`, `activeConnectionId`, `snippets`, and the `preferences`
group (`queryHistory`, `deleteHistory`, `renameHistory`, `theme`, `language`,
`sidebarWidth`, `sidebarHeight`). This is the same location the Tauri build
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

`.github/workflows/release.yml` builds a release binary for Windows, Linux,
and macOS, packages each one, and attaches it to a draft GitHub release. It
runs on pushes to `develop` and on `v*` tags.

---

## Changes from the Tauri version

- The Svelte frontend and the Node-based tooling (`dev/`, `scripts/`,
  `npm run i18n:check`) are removed. Their checks are replaced by Rust unit tests.
- SQL formatting uses `sqlformat`, which produces slightly different output
  from `sql-formatter`. Formatting is still deterministic.
- The browser-based dev mock is gone. The app runs as a native window.
- Version strings come from `build.rs` (`1.YYYYMMDD.buildCount`).

## License

MIT
