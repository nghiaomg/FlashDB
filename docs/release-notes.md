# FlashDB 0.2.8

A cleaner window: the bar above the screen is gone.

## Layout

- **The bar with Settings is removed.** Settings stays in the sidebar: the
  gear at the foot of the Classic sidebar, and the Settings item in the chat
  sidebar.
- **The Chat / Classic switch** moves to the top of the Classic tab bar and to
  the top of the chat sidebar.
- **Activity** moves to the foot of the chat sidebar.

## Earlier release: 0.2.7

Redis you can edit and recover, exports that match the screen, a safer chat,
and a screen that is easier to read.

## Safety

- **Exports follow the grid's masking.** A file, like a copy, shows sensitive
  columns masked while masking is on. The chat keeps showing its rows as they
  are, and the AI still gets only the masked copy.
- **Chat full access asks first** before a user-defined SQL function runs,
  since such a function can write rows the guard cannot see.
- **Images in AI answers show as their alt text**, so an answer cannot load a
  picture from an address it chose.
- **Backups and restores check before they change anything.** A damaged
  MongoDB backup no longer drops a collection before it is found; a Redis
  backup with a bad TTL or an oversized payload is refused.
- **MySQL sessions in NO_BACKSLASH_ESCAPES mode are refused**, since FlashDB
  cannot check their statements reliably.
- **Redis read-only mode** allows only the reading OBJECT subcommands.
- **At most 16 MCP calls run at once.**
- **Row edits are keyed safely.** Two rows whose key values contain `|` or `=`
  no longer share an edit.

## Databases

- **Redis keys:** the table tab sets or removes expiry, renames and deletes
  keys; the server tab shows INFO, the slow log and pub/sub; deleted rows can
  be put back from the delete history.
- **Redis streams and lists** can be edited, added to and deleted from under a
  guard that refuses a change when the item no longer holds the value shown.
- **Redis SCAN** stops after a bounded number of calls and says so, rather
  than holding the connection.
- **PostgreSQL:** pg_dump output is owner-only; pg_restore names its database
  with `-d`.
- **Remote PostgreSQL URLs without sslmode** ask for TLS.

## Fixes

- Exported and copied values use the same masking.
- Migration folders with a symbolic link, or a `.SQL` name, stop the run
  instead of skipping the file silently.
- The dry-run preview keeps words apart where a comment was removed.
- The CLI removes URL secrets from its error text as well as the exact
  password.

## Earlier release: 0.2.5


Safer writes, a faster way around the database, and a calmer screen.

## Safety

- **Rows are backed up before an UPDATE or DELETE.** The rows a write will touch
  are saved first, compressed and encrypted with a key kept in the system
  keychain. Restore them from the History panel, with a Stop button while it
  runs. Writes that would change a key column, or that cannot be planned, are
  refused.
- **Read-only by default for production.** A connection marked as production
  runs its queries read-only, and the guard covers quoted names and functions
  with side effects.
- **Preview before a write runs.** The exact statement is shown; Apply is off
  when the dry run fails.
- **Open transactions are kept.** A tab whose session holds an open transaction
  cannot be closed by accident.
- **NoSQL writes ask first.** In full-access mode, dropping a MongoDB collection,
  an update or delete with an empty filter, and Redis FLUSHDB, FLUSHALL or
  SHUTDOWN need your confirmation.

## Databases and connections

- **PL/pgSQL debugger** for PostgreSQL, in a tab.
- **PostgreSQL object forms** for creating and changing tables, foreign keys,
  roles and grants, with a view of dependencies.
- **Switch database on the same server** without a new connection.
- **Jump hosts, the SSH agent and ~/.ssh/config** are used for tunnels. The
  host key of a tunnel is checked.
- **Import from DBeaver and DataGrip.** A team file can be exported without
  passwords.
- **ClickHouse and SQLite** connections.
- **Each query tab has its own session** for PostgreSQL and MySQL.

## Results and editor

- **Run the statement at the cursor** with Ctrl+Enter, or the whole script with
  Ctrl+Shift+Enter.
- **Copy a block of cells** as CSV, JSON, INSERT or an IN list.
- **Undo a cell's last change**, paste spreadsheet cells, and delete several
  rows at once.
- **Query editors are highlighted** for SQL and NoSQL.
- **Open and save .sql files.**

## AI agent

- **Explain and fix** for a failing statement or connection error.
- **Chat context panel** to the right, with notes about each connection that are
  sent to the model with its schema.
- **Token use and cost** shown per chat, with the prompt cached.
- **Search, rename and edit saved chats**; regenerate the last answer.
- **One AI access menu** and a single model-and-effort control.
- **Connection and query errors can be copied**, and a crash report is written
  to the logs folder.

## Layout

- **Home screen:** connections in two columns, tables and recent queries under
  them, all aligned to the left.
- **Sidebar:** Local and Explorer sections fold; the scrollbar is thin and hides
  when idle; Activity and Snippets sit at the foot.
- **ER diagram opens in a tab.**
- **Themes** with previews in Settings.
- **Keyboard shortcuts** for tabs, mode, theme, ER, snippets and refresh.

## Build and command line

- **flashdb query and flashdb migrate** run scripts and checks in CI.
- **Builds for macOS Intel and Linux ARM64**, with files named by architecture.

---

## Earlier release: 0.2.0

The AI agent does more, and results leave the app whole.

## AI agent

- **Chat works with MongoDB and Redis.** The model writes JSON commands or Redis
  commands, and you run or decline them as with SQL. Only known data commands
  run: nothing that reads accounts, server settings or scripts.
- **Explain and fix.** A statement that fails, in the editor or in a dry run,
  can be sent to the model with its error. You see the change before it goes
  into the editor, and nothing runs until you run it.
- **Charts and files from chat.** A result card draws charts and saves CSV, JSON
  or XLSX, without going through the model.

As before, database accounts and passwords are not given to the model, and
result rows are not unless you turn on *AI sees results*.

## Results

- **Export the whole result.** A long result, or a filtered table, can be saved
  in full to CSV, JSON or XLSX, with a running count and a button to stop.
- **Stable pages.** *Load more* and export order a plain read of one table by
  its primary key, so rows are neither repeated nor skipped.

## Fixed

- **The chat could be given what it must not see.** On DuckDB it could read
  files on your computer. On MariaDB and MySQL it could read the table of
  accounts and password hashes. The message of a failing statement, and the
  column names of a DuckDB `PIVOT`, could carry values from rows while *AI sees
  results* was off. 0.1.3 to 0.1.8 have this: update.
- **An SSH tunnel accepted any server key**, so someone in between could read the
  SSH password and the traffic. The first key is now saved and a different one is
  refused; *Forget saved key* in the connection's SSH settings is for a server
  whose key was really changed.
- **A link in an AI answer opened whatever it named**, a program or a file
  included. A link now shows its address first, and only web addresses open.
- **The chat could learn the names of other accounts** on PostgreSQL, from the
  views of grants and the permissions of a table. Those views are refused, and
  the server's account names are hidden in the rows the model sees. So are
  functions that run SQL handed to them as a string, such as `ts_stat` and
  `crosstab`, which could read password hashes.
- **Stop only stopped the waiting.** The statement ran on, holding the session,
  and on MariaDB and MySQL the next one could then fail. PostgreSQL, MariaDB,
  MySQL and DuckDB are now told to cancel it. Scripts the AI ran by itself
  could not be stopped at all and were missing from the activity log.
- **A MongoDB read could run JavaScript on the server unasked** (`$where`,
  `$function`, `$accumulator`), for as long as it liked. The chat refuses these.
- **Some passwords were not recognised.** A field named `pass`, as in a Redis
  hash, reached the model, and several ways of typing a password, such as on a
  later line of a Redis script, were kept in the history and activity log.
- **An update could be an old release under a new number**, if somebody got into
  the GitHub account. The signature now covers the version.
- A MongoDB backup file could name another collection to create than the one
  restored, and the temporary file of a client certificate is now private from
  the start and removed once read.
- Reopening the app emptied a whole query tab that had a password in it. Now
  only the statement with the password is left out.
- A reopened chat now says that its tables and charts were not saved, and that
  exporting runs the query again.
- DuckDB statements that start with `FROM`, `PIVOT`, `UNPIVOT` or `CALL` showed
  an empty result.
- **MariaDB and MySQL errors did not reach the model**, so neither the chat nor
  *Explain and fix* could tell what was wrong with a statement.
- **The app closed on accented text**, such as a chat question in Vietnamese,
  or *Explain* on a column with such a name. 0.1.3 to 0.1.8 have this: update.
- *Load more* on a statement that changes data, such as
  `WITH x AS (DELETE … RETURNING *) SELECT …`, ran it again. Only reads are
  paged now. If you use 0.1.7 or 0.1.8, update.
- A `SELECT` that calls a function which writes data ran it more than once, or
  for the first 1001 rows only. Such a read now runs once, whole, also when
  timing a query.
- The Windows executable has its icon.
- Long names under a chart no longer run into each other, and an error of
  several lines stays inside the status bar.

## Installing and updating

From 0.1.8, FlashDB offers this version itself. Coming from 0.1.7 or earlier,
download it here: those versions do not look for updates. Passwords moved to the
system keychain cannot be read by a version older than 0.1.7.

## Downloads

| System | Installer | Portable |
| ------ | --------- | -------- |
| Windows x64 | `flashdb-windows-x64-setup.exe` | `flashdb-windows-x64.zip` |
| Linux x64 | `flashdb-linux-x64.AppImage`, `flashdb-linux-x64.deb` | `flashdb-linux-x64.tar.gz` |
| Linux ARM64 | `flashdb-linux-arm64.deb` | `flashdb-linux-arm64.tar.gz` | Built on Ubuntu 22.04 for arm64. No AppImage: install the .deb or unpack the archive. |
| macOS (Apple silicon) | `flashdb-macos-arm64.dmg` | `flashdb-macos-arm64.tar.gz` |
| macOS (Intel) | `flashdb-macos-x64.dmg` | `flashdb-macos-x64.tar.gz` |

The builds carry no code-signing certificate. On Windows, SmartScreen may ask:
*More info › Run anyway*. On macOS, the first start is refused: allow it under
*System Settings › Privacy & Security › Open Anyway*. `SHA256SUMS` lists the
checksum of every file.

## Known limits

- Unsigned builds: macOS may ask again for keychain access after an update.
- Read-only for DuckDB, MongoDB and Redis is checked by the app, not the server.
- Some features of the Tauri build are not ported yet, among them JSON backups
  of SQL databases and copying tables between two kinds of database.
