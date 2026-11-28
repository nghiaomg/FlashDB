# FlashDB

**A minimal, cross-engine database GUI client.** One window for PostgreSQL, MySQL/MariaDB, DuckDB, MongoDB and Redis — think *MongoDB Compass, but for your database*.

![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![Svelte 5](https://img.shields.io/badge/Svelte-5-FF3E00?logo=svelte&logoColor=white)
![TypeScript 5](https://img.shields.io/badge/TypeScript-5-3178C6?logo=typescript&logoColor=white)
![Rust 2021](https://img.shields.io/badge/Rust-2021-DEA584?logo=rust&logoColor=black)
![License: MIT](https://img.shields.io/badge/license-MIT-green)

FlashDB is a lightweight desktop database client built with **Tauri 2** and **Svelte 5 (runes)**. It provides a single, consistent workspace for browsing schemas, writing queries, inspecting execution plans and editing data across five database engines. The user interface is a Vite/TypeScript renderer; all database access lives in a Rust backend exposed through typed Tauri commands.

## Contents

- [Features](#features)
- [Supported engines](#supported-engines)
- [Tech stack](#tech-stack)
- [Prerequisites](#prerequisites)
- [Getting started](#getting-started)
- [Scripts](#scripts)
- [Release builds](#release-builds)
- [Architecture](#architecture)
- [Configuration and persistence](#configuration-and-persistence)
- [Localization](#localization)
- [Quality checks](#quality-checks)
- [Notes and limitations](#notes-and-limitations)
- [License](#license)

---

## Features

**Connection management**

- Saved connection profiles with environment grouping (`dev`, `staging`, `prod`, `local`, `custom`), colour coding and per-profile labels.
- Form and URL entry modes, TLS options, connection and statement timeouts.
- Test-before-save, connect/disconnect, and a single active connection shared across tabs.

**Schema exploration**

- Lazy-loaded tree: databases → schemas → tables/views → columns and indexes, with on-demand row counts.
- Table previews with pagination, sorting, column visibility and search.
- Context-menu actions such as copy-as-SELECT, drop and rename.

**Query workspace**

- Multi-tab editor with syntax formatting, SQL statement splitting and query history.
- `EXPLAIN` plan visualizer with a normalized plan tree, cost breakdown, bottleneck highlighting and node details.
- Saved snippet library with folders, tags and descriptions.

**Data editing**

- Inline cell editing and row deletion, applied as transactional batch statements.
- Add Row (`INSERT`) generation that skips defaulted columns.
- Advanced filter builder with grouped conditions and joins; CSV import.
- CSV and JSON export through the native "Save as" dialog (automatic Blob fallback in the browser).

**Operations and experience**

- PostgreSQL diagnostics monitor (`pg_stat_activity`, `pg_locks`, `pg_stat_statements`).
- Delete and rename history for recovery, undoable query execution flows.
- Light/dark themes with a frameless window and custom title bar.
- English and Vietnamese UI with live language switching.

---

## Supported engines

| Engine | Driver | Addressable as | Default schema |
| --- | --- | --- | --- |
| PostgreSQL | `tokio-postgres` 0.7 | `postgresql://user@host:5432/db` | `public` |
| MySQL / MariaDB | `mysql_async` 0.34 | `mysql://user@host:3306/db` | the database |
| DuckDB | `duckdb` 1 (bundled) | a `.duckdb` file, or `:memory:` | `main` |
| MongoDB | `mongodb` 3.9 | `mongodb://…` / `mongodb+srv://…` | the database |
| Redis | `redis` 1.7 | `redis://…` / `rediss://…` | `db0`–`dbN` |

DuckDB is compiled into the binary with its `bundled` feature — no server and no shared library are required. It opens the database file directly and creates parent directories as needed; `:memory:` creates a throwaway database that is discarded on disconnect.

MongoDB databases are presented as schemas and collections as tables. Documents are sampled to infer the column list (`_id` is treated as the primary key), and `listIndexes` supplies index definitions. Queries are JSON: either a raw command (`{ "find": "users", "filter": {} }`) or a convenience object (`{ "collection": "users", "operation": "find", "limit": 50 }`). Convenience operations include `find`, `findOne`, `aggregate`, `count`, `distinct`, write commands, `drop`, `rename`, `listIndexes`, `createIndex` and `dropIndexes`; server-side cursors are followed for up to 1000 documents per run.

Redis logical databases are presented as schemas (`db0`, `db1`, …) and keys as tables. The explorer uses `SCAN` (capped at 2000 keys) and renders strings, hashes, lists, sets, sorted sets and streams in the grid. The query editor accepts one command per line (`SET key value`, `HGETALL user:1`, `SCAN 0 MATCH session:*`) with shell-like quoting.

### How engines are unified

Everything above the driver layer sees only two shapes:

- **`{ columns, rows, affected }`** — every engine's values are converted to JSON for the grids, CSV exporter and inline editor. `int4` stays a number; `bigint`/`numeric`/`DECIMAL` become strings so JavaScript never truncates them; `json`/`jsonb`/MySQL `JSON` are parsed; booleans become booleans; date/time/timestamp/interval values render as text. MongoDB documents and Redis replies are converted to the same shape (BSON values become readable JSON, RESP replies are flattened per command).
- **A PostgreSQL-shaped `EXPLAIN` plan tree** — JSON plans from PostgreSQL, MySQL and DuckDB are normalized onto one structure, so a single visualizer renders all three. Each engine falls back to a plain-text plan when the JSON form is unavailable. MongoDB and Redis have no plan tree, so the Explain action is hidden for them.

Identifier quoting, casts, operators and introspection queries are selected per engine by `src/lib/dialect.ts`; components branch on the engine *kind* (`sql`, `document`, `keyvalue`) rather than on driver names.

---

## Tech stack

| Layer | Technology |
| --- | --- |
| Application shell | Tauri 2 (Rust, edition 2021, MSRV 1.77) |
| Renderer | Svelte 5 (runes) + Vite 6 |
| Language | TypeScript 5 (renderer), Rust 2021 (backend) |
| UI | Hand-rolled design tokens and primitives; inline SVG icon set |
| Database drivers | `tokio-postgres`, `mysql_async`, `duckdb` (bundled), `mongodb`, `redis` |
| Persistence | Rust JSON store (`src-tauri/src/store.rs`) |
| SQL formatting | `sql-formatter` 15, lazy-loaded |
| Internationalization | Typed catalogs with a build-time consistency check |

Tauri's webview has no Node runtime, so database drivers cannot run in the renderer. The data layer is therefore implemented in Rust (`src-tauri/src/db.rs` and `src-tauri/src/drivers.rs`), with one long-lived session per connection profile, TLS handling, statement and connection timeouts, and a simple-query fallback for statements that cannot be prepared (such as `BEGIN; … COMMIT;` blocks and `VACUUM`).

---

## Prerequisites

- **Node.js and npm** — the project uses ES modules and `tsx` scripts.
- **Rust 1.77+ with Cargo** — required for the desktop app and backend tests.
- **Tauri 2 system dependencies** for your platform. On Windows, use the MSVC toolchain from a *Developer Command Prompt for Visual Studio* (or run `vcvars64.bat` first); WebView2 is required. On Linux, install the usual WebKitGTK and GTK development packages; on macOS, install Xcode Command Line Tools.

The browser-only UI needs Node.js alone: the `/dev/` harness runs against a mock backend and requires no Rust build or database server.

---

## Getting started

```bash
# Install frontend dependencies
npm install

# Run the desktop app (Tauri compiles the Rust backend and starts Vite)
npm run tauri:dev

# Produce release installers
npm run tauri:build
```

To work on the UI without a native build:

```bash
npm run dev
```

- `http://localhost:5173/` loads the renderer only — the database backend is unavailable outside Tauri.
- `http://localhost:5173/dev/` loads the **browser harness**, which installs a mock `window.__TAURI_INTERNALS__` before the app boots. It seeds one profile per engine with its own schemas, datasets and plan/key shapes, so the SQL, document and key-value code paths can be exercised in a plain browser. Every renderer command is recorded on `window.__mockLog`, making generated SQL directly inspectable. Only `index.html` is bundled for production.

The connection dialog is shown on launch; cancel it or fill in a profile to continue.

---

## Scripts

| Script | Description |
| --- | --- |
| `npm run dev` | Vite dev server for the renderer (port 5173) |
| `npm run build` | Generate version, run `i18n:check` and `svelte-check`, then Vite build |
| `npm run check` | `svelte-check` type checking |
| `npm run i18n:check` | Translation catalog and hardcoded-text validation |
| `npm run preview` | Preview the production renderer build |
| `npm run version` | Regenerate `src/version.ts` |
| `npm run tauri:dev` | Run the desktop application in development mode |
| `npm run tauri:build` | Build release binaries and installers |
| `npm run tauri:build:win` | Build the Windows NSIS installer |

---

## Release builds

Pushing a `v*` tag (or starting the **Release Build** workflow manually) triggers
`.github/workflows/release.yml`, which builds native installers in parallel and
attaches them to a **draft** GitHub Release:

| Runner | Bundle |
| --- | --- |
| `windows-latest` | NSIS installer (`.exe`) |
| `ubuntu-22.04` | AppImage + Debian package |
| `macos-13` | `.app` + `.dmg` |

The workflow installs the Linux WebKitGTK/GTK dependencies, runs `npm ci`, and
uses `tauri-apps/tauri-action` with `src-tauri` as the project path. Manual runs
use a `draft-<run id>` tag so they never overwrite a version release. Published
artifacts should be reviewed before the draft release is finalized.

---

## Architecture

```
.
├── src/                        # Svelte 5 renderer
│   ├── App.svelte              # Top-level layout
│   ├── components/             # Screens, dialogs, grid, plan visualizer, UI primitives
│   ├── lib/                    # Tauri bridge, dialect rules, URL parsing, exporters, i18n
│   ├── stores/                 # Runes-based state (theme, connections, tabs, snippets)
│   ├── styles/                 # Design tokens and layout CSS
│   └── types/                  # Shared TypeScript types
├── src-tauri/                  # Rust backend
│   ├── tauri.conf.json         # Window setup and bundle configuration
│   ├── capabilities/           # Window and dialog permissions
│   └── src/
│       ├── main.rs / lib.rs    # Entry point, app state, command registration
│       ├── db.rs               # Session registry, value conversion, SQL helpers
│       ├── drivers.rs          # PostgreSQL, MySQL and DuckDB sessions; plan normalizers
│       ├── mongo.rs            # MongoDB session, JSON commands, BSON conversion
│       ├── redis_driver.rs     # Redis session, RESP shaping, SCAN and type previews
│       ├── store.rs            # JSON key/value store
│       └── commands.rs         # Tauri IPC commands
├── dev/                        # Browser harness with mock Tauri internals
├── docs/i18n.md                # Localization architecture
└── scripts/                    # Version generation and i18n checks
```

The renderer talks to the backend only through `src/lib/bridge.ts`. Commands cover connection management (`connection_test`, `connection_connect`, `connection_disconnect`, `connection_list`, `connection_active`), querying (`query_run`, `query_explain`, `query_run_batch`, `query_transaction`, `query_cancel`), introspection (`schema_databases` … `schema_preview`, `schema_count`), file export (`save_text_file`), window controls and the JSON store. Reply shapes are stable across all engines, so the same renderer logic drives every driver.

---

## Configuration and persistence

Application state is stored in `flashdb.json` in the OS-standard app config directory (for example `%APPDATA%/dev.flashdb.app` on Windows). It holds:

- `connections` and `activeConnectionId`
- `snippets`, including the five built-in starter snippets
- `preferences.{theme,language,queryHistory,deleteHistory,renameHistory,sidebarWidth,sidebarHeight}`

Display versions are generated automatically by `scripts/generate-version.ts` in the form `1.YYYYMMDD.buildCount`; the build counter is persisted in `.build-count`. The generated `src/version.ts` should not be edited by hand.

---

## Localization

The UI ships **English** and **Vietnamese**. The language is a persisted preference switched from the title bar and applied live, without a reload.

Catalogs live in `src/lib/i18n/{en,vi}.ts`; the Vietnamese catalog is typed from the English one, so missing or extra keys are compile errors. `npm run i18n:check` — part of `npm run build` — additionally rejects empty values, malformed plural pairs, undefined and orphaned keys, and user-facing text hardcoded anywhere in `src/`.

Engine-formatted values stay locale-neutral on the wire: intervals are decoded into typed parts and timestamps stay ISO-8601, with the renderer responsible for phrasing them in the active language. Backend messages are mapped to catalog keys, while genuine database errors pass through unchanged. See [docs/i18n.md](docs/i18n.md) for the full architecture.

---

## Quality checks

```bash
# Frontend: type check, catalog validation and production bundle
npm run build

# Backend: 31 unit tests covering SQL builders, dialect quoting,
# value/plan conversion, and in-process DuckDB, MongoDB and Redis behaviour
cd src-tauri && cargo test

# Browser harness: npm run dev, then open http://localhost:5173/dev/
```

The native save dialog, window controls and live connections to real database servers are exercised through `npm run tauri:dev` / `npm run tauri:build`; the browser harness and Rust tests cover everything that does not require a running server.

---

## Notes and limitations

- The diagnostics monitor is PostgreSQL-only; other engines show an explanatory callout.
- MongoDB and Redis do not provide an `EXPLAIN` plan tree; edits are made through the JSON/command query editor rather than inline grid editing.
- The frameless window uses custom minimize/maximize/close controls on every platform.
- Exports use a native save dialog in the desktop app and fall back to a Blob download in the browser.

---

## License

Released under the MIT License (see the `license` field in `package.json` and `Cargo.toml`).
