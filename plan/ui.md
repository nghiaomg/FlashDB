# UI and layout

Status snapshot: commit `a8bfa35`, 2026-12-29.

## Scope

Layout rules that apply across screens: the GPUI component use, centering and alignment, scrollbars, focus, tooltips, and the Chat and Classic modes.

Main code: `src/app/mod.rs`, `src/app/home.rs`, `src/app/sidebar.rs`, `src/ui/` (`mod.rs`, `theme.rs`, `grid.rs`, `logo.rs`, `markdown.rs`, `masking.rs`, `cell_view.rs`, `pg_types.rs`), `src/features/mod.rs`.

## Done

- DONE: Chat and Classic modes (see `project_chat_and_classic_modes` in memory).
- DONE: Sidebar scrollbar is thin and hides when idle (commit `cbeb537`).
- DONE: Sidebar PostgreSQL tools are full-width rows (commit `e7eb9bf`).
- DONE: Sidebar section headers fold; Explorer heading shows connection and database on one line.
- DONE: Button content alignment. `Button` centres its children, so every row or card that should be left-aligned wraps its content in a full-width `h_flex` with `justify_start()`. Applied to connection cards, the add tile, table rows and recent-query rows (commit `a8bfa35`). Other screens using `tile()` or `line()` should be checked for the same issue.
- DONE: Tab strip overflow scroll, tab maximum width with ellipsis.
- DONE: Focus and keyboard: connection rows and home buttons are focusable.
- DONE: Tooltips on icon-only buttons (`Tooltip::new(text).build(window, cx)`).

## Open items

- TODO: Audit every use of `tile()` and `line()` in `src/app/home.rs` and the other screens for the centring issue. Only the home screen was checked.
- GAP: `.when()` on a stateful element needs the `FluentBuilder` import. Use `if` where the import is missing.
- GAP: Colour contrast was checked only for the body text in each theme, not for icons, borders or disabled states.
- TODO: Full keyboard walk-through of Classic mode.

## Verification

- Visual, 2026-12-29: home, connected overview, Settings themes, chat composer.
- Offline: theme contrast test, `app::tests`.

## Next steps

1. Audit `tile()` and `line()` callers for the centring issue.
2. Keyboard walk-through of Classic mode.
