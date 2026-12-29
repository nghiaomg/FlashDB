# Update and install

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

New-version notice, in-app download, verification, and install on Windows, macOS and Linux.

Main code: `src/features/update/` (`mod.rs`, `release.rs`, `download.rs`, `install.rs`, `view.rs`), `packaging/`, `.github/workflows/release.yml`.

## Done

- DONE: Installers: Windows `setup.exe`, macOS `.dmg`, Linux `.deb` and AppImage (backlog #34).
- DONE: Update notice with the new version, and in-app update (backlog #35).
- DONE: The update does not accept an older build (B10, backlog #52).
- DONE: Download checks a known digest (`known_digest`) and copies the verified file (`verified_copy`). Test `a_file_swapped_after_its_check_is_refused`.
- DONE: The installer copies the file once, through a handle, into `file.install` in a 0700 update folder (`install.rs`).

## Open items

- PARTIAL: On Windows the install keeps a path-based re-check window between verification and install. A swap in that window is not fully covered. Plan: install from the handle on Windows too, if the platform API allows it.
- TODO: Check the update view in the app (not done in this session).
- TODO: Full release dry run on Windows and macOS (CI builds the installers; install itself is not tested end to end).

## Verification

- Offline: download and install tests in the default suite.
- CI: `release.yml` builds the installers. Not run in this session.

## Next steps

1. Close the Windows re-check window, or record the risk in the release notes.
2. Run a release dry run on each OS.
