# Auth and credentials

Status snapshot: commit `a8bfa35` on branch `feat/gpui-port-o0m1u8`, 2026-12-29.

## Scope

How FlashDB stores, uses and guards secrets: database passwords, LLM API keys, the backup encryption key, SSH host-key trust, MCP access, and the rule that the AI agent never reads database accounts or passwords.

Main code: `src/core/storage/vault.rs` (OS keychain, `SystemVault`), `src/core/storage/prefs.rs` (`STORAGE_NOTICE`, `take_storage_notice()`), `src/core/security/secrets.rs`, `src/core/security/redact.rs`, `src/features/connections/connection_fix.rs`, `src/features/connections/connection_form.rs`, `src/core/backup/seal.rs`.

## Status legend

- DONE: implemented and covered by tests or checked in the app.
- DONE, UNVERIFIED: implemented, but the check that matters has not run in this environment.
- PARTIAL: some parts done, the rest listed under Open items.
- GAP: known limitation.

## Done

- DONE: Passwords and API keys are stored in the OS keychain (backlog #16). `SystemVault::conceal` returns `Option<String>` and a warning when the keychain is not usable.
- DONE: Keychain warnings are kept in `STORAGE_NOTICE` and read once with `take_storage_notice()`. The chat session and the main app show them in the status line.
- DONE: The AI agent never receives database accounts or passwords. `secrets.rs` refuses table functions and system catalogs that expose accounts (`system.users`, `system.processes`, `system.query_log`, `system.session_log` on ClickHouse), and cuts passwords wherever they appear in text. Account names are kept.
- DONE: Redis and dblink passwords sent to the AI and written to history are redacted (backlog B11, B12).
- DONE: API keys cannot be saved over plain HTTP to a non-localhost host (backlog B6).
- DONE: SSH host-key verification for SSH tunnels (backlog B4).
- DONE: The SSH "Forget host key" button needs a second click (`forget_armed`, key `connectionDialog.sshForgetConfirm`). Any edit to an SSH field clears the armed state.
- DONE: The backup key is in the keychain under key name `backup-key`, created under a mutex so two saves cannot create two keys (`src/core/backup/seal.rs`).
- DONE: Connection errors are redacted (`redact_database_text`) and account names are cut from messages (`connection_fix.rs`).
- DONE: The app crash report does not write the panic message (`src/app/crash.rs`).
- DONE, UNVERIFIED: ClickHouse token-stream check is covered by offline tests only.

## Open items

- GAP: The Settings page still reports the keychain warning only with `eprintln!` (`src/features/settings/page.rs`, around `prefs::set_llm`). The user does not see it. Fix: show it with `set_status`, as the chat session does (`warn_storage_notice`).
- GAP: The SSH "Forget" armed state resets only when a field is edited. It has no timer and does not reset on focus loss.
- GAP: The "Clear all" armed state in Settings has no focus-loss reset. It resets after 5 seconds.
- TODO: Run `system_keychain` tests. They are `#[ignore]` and run only in the Windows and macOS CI jobs (`cargo test --locked system_keychain -- --ignored`). Not run in this Linux sandbox because no keychain daemon survives between sessions.
- PARTIAL: Windows updater keeps a path-based re-check window between verification and install (see `update.md`).

## Verification

- Offline: `cargo test --locked -- --skip system_keychain` (476 passed on `5c88182`).
- Live: the secrets and connection-fix tests run against the test PostgreSQL and MySQL servers.
- Not verified in this environment: keychain round-trip on Linux (sandbox keychain is not persistent), Windows and macOS keychain behaviour.

## Next steps

1. Surface the keychain warning in Settings (GAP above).
2. Run the keychain tests on Windows and macOS (CI does this on push; check the latest run).
3. Decide whether the armed buttons need a timeout or focus-loss reset.
