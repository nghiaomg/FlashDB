# AI chat

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

The chat mode (Claude-based assistant with tools over the connected database), model and effort selection, SQL and NoSQL command checks, the context panel, markdown output, and the MCP-related prompts.

Main code: `src/features/chat/` (`session.rs`, `view.rs`, `commands.rs`, `prompt.rs`, `result.rs`, `context_panel.rs`, `outline.rs`, `live_tests.rs`), `src/core/llm/mod.rs` (`MODELS`, `EFFORTS`, `supports_effort`), `src/core/llm/llm_client.rs`, `src/core/security/nosql.rs`, `src/ui/markdown.rs`.

## Done

- DONE: Fix SQL with AI (backlog #39). Chat DuckDB reads files on the user's machine (#41).
- DONE: Chat for MongoDB and Redis (#40).
- DONE: Links in AI replies open only http and https, after confirmation (#46).
- DONE: Stop button for commands the AI runs, with an entry in the Activity log (#48).
- DONE: Model list: Opus 5.6 (default), Opus 5.5, Sonnet 5.6, Sonnet 5.5, Haiku 5.5, Fable 5.2. Effort levels: low, medium, high, xhigh, max, plus Auto.
- DONE: Effort is sent for every Anthropic model, including Haiku 5.5 (`supports_effort()` returns true for `Provider::Anthropic`). Test updated.
- DONE: The model and effort picker is in the composer (checked in the app on 2026-12-29: "Opus 5.6 Auto").
- DONE: Full mode asks before NoSQL destruction (`nosql_risks()`): MongoDB drop, deleteMany and updateMany with an empty filter, bulkWrite with deletes; Redis FLUSHDB, FLUSHALL, SHUTDOWN, DEL or UNLINK over 10 keys, CONFIG SET. Test `full_access_asks_before_nosql_destruction`.
- DONE: Keychain warning in chat is shown in the status line (`warn_storage_notice`).

## Open items

- TODO: Backlog #64 (model and effort picker) is still marked pending in the task list. The picker is present and was checked visually; close it after a test of changing the model and effort in a real chat.
- GAP: Chat cannot be exercised end to end without a model API key. Live chat tests need `live_tests.rs` with credentials, which are not in this sandbox.
- GAP: ClickHouse export streaming format is unverified against a live server (see `export.md`).
- GAP: Chat without a connection shows "No connection" in the composer. The state is correct but has no test.

## Verification

- Offline: `llm` filter passed 14 of 14 on `5c88182`.
- Live: chat live tests are `#[ignore]` and need a model key.

## Next steps

1. Run one real chat turn with a model key and close backlog #64.
2. Add a test for the composer state without a connection.
