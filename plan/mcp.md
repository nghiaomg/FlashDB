# MCP server

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

FlashDB as an MCP server, so external AI apps can query the databases the user has shared.

Main code: `src/features/mcp/` (`mod.rs`, `protocol.rs`, `tools.rs`, `view.rs`, `tools_tests.rs`).

## Done

- DONE: FlashDB works as an MCP server (backlog #60).
- DONE: Line cap of 16 MiB per message. A larger line returns error `-32600`.
- DONE: Test `a_server_tells_no_accounts_and_takes_no_writes` passes against a PostgreSQL with scram-sha-256 authentication. It needed the test cluster switched from `trust` to scram.
- DONE: MCP tools follow the read-only and secret-redaction rules from `query.md` and `auth.md`.
- DONE: Panel shows how many databases are shared with AI apps (Settings overview: "0 databases shared with AI apps").

## Open items

- GAP: The MCP view has not been visually checked in this session.
- TODO: Document the MCP setup steps for a user who wants to connect a client. The README covers only the app.
- GAP: Tool results for MongoDB and Redis are covered by fewer tests than SQL.

## Verification

- Offline: `tools_tests.rs` in the default suite.
- Live: `tools_tests.rs` includes live tests run with `--include-ignored`.

## Next steps

1. Write client setup steps in the README.
2. Add MongoDB and Redis tool tests.
