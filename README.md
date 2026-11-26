# FlashPostgre v2

A minimal database GUI client — think "MongoDB Compass, but for your database".
It speaks **PostgreSQL**, **MySQL/MariaDB**, **DuckDB** (embedded files or
`:memory:`), **MongoDB** and **Redis** from the same UI.

**v2 is a 1:1 port of the Electron + React v1 app onto Tauri 2 + Svelte 5.** Every
screen, control, and piece of business logic from `../v1` is preserved: connection
profiles with environment grouping, the lazy schema explorer with row counts and
context menus, the snippet library, the query editor with history + rollback
history, EXPLAIN plan visualiser, the data explorer with inline editing and
transactional batch UPDATE, CSV import, and CSV/JSON export.

---

## Tech stack

| Layer            | v1 (Electron)                     | v2 (Tauri)                                     |
| ---------------- | --------------------------------- | ---------------------------------------------- |
| Shell            | Electron 33                       | **Tauri 2** (Rust)                             |
| Renderer         | React 18 + Vite 6                 | **Svelte 5 (runes)** + Vite 6                  |
| UI kit           | `@radix-ui/themes` 3              | Hand-rolled design tokens + primitives         |
| Icons            | `@radix-ui/react-icons`           | `src/components/Icon.svelte` (inline SVG set)  |
| Language         | TypeScript 5                      | TypeScript 5 (+ Rust 2021)                     |
| DB driver        | `pg` 8 (Node)                     | `tokio-postgres` 0.7, `mysql_async` 0.34, `duckdb` 1 (bundled), `mongodb` 3, `redis` 1 |
| Persistent store | `electron-store` 8 (JSON file)     | Rust JSON store (`src-tauri/src/store.rs`)     |
| SQL formatter    | `sql-formatter` 15 (lazy-loaded)  | unchanged (lazy-loaded)                        |

### Why Rust for the data layer

Tauri's frontend runs in a webview with **no Node runtime**, so `pg` cannot run in
the renderer. The database layer was re-implemented in Rust
(`src-tauri/src/db.rs`) against `tokio-postgres`, keeping the same behaviour:
one long-lived client per connection profile, the same `ssl` handling
(`require`/`prefer` → TLS with certificate verification disabled, matching v1's
`rejectUnauthorized: false`), the same `statement_timeout` and
`connectionTimeoutMillis`, and statements executed through the extended protocol
with a simple-query fallback for statements that cannot be prepared
(`BEGIN; … COMMIT;` blocks, `VACUUM`, …).

---

## Localization

The UI ships **English** and **Vietnamese**. The language is a persisted
preference (`preferences.language`) with a switcher in the title bar; switching
re-renders the affected subtrees live, with no reload.

Catalogs live in `src/lib/i18n/{en,vi}.ts` and are grouped by the screen that
owns each string. The Vietnamese catalog is typed from the English one, so a
missing or extra key is a compile error, and `npm run i18n:check` (part of
`npm run build`) additionally fails on empty values, malformed plural pairs,
keys referenced by `t()` that no catalog defines, keys no source file references
any more, and user-facing text still hardcoded **anywhere in `src/`** — every
screen, dialog, module and template expression is scanned, in any quote style,
with no allowlist of "converted" files to hide behind. A `--` comment header
does not get a pass for looking like SQL, and a literal that interpolates `t()`
is the one shape allowed to carry English words. Each rule is exercised by
planting the leak back, so the check fails on the four leaks it was built to
close. The messages the Rust backend returns are localized too: `te(message)`
maps the canonical driver sentences onto catalog keys and passes real database
errors through byte-for-byte, and text from anywhere else the catalogs cannot
reach — the JSON parser's own message, for one — is replaced by a catalog
sentence instead of being echoed to the user.

Values the engine formats — an interval, a timestamp — are **not** phrased by the
backend. DuckDB's typed interval and PostgreSQL's interval *text* are both
decoded into locale-neutral parts (`{"__interval":{...}}`), timestamps stay ISO,
and the renderer turns those into words through the catalogs, while a copy or an
export carries the neutral ISO-8601 form. See [`docs/i18n.md`](docs/i18n.md) for
the architecture, that value/word boundary, the key conventions, the generated
SQL comment headers, the snippet library's prose-vs-SQL split (a starter
snippet's `--` comment lines translate, its SQL does not), and the handful of
strings that stay verbatim on purpose (SQL statements, the SQL half of a snippet
body, engine plan node names, allowlisted proper nouns).

---

## Supported engines

| Engine                  | Driver                | Addressable as                       | Default schema |
| ----------------------- | --------------------- | ------------------------------------ | -------------- |
| PostgreSQL              | `tokio-postgres` 0.7  | `postgresql://user@host:5432/db`     | `public`       |
| MySQL / MariaDB         | `mysql_async` 0.34    | `mysql://user@host:3306/db`          | the database   |
| DuckDB                  | `duckdb` 1 (bundled)  | a `.duckdb` file, or `:memory:`      | `main`         |
| MongoDB                 | `mongodb` 3.9         | `mongodb://…` / `mongodb+srv://…`    | the database   |
| Redis                   | `redis` 1.7           | `redis://…` / `rediss://…`           | `db0`–`dbN`    |

DuckDB is compiled into the binary (`duckdb`'s `bundled` feature — no server, no
shared library), and it opens the database file directly, creating parent
directories as needed. `:memory:` gives a throwaway database that disappears when
the profile disconnects.

MongoDB databases appear as schemas and collections as tables; documents are
sampled to infer the column list (`_id` is the primary key), and `listIndexes`
supplies the index definitions. Queries are JSON: write a raw MongoDB command
(`{ "find": "users", "filter": {} }`) or a convenience object
(`{ "collection": "users", "operation": "find", "limit": 50 }`). Convenience
operations cover `find`, `findOne`, `aggregate`, `count`, `distinct`, the write
commands, `drop`, `rename`, `listIndexes`, `createIndex` and `dropIndexes`.
Server-side cursors are followed up to 1000 documents per run.

Redis logical databases appear as schemas (`db0`, `db1`, …) and keys as tables.
The explorer uses `SCAN` (capped at 2000 keys); the data grid renders the value
shape for strings, hashes, lists, sets, sorted sets and streams. The query editor
takes one command per line (`SET key value`, `HGETALL user:1`, `SCAN 0 MATCH
session:*`), with shell-like quoting. Every operation `SELECT`s its logical
database under a mutex first, because a multiplexed connection shares state.

### How the engines are unified

`src-tauri/src/drivers.rs` is the engine layer. [`Conn`](src-tauri/src/drivers.rs) owns one live
session per profile — `tokio-postgres` multiplexes its client internally, MySQL
holds one `mysql_async::Conn`, DuckDB holds a `duckdb::Connection` behind a
`std::sync::Mutex` and runs every call on a blocking thread (`Connection` is
`Send` but not `Sync`), MongoDB owns a `mongodb::Client`, and Redis holds a
connection manager behind an `AsyncMutex` so `SELECT` cannot race. `src-tauri/src/db.rs` keeps
the profile registry plus the engine-independent pieces (the `ResultSet` shape,
the PostgreSQL value conventions, the SQL text helpers).

Everything above the driver layer sees two shapes and nothing else:

* **`{ columns, rows, affected }`** — every engine's values are converted to the
  JSON the grids, CSV exporter and inline editor already consumed. `int4` stays a
  number, `bigint`/`numeric`/`DECIMAL` become strings (so JavaScript never
  truncates them), `json`/`jsonb`/MySQL `JSON` are parsed, booleans become
  booleans, and `date`/`time`/`timestamp`/`interval` render as text. MySQL has no
  numeric type OIDs, so its columns report oid `0` and fall back to text
  rendering; MongoDB documents and Redis replies are converted to the same
  `{ fields, rows }` shape (BSON values become readable JSON, RESP2/RESP3 replies
  are flattened per command).
* **A PostgreSQL-shaped `EXPLAIN` plan tree** — `EXPLAIN (FORMAT JSON)` on
  PostgreSQL, `EXPLAIN FORMAT=JSON` on MySQL and `EXPLAIN (FORMAT JSON)` on
  DuckDB are each normalised onto `[{ Plan: { 'Node Type', 'Total Cost',
  'Plan Rows', Plans } }]`, so the existing plan visualiser (cost breakdown,
  bottleneck highlighting, node details) renders all three. Each engine also
  falls back to the plain text plan when its JSON form is unavailable. DuckDB's
  `SCREAMING_SNAKE` operators are title-cased (`SEQ_SCAN` → `Seq Scan`) to match
  the PostgreSQL vocabulary the visualiser is written against. MongoDB and Redis
  have no plan tree; the Explain action is hidden and the backend rejects it.

### Dialect-aware UI

`src/lib/dialect.ts` is the renderer's single source of dialect truth and
`src/stores/connections.svelte.ts` exposes `kindOf(id)` / `activeKind` for the
components. What changes per engine:

* **Identifiers** — MySQL quotes with backticks, PostgreSQL and DuckDB with ANSI
  double quotes. Every generated statement (inline-edit `UPDATE`/`DELETE`, Add
  Row `INSERT`, filter `WHERE`, join clauses, drop/rename, “copy as SELECT”) goes
  through it.
* **Casts and functions** — `::text` / `CONVERT(x USING utf8mb4)` /
  `CAST(x AS VARCHAR)`, `::jsonb` / `::JSON`, `gen_random_uuid()` / `UUID()` /
  `uuid()`.
* **Operators** — PostgreSQL and DuckDB have `ILIKE`; MySQL's `LIKE` is already
  case-insensitive, so the filter builder hides the `I`-less operators there.
* **Introspection** — `pg_database`/`pg_indexes` for PostgreSQL,
  `information_schema` + a rebuilt index definition (`GROUP_CONCAT` over
  `information_schema.statistics`) for MySQL, and catalog-scoped
  `information_schema` for DuckDB. PostgreSQL additionally falls back to the
  physical `ctid` system column so inline editing works on heap tables without a
  primary key; MySQL and DuckDB have no equivalent, so those rows are read-only.
* **Diagnostics** — the Monitor tab's `pg_stat_activity` / `pg_locks` /
  `pg_stat_statements` views are PostgreSQL-only; other engines show a callout
  instead.
* **Document and key-value engines** — MongoDB keeps the same explorer and grid,
  with regex filtering instead of SQL `WHERE`, and hides inline editing, Add Row,
  CSV import and the SQL-only filter builder; edits go through the JSON query
  editor. Redis hides the search and sort affordances (they would force full
  scans), renders each key's native value shape with per-type counts, and
  executes commands from the query editor one line at a time. The engine kind (`sql`, `document`,
  `keyvalue`) comes from `dialect.ts`, so Svelte components branch on the kind
  rather than on driver names.

---

## Project layout

```
v2/
├── src-tauri/                     # Rust backend (replaces electron/)
│   ├── Cargo.toml
│   ├── tauri.conf.json            # window: frameless 1280x800, min 960x600
│   ├── capabilities/default.json  # window-control + dialog permissions
│   └── src/
│       ├── main.rs                # binary entry
│       ├── lib.rs                 # app setup, state, command registration
│       ├── db.rs                  # session registry + PostgreSQL value → JSON
│       ├── drivers.rs             # all five engines behind one Conn
│       ├── mongo.rs               # MongoDB session, JSON commands, BSON → JSON
│       ├── redis_driver.rs        # Redis session, RESP shaping, SCAN/type previews
│       ├── store.rs               # JSON key/value store + default snippets
│       └── commands.rs            # every IPC command (see mapping below)
├── src/
│   ├── main.ts                    # mounts <App>, imports the stylesheets
│   ├── App.svelte                 # top-level layout
│   ├── version.ts                 # generated by scripts/generate-version.ts
│   ├── types/index.ts             # shared types (ported verbatim)
│   ├── lib/
│   │   ├── bridge.ts              # Tauri invoke bridge (replaces window.flashpostgre)
│   │   ├── store.ts               # renderer store wrapper
│   │   ├── postgresUrl.ts         # URL ↔ form parser/formatter  (unchanged)
│   │   ├── connectionUrl.ts       # driver-aware connection strings
│   │   ├── dialect.ts             # per-engine quoting / casts / operators
│   │   ├── sqlBuilders.ts         # safe UPDATE/DELETE/filter/join builders (dialect-aware)
│   │   ├── exporters.ts           # CSV / JSON export (now the native save dialog)
│   │   ├── sqlFormat.ts           # sql-formatter wrapper (unchanged)
│   │   └── format.ts              # shared cell formatting helpers
│   ├── stores/                    # replaces src/hooks/*.ts (React hooks → runes)
│   │   ├── theme.svelte.ts
│   │   ├── connections.svelte.ts
│   │   ├── tabs.svelte.ts
│   │   └── snippets.svelte.ts
│   ├── styles/
│   │   ├── radix.css              # Radix design tokens + component primitives
│   │   └── global.css             # layout CSS (ported from v1)
│   └── components/
│       ├── ui/{Dialog,Menu,Tip}.svelte
│       ├── Icon.svelte, CellText.svelte, SearchableSelect.svelte
│       ├── Titlebar / Statusbar / EmptyState / TabBar
│       ├── Sidebar / ConnectionList / SidebarTree / ConnectionDialog
│       ├── SnippetsPanel / SnippetDialog
│       ├── QueryTab / ResultView / QueryPlanVisualizer
│       ├── TableTab / DataExplorer / DataCell / ApplyDialog
│       └── AddRowDialog / CsvImportDialog / FilterBuilderDialog
└── scripts/generate-version.ts    # version generator (ported)
```

---

## IPC → command mapping

Every channel v1 exposed on `window.flashpostgre` has a Rust command with the same
name (Tauri converts command arguments to camelCase, keeping the names below
identical to the v1 IPC channels):

| v1 IPC channel        | v2 command                                       |
| --------------------- | ------------------------------------------------ |
| `store:get/set/delete`| `store_get` / `store_set` / `store_delete`        |
| `window:*`            | `window_minimize` … `window_get_initial_theme`    |
| `connection:*`        | `connection_test` / `connect` / `disconnect` / `list` / `active` |
| `query:run`           | `query_run`                                       |
| `query:explain`       | `query_explain`                                   |
| `query:runBatch`      | `query_run_batch`                                 |
| `query:transaction`   | `query_transaction`                               |
| `query:cancel`        | `query_cancel`                                    |
| `schema:*`            | `schema_databases` … `schema_preview`, `schema_count` |
| — (Blob download)     | `save_text_file` (native save dialog)             |

The reply shapes are unchanged, so the ported renderer logic works as-is, e.g.
`{ ok, rows, fields: [{ name, dataTypeID }], rowCount, elapsedMs, command }`.

---

## Behaviour differences vs v1

These are the deliberate, verified deviations. Everything else is a 1:1 port.

### Bug fixes carried over from v1

Two defects were found while driving the ported UI against a mock backend and
fixed here (v1 still has both):

1. **Re-opened table tabs showed an empty grid.** The data grid's initial load
   was only triggered by a change of the selected-column list. Because that list
   is persisted in the tab record, reopening a table tab mounted the grid with
   the list already populated, nothing changed, and no query ran — the grid sat
   on “…” rows with no data. `DataExplorer` now always performs one initial load.
2. **Runaway update loop in the table tab.** The “persist local UI state into
the tab record” effects re-read their own callbacks/objects, which the store
re-creates on every write, so each write re-ran the effect that produced it.
Opening a table tab pegged the renderer until it crashed. The parent-facing
calls are now made through `untrack(...)`, so those effects only re-run when
their own state changes.

### Deliberate differences

1. **Frameless on every platform.** v1 used `hiddenInset` on macOS to keep the
   native traffic lights. v2 draws its own minimise / maximise / close buttons
   everywhere, so the title bar looks identical across platforms.
2. **Exports use a native "Save as" dialog** (`save_text_file`) instead of a
   browser Blob download. In a plain browser (`npm run dev`) it falls back to a
   Blob download automatically.
3. **Window reveal.** The window starts hidden and the renderer shows it after the
   themed shell has painted, so dark-mode users get no white flash. A 6-second
   Rust-side safety net reveals it if the renderer errors out.
4. **Value decoding is type-driven, not decoder-driven.** Statements run through
   the text protocol and each value is converted to JSON by column type — the
   same conventions `pg` uses: int → number, bigint/numeric → string,
   json/jsonb → parsed object, bool → boolean, arrays → parsed arrays. Unlike a
   fixed decoder set, exotic types (enums, inet, citext, tsvector, …) still come
   through as their text form instead of collapsing to NULL. `interval` is the
   exception, because its text form is language-dependent: it is decoded into
   locale-neutral parts (`{"__interval":{...}}`) that the renderer phrases, so a
   Vietnamese user never meets the server's `1 year 2 mons`.
5. **Timestamps render as text.** `pg` handed `TIMESTAMP` to JS as a `Date`
   object (which the grid stringified as a quoted ISO string); v2 shows the
   server's own `YYYY-MM-DD HH:MM:SS[.fff]` text, which round-trips cleanly
   through the inline editor's SQL literals.
6. **Multiple statements in one `query:run`.** v1's `pg` call returned an array
   of results for a multi-statement script, which the IPC layer then failed to
   serialise; v2 runs the whole script and returns the last row-returning result
   (v1's `query:runBatch` path is unchanged and still used for multi-statement
   input).
7. **Inherited quirk kept on purpose:** as in v1 the connection dialog opens on
   every launch (`useState(connections.length === 0)` was evaluated while the
   connection list was still empty), so the first thing to do is Cancel or fill
   it in. Say the word if you'd rather it only appear when there are no saved
   profiles — it is a one-line change in `App.svelte`.

---

## Verification

* `npm run build` — version generate + `npm run i18n:check` + `svelte-check`
  (0 errors) + Vite build.
* `cargo check` / `cargo test` in `src-tauri/` — 31 unit tests covering identifier
  quoting per dialect, MySQL literal escaping, the DuckDB target resolution,
  `ORDER BY` validation, comment-skipping keyword detection, array literal
  parsing, the text → JSON value conversion, the plan normalisers for both MySQL
  and DuckDB, and the interval boundary (`drivers::tests::
  intervals_are_locale_neutral_on_the_wire` and `db::tests::
  pg_intervals_are_locale_neutral_on_the_wire` — the PostgreSQL decoder across
  `postgres` / `postgres_verbose` / `iso_8601` text, the `interval[]` element
  path, and the verbatim fallback for a style it does not know).
  `drivers::tests::duckdb_session_end_to_end` additionally drives **the real
  engine in-process** (bundled DuckDB): DDL, `INSERT`, `SELECT` with value
  conversion (including an `INTERVAL` column), schema/table/column/count
  introspection, preview with `LIMIT`/`OFFSET`, a rolled-back transaction, a
  committed transaction and `EXPLAIN`. The MongoDB tests cover URI building
  (credentials, TLS, SRV), JSON statement splitting, raw command parsing and the
  convenience command builder; the Redis tests cover command tokenization,
  logical-DB parsing, URL building, RESP flattening (HGETALL, ZRANGE, SCAN) and
  the per-type column/count/preview paths.
* **Browser harness (`dev/`)**: `npm run dev`, then open
  `http://localhost:5173/dev/`. The page installs a mock `window.__TAURI_INTERNALS__`
  (see `dev/mock-tauri.ts`) before the real app boots, so the entire UI runs in a
  plain browser without a Rust build or a database server. It seeds one profile
  per engine — PostgreSQL, MySQL, DuckDB, MongoDB and Redis — each with its own
  schema list, datasets and plan/key shapes, so switching engines exercises the
  dialect code paths and the document/key-value branches.
  Every command the renderer sends is recorded on `window.__mockLog`, which makes
  the generated SQL (`UPDATE … WHERE`, batch-update transaction, `INSERT`, filter
  `WHERE`, exports, and the quoting in each) directly inspectable. The harness is
  dev-only: Vite bundles just `index.html` for production builds.

The harness exercised: connection dialog (driver picker + URL mode), sidebar +
explorer tree, query run, EXPLAIN plan visualiser (cost breakdown + node
details) for all three plan shapes, result grid, CSV/JSON export contents, table
preview, inline cell edit → transactional batch `UPDATE`, Add Row `INSERT`
generation (defaulted columns skipped), filter builder (joins/conditions →
`WHERE`), diagnostics monitor, theme toggle + persistence, snippet create/insert,
and tab management.

For the multi-engine work specifically the harness drove, on **Mock MySQL**:
connecting (status bar reads `MySQL`, tree lists `app`/`shop` and auto-expands
`app`), previewing `app.customers` (7 columns, `PK id`), and editing a cell inline
— the recorded SQL was
``UPDATE `app`.`customers` SET `name` = 'Customer TWO' WHERE `id` = '2'`` run
inside one transaction. On **Mock DuckDB**: connecting (status bar reads
`DuckDB`, tree lists `main`), previewing `main.events` (no phantom `ctid`
column), and running `EXPLAIN` on `SELECT * FROM "main"."events" WHERE ok`,
which rendered as `Query Plan → Projection → Seq Scan on events`. Switching back
and forth also verified the tree reloads per connection.

On **Mock MongoDB**: connecting shows the `admin`/`analytics` databases and
auto-expands `analytics`; `analytics.users` previews its sampled columns with
`_id` marked `PK`, the read-only callout appears, and Add Row, CSV import and
the advanced filter builder are absent. Typing `Alice` in the search box sends
a `$or` / `$regex` filter (recorded in `window.__mockLog`) and narrows the grid
to one document. A JSON find command
(`{"database":"analytics","collection":"users","operation":"find","filter":{"name":{"$regex":"^A"}}}`)
runs from the query tab, which hides Explain/Format and shows the JSON-specific
hint. On **Mock Redis**: connecting lists `db0` and its keys; `user:1` previews
the hash as `field`/`value` rows, with no search, sort, Add Row or filter
builder, and the key-value read-only callout. `HGETALL user:1` returns the three
fields, and a two-line `PING` + `GET session:abc123` script keeps the last
reply. The connection dialog's URL mode round-trips `mongodb://` and `redis://`
URLs, and a PostgreSQL regression pass confirms the SQL editing tools (Add Row,
advanced filters, non-regex search) are still present after switching back.

The browser pass also caught two issues that were fixed: MongoDB search filters
were wrapped in SQL parentheses (invalid JSON for the real driver) and the query
editor read `textContent`, which flattened contenteditable line breaks so Redis
multi-line scripts arrived as one command; it now reads `innerText`.

Not covered locally: the native save dialog, window controls, and the live
`tokio-postgres` / `mysql_async` / `mongodb` / `redis` paths against real servers
(no PostgreSQL, MySQL, MongoDB or Redis instance was reachable in this
environment, so those drivers are verified through their value/plan unit tests
and the harness). Those are exercised by `npm run tauri:dev` / `tauri:build` with
a real database.

## Getting started

```bash
npm install

# Run the desktop app (Tauri compiles the Rust backend and starts Vite)
npm run tauri:dev

# Or just the renderer in a browser (the DB layer will be unavailable)
npm run dev
```

On Windows the MSVC toolchain must be on the path for `cargo`. From a plain shell
that means running `vcvars64.bat` first, or launching `npm run tauri:dev` from a
"Developer Command Prompt".

### Scripts

| Script                       | What it does                                          |
| ---------------------------- | ----------------------------------------------------- |
| `npm run dev`                | Vite dev server for the renderer (port 5173)          |
| `npm run build`              | Version + `i18n:check` + `svelte-check` + Vite build  |
| `npm run check`              | `svelte-check` type check                             |
| `npm run i18n:check`         | Catalog + hardcoded-text check (see `docs/i18n.md`)   |
| `npm run tauri:dev`          | Run the desktop app in dev mode                       |
| `npm run tauri:build`        | Build the release binary + installers                 |
| `npm run tauri:build:win`    | Build the Windows NSIS installer                      |

### Persisted data

`flashpostgre.json` lives in the OS-standard app config directory
(`%APPDATA%/dev.flashpostgre.app` on Windows) and holds the same keys v1 used:
`connections`, `activeConnectionId`, `snippets`, and
`preferences.{theme,queryHistory,deleteHistory,renameHistory,sidebarWidth,sidebarHeight}`.
The five built-in starter snippets ship as defaults, exactly as in v1.

---

## License

MIT
