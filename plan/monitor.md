# Monitor, activity and diagnostics

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

Server monitor, table health, profile and benchmark, the Activity panel, and connection diagnostics (latency and connection checks).

Main code: `src/features/admin/server_monitor.rs`, `src/features/activity/`, `src/features/cli/` (Activity and command logging), `src/core/snapshot.rs`, `src/core/service/session.rs`.

## Done

- DONE: Activity log with secrets redacted (backlog #14).
- DONE: Latency and connection diagnostics (backlog #21).
- DONE: Session tabs and command log in the Activity panel.
- DONE: Server monitor, table health, and profile-and-benchmark entries appear on the Shop test overview (checked in the app on 2026-12-29).

## Open items

- GAP: The early feedback called "Diagnostics & Performance Monitor" hard to use. The layout has changed since then, but the fix has not been checked against that feedback in the app.
- TODO: Visual check of the server monitor and the profile tool.
- GAP: Activity panel behaviour with many entries is not tested visually.

## Verification

- Offline: activity and snapshot tests in the default suite.
- Live: `server_monitor.rs` has `#[ignore]` tests that need a live server.

## Next steps

1. Check the Diagnostics and Performance Monitor screens against the earlier feedback.
2. Visual check of the Activity panel with more than 20 entries.
