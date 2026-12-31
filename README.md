<div align="center">

<img src="assets/icons/icon.png" width="96" alt="FlashDB logo">

# FlashDB

**One small, fast desktop client for PostgreSQL, MySQL, SQLite, ClickHouse, DuckDB, MongoDB and Redis.**<br>
Ask in plain words, or write the query yourself. Pure Rust, GPU-rendered, no web view.

[![Release](https://img.shields.io/github/v/release/nghiaomg/FlashDB?style=flat-square&color=111)](https://github.com/nghiaomg/FlashDB/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/nghiaomg/FlashDB/ci.yml?style=flat-square&label=CI)](https://github.com/nghiaomg/FlashDB/actions/workflows/ci.yml)
![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-555?style=flat-square)
![Rust](https://img.shields.io/badge/Rust-2024-b7410e?style=flat-square&logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-MIT-3da639?style=flat-square)

[**Download**](https://github.com/nghiaomg/FlashDB/releases/latest) ·
[Features](#features) ·
[Privacy of the AI agent](#chat-mode-and-what-the-model-sees) ·
[MCP](#use-it-from-claude-or-cursor-mcp) ·
[Build from source](#build-from-source)

<img src="docs/screenshots/chat.png" width="900" alt="Chat mode: a question, the SQL the model proposed, and the result">

</div>

---

## Why FlashDB

- **One window for five engines.** Relational, document and key-value stores
  share the same explorer, tabs and grids.
- **AI that waits for you.** The model proposes SQL, MongoDB or Redis commands;
  you run or decline them.
- **Or bring your own AI.** Claude, Cursor and other MCP apps can read the
  databases you choose, and change nothing.
- **Careful with your data.** Edits are previewed, backups carry checksums, and
  passwords are masked in the activity log.
- **Native.** Rust and [GPUI](https://www.gpui.rs/), the UI framework from Zed:
  no Node.js, no web view.

## A quick look

| Browse and edit tables | Chart a result |
| :---: | :---: |
| <img src="docs/screenshots/table.png" alt="Table browser in the dark theme"> | <img src="docs/screenshots/chart.png" alt="Query editor with a bar chart of the result"> |

<div align="center">
<img src="docs/screenshots/er.png" width="700" alt="ER diagram drawn from the foreign keys">
<br><sub>ER diagram, drawn from the database's own foreign keys. All screenshots use demo data.</sub>
</div>

## Install

Get the file for your system from the
[latest release](https://github.com/nghiaomg/FlashDB/releases/latest).

| System | Installer | Portable | Notes |
| ------ | --------- | -------- | ----- |
| Windows x64 | `flashdb-windows-x64-setup.exe` | `flashdb-windows-x64.zip` | Installs for the current user, no administrator needed. |
| Linux x64 | `flashdb-linux-x64.AppImage` or `flashdb-linux-x64.deb` | `flashdb-linux-x64.tar.gz` | Built on Ubuntu 22.04. Needs a Vulkan driver and the usual X11 or Wayland libraries. `chmod +x` the AppImage, which needs FUSE. |
| Linux ARM64 | `flashdb-linux-arm64.deb` | `flashdb-linux-arm64.tar.gz` | Built on Ubuntu 22.04 for arm64. No AppImage: install the .deb or unpack the archive. |
| macOS (Apple silicon) | `flashdb-macos-arm64.dmg` | `flashdb-macos-arm64.tar.gz` | Drag FlashDB to Applications. |
| macOS (Intel) | `flashdb-macos-x64.dmg` | `flashdb-macos-x64.tar.gz` | Drag FlashDB to Applications. |

Releases up to 0.1.7 have the portable archives only.

The builds carry no code-signing certificate. On Windows, SmartScreen may ask:
*More info › Run anyway*. On macOS, the first start is refused: allow it under
*System Settings › Privacy & Security › Open Anyway*.

## First start

With nothing set up yet, FlashDB shows one screen with the quick ways in:

- **Servers running on this computer** (PostgreSQL, MySQL, MongoDB, Redis on
  their usual ports) are one click. Only `localhost` is looked at. Connecting
  asks for a password if the server wants one.
- **Sample data:** a small shop in a DuckDB file, made on your computer.
- **Your database:** pick its kind. A connection URL you have copied fills the
  form, as does one pasted into the *Host* box. A box left empty uses the grey
  value in it, and `Enter` connects.

The language follows the computer's until you pick one.

## Updates

At start, FlashDB asks GitHub whether a newer release has been published, and
says so in a bar under the title bar. Nothing about your databases is sent. You
can turn the check off under *Settings › About*, where you can also check by
hand.

| Installed with | What *Update* does |
| -------------- | ------------------ |
| Windows setup, the macOS app, AppImage | Downloads the new version, installs it and restarts FlashDB. |
| `.deb`, `.zip`, `.tar.gz` | Opens the download page. |

A download is installed only if it matches the release's `SHA256SUMS`. The
update waits while a transaction is open, table edits are staged or a query is
running.

## Features

| | |
| --- | --- |
| **Query** | SQL editor with suggestions for tables, columns and keywords (Tab takes the highlighted one), formatting and `EXPLAIN`, a result per statement, transaction controls, visual query builder, filter builder, history, snippets in folders |
| **Data** | Paged grids, foreign keys you can follow, inline editing with a SQL preview, CSV / JSON / XLSX import and export of whole tables and results, sensitive-data masking |
| **Insight** | Charts, column profile, ER diagram, schema check, compare two schemas or row sets, server monitor |
| **PostgreSQL** | Table and index forms, `ALTER TABLE`, grants, roles, `VACUUM` / `REINDEX`, impact analysis before a drop |
| **MongoDB** | Documents, sampled schema, indexes (TTL, wildcard), validation rules, explain, aggregation builder |
| **Safety** | Read-only connections, a dry run before `INSERT` / `UPDATE` / `DELETE`, passwords in the system keychain, backup and restore with checksums, activity log with masked passwords, SSH tunnels, TLS with client certificates |
| **Comfort** | Tabs restored on restart, step-by-step connection test, command palette (`Ctrl/Cmd+K`), connections grouped by environment, light and dark, English and Vietnamese |

## Chat mode and what the model sees

Classic is the default mode, and Chat is the AI mode next to it. Set the AI up
under *Settings › AI Agent* with an Anthropic key, or any OpenAI-compatible
server (OpenAI, OpenRouter, Ollama, …).

- Table and column names are sent to the model; for MongoDB, collection and
  field names; for Redis, the shapes of key names (`user:*:profile`) and hash
  fields. Result rows are not, unless you turn on *AI sees results*.
- One menu, *AI's access*, decides what the model may run: *Ask before running*
  (the default), *Run reads on their own*, or *Full access*, which runs writes
  too without asking. A read-only connection still refuses writes.
- A result card draws charts and exports to CSV, JSON or XLSX, without going
  through the model.
- In Classic mode, a failed statement has *Explain and fix*. It sends the
  statement, what the database says is wrong with it, and table and column
  names. The suggestion is shown as a change, and nothing runs until you do.
- *Run reads on their own* is the access level that runs read-only scripts
  without asking. SQL databases run them in a read-only transaction that they enforce;
  for MongoDB and Redis the check rests on the app. Stop cancels them on the
  server (PostgreSQL, MySQL, DuckDB), and they are in the activity log.
- Database accounts and passwords are not given to the model. Scripts that
  reach for credential catalogs, server files, other sessions or account
  statements are refused, known secrets are cut from everything sent, and
  results are masked, the server's account names included. On DuckDB the model takes rows only from tables,
  subqueries and a few listing functions. These checks cannot see into a view or
  function that already exists, so connect the chat with a database login that
  has only the rights it needs.
- A statement's error can quote values from rows. The model gets what the
  database says before running it, such as an unknown column or a syntax error.
  For a failure while running it gets the error code, not the message; on Redis
  it gets the message.
- On MongoDB and Redis only known data commands run. MongoDB commands name an
  ordinary collection outside the `admin`, `local` and `config` databases; on
  Redis, `ACL`, `CONFIG`, `CLIENT`, `SLOWLOG`, scripts and server commands are
  refused. So is JavaScript run by the MongoDB server (`$where`, `$function`,
  `$accumulator`).
- The API key is kept in the system keychain; the conversations are saved in the
  settings file in plain text.

## Use it from Claude or Cursor (MCP)

FlashDB is also a [Model Context Protocol](https://modelcontextprotocol.io)
server, so an AI app you already use can read your databases through it.

1. In *Settings › MCP*, turn on the connections the app may read. None is on to
   start with.
2. Copy the settings shown there into the app: a JSON entry for Claude Desktop
   or Cursor, or one `claude mcp add` command for Claude Code.
3. Restart the app. FlashDB does not have to be open: the app starts
   `flashdb mcp` itself, which talks over stdin and stdout and opens no network
   port.

The app gets three tools: `list_connections`, `describe_database` and
`run_query`.

- **Read-only.** Only statements that read run, in a read-only session
  (PostgreSQL, MySQL) or on a read-only file (DuckDB). For MongoDB and Redis the
  check rests on the app, as in chat. At most 200 rows come back, and a call is
  stopped after 60 seconds, or when the app cancels it.
- **The same guards as chat.** Passwords and account names are not given to the
  app, and scripts that reach for them, for server files or for other sessions
  are refused. See [above](#chat-mode-and-what-the-model-sees), also for what
  these checks cannot see into.
- **Rows are off by default.** The app gets connection, table and column names
  and row counts. Turn on *Send the values of rows* to give it the data itself.
- **Logged.** What it runs is in the activity log, marked *MCP*.

DuckDB lets one program at a time write a file: disconnect it in FlashDB before
an app reads it.

## Command line (no window)

Two commands run from a terminal or a CI job. The database is the URL in
`FLASHDB_URL`; keep it in the shell or the CI secrets, not on the command line.

```sh
export FLASHDB_URL="postgresql://app@db.example.com/shop"

flashdb query --file report.sql --out rows.csv   # one read, streamed to the file
flashdb query --file fix.sql --write             # a script that may change data

flashdb migrate --dir migrations --status        # applied and pending
flashdb migrate --dir migrations                 # run what is pending
```

A migration file is `V<number>__<name>.sql`, run once in order, each in a
transaction with its record in `flashdb_migrations`. A file that changes after
it ran stops the run: a new change is a new file. `migrate` works on PostgreSQL,
MySQL/MariaDB, SQLite and DuckDB; ClickHouse has no transactions, so it is
refused. On MySQL a DDL statement commits by itself, so a failed step there can
leave its earlier statements applied.

## Supported engines

| Engine            | Driver                                   | Notes |
| ----------------- | ---------------------------------------- | ----- |
| PostgreSQL        | `tokio-postgres` 0.7 + `postgres-native-tls` | TLS modes `off`, `prefer`, `require`. Statement and connect timeouts. |
| MySQL / MariaDB   | `mysql_async` 0.34 (minimal features)    | Plans normalised for the grid. |
| SQLite            | `rusqlite` 0.44 (bundled)                | One file, or `:memory:`. Compiles SQLite from source. |
| ClickHouse        | HTTP interface through `reqwest`         | Port 8123, or 8443 over TLS. No transactions: a script is not one unit. Edits are `ALTER TABLE … UPDATE/DELETE` mutations. |
| DuckDB            | `duckdb` 1 (bundled)                     | Compiles DuckDB from source, which is slow on the first build. |
| MongoDB           | `mongodb` 3.x                            | Collections browsed as tables. |
| Redis             | `redis` 1.x (tokio, connection manager)  | Key browsing in the schema explorer, with patterns that list past the 2,000-key cap. Strings, hashes, sets, sorted sets and list items are editable in the grid, and a stream entry is replaced, since Redis cannot change one in place; a list item or stream entry is written only while it still holds the value the grid showed. TTL can be set, removed and shown, a key can be renamed (never over an existing key) and deleted with confirmation. A grid delete of a string, hash field, set member or sorted-set member can be put back from the delete history. The monitor's server tab shows INFO, the slow log and pub/sub channels, read-only. Needs Redis 6.0 or newer; putting back a hash, set or sorted-set row that had an expiry needs 7.0. |

Every engine is reached through one `Conn` enum in
`src/core/engine/drivers/`, so the UI never branches on driver specifics beyond
the dialect helpers in `src/core/sql/dialect.rs`.

## Under the hood

<details>
<summary><b>Project layout</b></summary>

```
src/
  main.rs              GPUI entry point
  app/                 Window shell: sidebar, home, command palette, tabs,
                       session restore
  core/                What features share and that draws nothing
    model/             Drivers, profiles, snapshots and other saved types
    engine/            PostgreSQL, MySQL, SQLite, ClickHouse, DuckDB, MongoDB, Redis, SSH tunnel
      drivers/         One connection type over the five engines
    sql/               Lexer, statement splitting, quoting, builders, dry run
    security/          Read-only rules and secret masking
    storage/           Settings file and system keychain
    llm/               Wire format and client of the model APIs
    service/           The calls the views make, answering in JSON
  ui/                  Data grid, cell view, value masking, shared widgets
  features/            One folder per feature, views and logic together
    connections/       Connection form, URL parsing, connection check
    export/            Writing a whole result to a file in the background
    query/             Editor, history, snippets, builder, charts, plans
    table/             Browse, filter, edit, add and rename
    chat/              Chat mode
    mcp/               The MCP server (`flashdb mcp`) and its settings
    schema/            ER diagram, checks, comparison, impact
    admin/             PostgreSQL administration, server monitor
    mongo/             MongoDB tools
    transfer/          CSV import, backup and restore
    analyze/           Data profile, latency, many environments
    activity/          Activity log
    settings/          Settings page
  i18n/                en.rs and vi.rs catalogs; t / tv / tp lookups
build.rs               Static C++ runtime for Windows GNU cross-builds
assets/icons/          Application icons
Dockerfile             Linux build and test environment
```

</details>

## Build from source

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
authentication (their test databases are emptied), and add
`-- --include-ignored`. `.github/workflows/ci.yml` does this on Linux, and runs
the other tests on Windows and macOS.

### Docker (Linux build and tests)

```powershell
docker build -t flashdb-dev .
docker run --rm -v "${PWD}:/work" -v flashdb-target:/cache/target `
  -v flashdb-cargo:/usr/local/cargo/registry flashdb-dev cargo test
```

The image also contains mingw-w64 and the `x86_64-pc-windows-gnu` target, so
the Windows code path can be type-checked from Linux with
`cargo check --target x86_64-pc-windows-gnu`.

## Dry run

Running a single `INSERT`, `UPDATE` or `DELETE` first tries it in a transaction
that is rolled back, and shows the rows it would change (`old → new`, the first
100) and how many. Nothing is written until you press *Apply*.

- *Apply* stays off when the trial fails.
- Scripts with several statements are not previewed.
- Statements that call what cannot be undone (ending another session, `dblink`,
  `setval`, advisory locks, …) are not tried.
- The trial runs in a session of its own, with the tab's `search_path` and role
  (PostgreSQL) or current database (MySQL). Other session settings and
  temporary tables are not carried over.
- `UPDATE` and `DELETE` with joins or `LIMIT` show the count only.
- MySQL tables that are not InnoDB cannot roll back, so they are never tried.
- A trial run still takes locks briefly and can consume sequence numbers, and
  whatever a trigger does outside the database is not undone.
- The data can change between the preview and *Apply*.

## Read-only connections and transactions

A connection marked read-only, the default for the *Production* environment,
refuses statements that write. PostgreSQL and MySQL also run every statement,
one at a time, in a read-only transaction that is rolled back. Functions that act
outside a transaction, such as `pg_terminate_backend`, are refused by name, but
a name list cannot know your own functions. For DuckDB, MongoDB and Redis the
check rests on the app. Where it matters, use a database login without write
rights.

A transaction belongs to the connection, so it covers every tab that uses it.
While one is open the app refuses its own batches (grid edits, imports), which
would otherwise commit it.

## Persisted data

Settings are stored as one pretty-printed JSON file:

- Windows: `%APPDATA%\dev.flashdb.app\flashdb.json`
- macOS: `~/Library/Application Support/dev.flashdb.app/flashdb.json`
- Linux: `~/.config/dev.flashdb.app/flashdb.json`

It holds `connections`, `activeConnectionId`, `snippets`, the chat
conversations, and the `preferences` group (`theme`, `language`, `classicMode`,
`llm`, `chatAutoRun`, `chatShareRows`, `queryHistory`, `deleteHistory`,
`renameHistory`, `activityLog`, `session`, `noUpdateCheck`, `languagePicked`, `mcp`). This is the same location the Tauri build used,
so existing profiles are read unchanged.
What MCP apps run is logged in `mcp-activity.jsonl` beside it; `flashdb mcp`
never writes the settings file.
Opening the sample data puts `sample.duckdb` next to it.

Database, SSH and key passwords and the API key are stored in the system
keychain (Windows Credential Manager, macOS Keychain, Secret Service on Linux);
the file holds only a marker. Older files are moved over on the first start.
Where there is no keychain, for example a Linux session without a Secret
Service, they stay in the file in plain text, and *Settings* says so. A version
older than 0.1.7 cannot read passwords that have been moved.

The key of an SSH server is saved the first time (`known_hosts`, next to the
settings file), and a server that later shows another one is refused. A key in
your own `~/.ssh/known_hosts` counts too. After a server's key was really
changed, *Forget saved key* in the connection's SSH settings lets the new one be
saved.

## Localisation

The language is a persisted preference (`preferences.language`) and can be
switched at runtime. Catalogs live in `src/i18n/en.rs` and `src/i18n/vi.rs`.
Every key must exist in both, and the unit tests in `src/i18n/mod.rs` enforce
that. See [docs/i18n.md](docs/i18n.md).

## Releases

`.github/workflows/release.yml` runs on a `v*` tag. It builds FlashDB for
Windows, Linux and macOS, packages the installers and portable archives (see
[packaging/](packaging/)), writes `SHA256SUMS` and attaches everything to a
draft GitHub release with the notes in
[docs/release-notes.md](docs/release-notes.md). The tag must match the version
in `Cargo.toml`. Installed copies hear of a release only once you publish the
draft. Run by hand (*workflow_dispatch*), the workflow only builds and keeps the
files as workflow artifacts.

### Signing updates

`SHA256SUMS` catches a damaged download, not a release replaced by somebody who
got into the GitHub account. To guard against that, make a key once, on your own
computer:

```bash
packaging/new-update-key.sh
```

Follow what it prints: the private half becomes the repository secret
`UPDATE_SIGNING_KEY`, the public half is committed as
`packaging/update-key.pub`. Releases are then signed, and builds from that
commit on install nothing without a valid signature. From 0.2.0 the signature
also covers the version number, through the `VERSION` file the workflow lists in
`SHA256SUMS`, so an old release cannot be put up again as a new one. Keep the private key: if it
is lost, those copies cannot update themselves and have to be installed again by
hand.

## Good to know

- Long reads in the editor load 1000 rows at a time, and charts use the loaded
  rows. Exporting reads the statement again and writes every row to the file.
  A read that may change data, through a function of your own or a view on
  one, is run once and loads every row, and is not run again for an export.
- A read of one table with a primary key is paged in key order. Other reads
  without `ORDER BY` can repeat or skip rows from one page to the next.
- Release builds carry no code-signing certificate, so Windows and macOS warn
  on the first start.
- Some features of the earlier Tauri app are not ported yet, among them JSON
  backups of SQL databases and copying tables between two kinds of database.

## License

MIT. The database logos in `assets/logos/` come from
[Devicon](https://devicon.dev) (MIT); each is a trademark of its owner and only
says which kind of database is meant.
