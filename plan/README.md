# Plan index

Status snapshot: commit `a8bfa35`, 2026-12-29. Branch `feat/gpui-port-o0m1u8`.

Each file lists what is done, what is open, how it was verified, and the next steps. Status words used in every file:

- DONE: implemented and covered by tests or checked in the app.
- DONE, UNVERIFIED: implemented; the decisive check has not run in this environment.
- PARTIAL: some parts done.
- TODO: not started.
- GAP: known limitation.

| File | Module |
|---|---|
| [auth.md](auth.md) | Credentials, keychain, AI guard, SSH host keys |
| [backup.md](backup.md) | Backup before UPDATE and DELETE, restore |
| [connections.md](connections.md) | Home cards, sidebar, connection dialog |
| [query.md](query.md) | Editor, dry run, results, history, tabs |
| [schema.md](schema.md) | Table tools, ER diagram, migration impact |
| [debugger.md](debugger.md) | PL/pgSQL debugger |
| [monitor.md](monitor.md) | Server monitor, activity, diagnostics |
| [chat.md](chat.md) | AI chat, models, effort, NoSQL checks |
| [mcp.md](mcp.md) | FlashDB as an MCP server |
| [settings.md](settings.md) | Settings, themes |
| [update.md](update.md) | Update notice and install |
| [export.md](export.md) | Export and transfer |
| [ui.md](ui.md) | Layout rules across screens |
| [i18n.md](i18n.md) | English and Vietnamese catalogs |
| [ci-release.md](ci-release.md) | CI workflows and release |

## Open backlog (from the task list)

- #63 ER diagram in a tab: present; visual check of a schema with foreign keys pending. See [schema.md](schema.md).
- #64 Model and effort picker in chat: present and visible; one real chat turn pending. See [chat.md](chat.md).
- #65 Sidebar Local and Explorer redesign: done and visible; close after keyboard check. See [connections.md](connections.md).
- #66 Themes with previews (14 in the build, 12 requested): done and visible; close after keyboard check. See [settings.md](settings.md).

## Cross-cutting checks

- Button content centring: `tile()` and `line()` callers outside the home screen are not audited. See [ui.md](ui.md).
- Keychain warning is hidden in Settings. See [auth.md](auth.md).
- CI result for `a8bfa35` is not checked. See [ci-release.md](ci-release.md).
