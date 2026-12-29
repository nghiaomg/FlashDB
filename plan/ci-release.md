# CI and release

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

GitHub Actions workflows, the test matrix, the databases the CI uses, and the release pipeline.

Main files: `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `Dockerfile`, `build.rs`, `packaging/`.

## Done

- DONE: Linux job runs PostgreSQL 16, MySQL 8.0, Redis 7 and MongoDB 7 as services. Tests run with `--include-ignored`, skipping `system_keychain` and `debugger`.
- DONE: Linux job uses `FLASHDB_TEST_PG_DB: shop` (commit `54f4511`). The earlier `pgtest` database does not exist in CI.
- DONE: Windows and macOS jobs run `cargo test --locked` and the `system_keychain` tests with `--ignored`.
- DONE: CI on `5c88182` is green in all three jobs after re-running the macOS job.
- DONE: Release builds installers (see `update.md`).

## Open items

- GAP: The concurrency group has `cancel-in-progress: true`. Back-to-back pushes cancel the earlier run. The macOS job then reports "cancelled" with no steps. Fix: re-run failed jobs, or change the group key per commit.
- GAP: Debugger tests are skipped in CI because the image lacks `pldbgapi` (see `debugger.md`).
- GAP: Mongo live tests need `FLASHDB_TEST_MONGO`; CI has MongoDB, but the sandbox does not.
- TODO: CI for `a8bfa35` has not been checked. This commit changes only `src/app/home.rs`.

## Re-run a failed job

On Windows cmd, the command is the same `gh api` call as on Linux:

    gh api -X POST repos/nghiaomg/FlashDB/actions/runs/<run_id>/rerun-failed-jobs

## Verification

- Local: `cargo clippy --locked --all-targets` must report 0 warnings. Last result: 0.

## Next steps

1. Check CI for `a8bfa35`.
2. Decide on the concurrency key to stop cancelled macOS runs.
