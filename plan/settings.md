# Settings

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

General settings (language, text size, theme), AI agent settings, MCP, connections list, data and history, shortcuts, about, and the overview cards.

Main code: `src/features/settings/page.rs`, `src/core/model/theme.rs` (14 themes), `src/ui/theme.rs` (contrast test), `src/core/storage/prefs.rs`.

## Done

- DONE: 14 themes with preview cards (backlog #66; the request said 12, the build has 14). Checked in the app on 2026-12-29: Light, Dark, Ocean, Forest, Amber, Graphite, Midnight, Cherry, Sunset, Rose, Lavender, Mint, Paper, Sky (14).
- DONE: Six light themes were darkened to reach 4.5:1 body-text contrast (test `body_text_has_enough_contrast_in_every_theme`, module `ui::theme`).
- DONE: Preview cards and the summary chevron have tooltips.
- DONE: Language switch (Tiếng Việt and English) and text size.
- DONE: Saved connection detail uses `driver_label`.
- DONE: Clear-all button label is action-specific (`settings.confirmClear`) and resets after 5 seconds.
- DONE: Settings overview shows AI Agent, MCP, Connections and Data and history summaries.

## Open items

- GAP: Keychain warning on save of the AI settings is printed with `eprintln!`, not shown in the UI (see `auth.md`).
- GAP: Clear-all has no focus-loss reset.
- TODO: Backlog #66 is still marked pending in the task list. The themes are visually checked. Close it after a keyboard check of the theme cards.
- TODO: Check the theme cards for keyboard focus.

## Verification

- Offline: theme contrast test in `ui::theme`, and theme tests (3 passed).
- Visual: 2026-12-29 screenshots of the full theme list.

## Next steps

1. Surface the keychain warning in the Settings page.
2. Keyboard check of theme cards, then close backlog #66.
