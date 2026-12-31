//! Query-tab history side panel: past queries, deleted rows (with a rollback
//! INSERT) and renames (with a rollback ALTER). Port of the history panel in
//! `QueryTab.svelte`. It reads and writes the same stored lists as the Svelte
//! version, so entries carry over between the two builds.

use crate::app::{AppView, TabBody, run_backend};
use crate::core::backup;
use crate::core::engine::{redis_driver, redis_edit};
use crate::core::format::format_relative_time;
use crate::core::model::driver::Driver;
use crate::core::model::workspace::{
    DeleteHistoryEntry, QueryHistoryEntry, RenameHistoryEntry, RenameKind,
};
use crate::core::service;
use crate::core::sql::quote::{quote_ident, quote_qualified};
use crate::core::sql::sql_builders::stored_value_literal;
use crate::core::storage::prefs;
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// How many characters of a past query the list shows.
const PREVIEW_CHARS: usize = 160;

/// The error a run or restore reports when it was stopped with `query_cancel`.
const CANCELED: &str = "Query canceled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryTab {
    Queries,
    Deletions,
    Renames,
    Backups,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Only {
    Pinned,
    Failed,
}

pub struct HistoryPanel {
    pub open: bool,
    pub tab: HistoryTab,
    pub search: Entity<InputState>,
    pub queries: Vec<QueryHistoryEntry>,
    pub deletions: Vec<DeleteHistoryEntry>,
    pub renames: Vec<RenameHistoryEntry>,
    pub backups: Vec<backup::Entry>,
    /// The backup whose restore waits for a yes.
    pub confirming: Option<String>,
    /// The backup being put back now.
    pub restoring: Option<String>,
    /// The query or backup whose delete waits for a yes.
    pub confirming_delete: Option<(HistoryTab, String)>,
    /// Show only pinned or only failed queries.
    pub only: Option<Only>,
    _search_events: Subscription,
}

impl HistoryPanel {
    pub fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let search = cx
            .new(|cx| InputState::new(window, cx).placeholder(i18n::t("common.searchPlaceholder")));
        let search_events = cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            open: false,
            tab: HistoryTab::Queries,
            search,
            queries: Vec::new(),
            deletions: Vec::new(),
            renames: Vec::new(),
            backups: Vec::new(),
            confirming: None,
            restoring: None,
            confirming_delete: None,
            only: None,
            _search_events: search_events,
        }
    }

    /// Renders the side panel. Deletions and renames exist for SQL connections
    /// only, so other engines always see the query list.
    pub fn render(&self, id: u64, is_sql: bool, cx: &mut Context<AppView>) -> AnyElement {
        let tab = if is_sql {
            self.tab
        } else {
            HistoryTab::Queries
        };
        let search = self.search.read(cx).value().trim().to_lowercase();
        let matches = |parts: &[&str]| {
            search.is_empty()
                || parts
                    .iter()
                    .any(|part| part.to_lowercase().contains(&search))
        };
        let muted = cx.theme().muted_foreground;

        let mut tabs = h_flex()
            .id(SharedString::from(format!("history-tabs-{id}")))
            .gap_1()
            .pb_1()
            .overflow_x_scroll()
            .child(tab_button(
                id,
                i18n::t("query.historyQueries"),
                HistoryTab::Queries,
                tab,
                cx,
            ));
        if is_sql {
            tabs = tabs
                .child(tab_button(
                    id,
                    i18n::t("query.historyDeletions"),
                    HistoryTab::Deletions,
                    tab,
                    cx,
                ))
                .child(tab_button(
                    id,
                    i18n::t("query.historyRenames"),
                    HistoryTab::Renames,
                    tab,
                    cx,
                ))
                .child(tab_button(
                    id,
                    i18n::t("query.historyBackups"),
                    HistoryTab::Backups,
                    tab,
                    cx,
                ));
        }

        let list: AnyElement = match tab {
            HistoryTab::Queries => {
                let items: Vec<&QueryHistoryEntry> = self
                    .queries
                    .iter()
                    .filter(|entry| matches(&[entry.sql.as_str()]))
                    .filter(|entry| match self.only {
                        Some(Only::Pinned) => entry.pinned,
                        Some(Only::Failed) => entry.failed,
                        None => true,
                    })
                    .collect();
                if items.is_empty() {
                    empty_line(i18n::t("query.noMatchingQueries"), muted)
                } else {
                    let deleting = self.confirming_delete.clone();
                    v_flex()
                        .gap_2()
                        .children(items.into_iter().map(|entry| {
                            let asking = deleting.as_ref().is_some_and(|(tab, pending)| {
                                *tab == HistoryTab::Queries && *pending == entry.id
                            });
                            query_row(id, entry, asking, cx).into_any_element()
                        }))
                        .into_any_element()
                }
            }
            HistoryTab::Deletions => {
                let items: Vec<&DeleteHistoryEntry> = self
                    .deletions
                    .iter()
                    .filter(|entry| matches(&[entry.schema.as_str(), entry.table.as_str()]))
                    .collect();
                if items.is_empty() {
                    empty_line(i18n::t("query.noMatchingDeletedRows"), muted)
                } else {
                    v_flex()
                        .gap_2()
                        .children(
                            items
                                .into_iter()
                                .map(|entry| deletion_row(id, entry, cx).into_any_element()),
                        )
                        .into_any_element()
                }
            }
            HistoryTab::Renames => {
                let items: Vec<&RenameHistoryEntry> = self
                    .renames
                    .iter()
                    .filter(|entry| {
                        matches(&[
                            entry.schema.as_str(),
                            entry.table.as_str(),
                            entry.old_name.as_str(),
                            entry.new_name.as_str(),
                        ])
                    })
                    .collect();
                if items.is_empty() {
                    empty_line(i18n::t("query.noMatchingRenames"), muted)
                } else {
                    v_flex()
                        .gap_2()
                        .children(
                            items
                                .into_iter()
                                .map(|entry| rename_row(id, entry, cx).into_any_element()),
                        )
                        .into_any_element()
                }
            }
            HistoryTab::Backups => {
                let items: Vec<&backup::Entry> = self
                    .backups
                    .iter()
                    .filter(|entry| matches(&[entry.table.as_str(), entry.sql.as_str()]))
                    .collect();
                if items.is_empty() {
                    empty_line(i18n::t("query.noBackups"), muted)
                } else {
                    let today = chrono::Local::now().date_naive();
                    let days: Vec<_> = items.iter().map(|entry| day_of(entry.created_ms)).collect();
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for (index, entry) in items.iter().enumerate() {
                        if index == 0 || days[index] != days[index - 1] {
                            let label = if days[index] == Some(today) {
                                i18n::t("backup.today")
                            } else {
                                i18n::t("backup.earlier")
                            };
                            rows.push(
                                div()
                                    .pt_2()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(muted)
                                    .child(label)
                                    .into_any_element(),
                            );
                        }
                        let last = index + 1 == items.len() || days[index + 1] != days[index];
                        rows.push(
                            backup_row(id, entry, index == 0, last, self, cx).into_any_element(),
                        );
                    }
                    v_flex().children(rows).into_any_element()
                }
            }
        };

        v_flex()
            .size_full()
            .min_h_0()
            .gap_2()
            .p_2()
            .border_1()
            .rounded_md()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i18n::t("query.history")),
                    )
                    .child(
                        Button::new(("history-close", id))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("common.close"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle_history(id, cx)),
                            ),
                    ),
            )
            .child(tabs)
            .child(Input::new(&self.search).small().cleanable(true))
            .children((tab == HistoryTab::Queries).then(|| {
                h_flex().gap_1().children(
                    [
                        (Only::Pinned, "history.pinned"),
                        (Only::Failed, "history.failed"),
                    ]
                    .map(|(only, label)| {
                        Button::new(("history-only", id * 2 + only as u64))
                            .ghost()
                            .xsmall()
                            .selected(self.only == Some(only))
                            .label(i18n::t(label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter_history(id, only, cx);
                            }))
                    }),
                )
            }))
            .child(
                div()
                    .id(("history-list", id))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(list),
            )
            .into_any_element()
    }
}

fn tab_button(
    id: u64,
    label: String,
    tab: HistoryTab,
    active: HistoryTab,
    cx: &mut Context<AppView>,
) -> Button {
    let button = Button::new(("history-tab", id * 4 + tab as u64))
        .xsmall()
        .label(label);
    let button = if tab == active {
        button.primary()
    } else {
        button.ghost()
    };
    button.on_click(cx.listener(move |this, _, _, cx| this.set_history_tab(id, tab, cx)))
}

fn empty_line(text: String, muted: Hsla) -> AnyElement {
    div()
        .py_2()
        .text_color(muted)
        .child(text)
        .into_any_element()
}

/// One past query. The text is a button that loads it into the editor, so it
/// takes the keyboard; pin, copy and delete act on it alone. A delete asks
/// first, in a flat block of its own, as a restore does.
fn query_row(id: u64, entry: &QueryHistoryEntry, asking: bool, cx: &mut Context<AppView>) -> Div {
    let copy_text = entry.sql.clone();
    let remove_id = entry.id.clone();
    let confirm_id = entry.id.clone();
    let pin_id = entry.id.clone();
    let open_sql = entry.sql.clone();
    let preview: String = if entry.sql.chars().count() > PREVIEW_CHARS {
        let cut: String = entry.sql.chars().take(PREVIEW_CHARS).collect();
        format!("{cut}…")
    } else {
        entry.sql.clone()
    };
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;
    let open = Button::new(SharedString::from(format!("hq-open-{id}-{}", entry.id)))
        .ghost()
        .w_full()
        .h_auto()
        .py_1()
        .justify_start()
        .tooltip(entry.sql.clone())
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .font_family(ui::MONO)
                .text_color(cx.theme().foreground)
                .child(preview),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_history_sql(id, open_sql.clone(), window, cx);
        }));
    let footer = if asking {
        h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(danger)
                    .child(i18n::t("history.confirmDelete")),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("hq-no-{id}-{}", entry.id)))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("common.cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_delete(id, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("hq-yes-{id}-{}", entry.id)))
                            .danger()
                            .xsmall()
                            .label(i18n::t("history.delete"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_history_entry(
                                    id,
                                    HistoryTab::Queries,
                                    confirm_id.clone(),
                                    cx,
                                );
                            })),
                    ),
            )
    } else {
        h_flex()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(format_relative_time(entry.ts))
                    .children(entry.duration_ms.map(|ms| format!("{ms} ms")))
                    .children(
                        entry
                            .failed
                            .then(|| div().text_color(danger).child(i18n::t("history.error"))),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("hq-pin-{id}-{}", entry.id)))
                            .ghost()
                            .xsmall()
                            .icon(ui::icon(IconName::Pin))
                            .selected(entry.pinned)
                            .tooltip(i18n::t("history.pin"))
                            .accessibility_label(i18n::t("history.pin"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pin_history_entry(id, pin_id.clone(), cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("hq-copy-{id}-{}", entry.id)))
                            .ghost()
                            .xsmall()
                            .icon(ui::icon(IconName::Copy))
                            .tooltip(i18n::t("query.copyToClipboard"))
                            .accessibility_label(i18n::t("query.copyToClipboard"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("hq-del-{id}-{}", entry.id)))
                            .ghost()
                            .xsmall()
                            .icon(ui::icon(IconName::Trash))
                            .tooltip(i18n::t("query.deleteFromHistory"))
                            .accessibility_label(i18n::t("query.deleteFromHistory"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_delete(id, HistoryTab::Queries, remove_id.clone(), cx);
                            })),
                    ),
            )
    };
    v_flex()
        .p_2()
        .gap_1()
        .rounded_md()
        .bg(cx.theme().muted.opacity(0.5))
        .child(open)
        .child(footer)
}

/// One deleted row: shows its key, and offers a rollback INSERT and delete.
/// The size of a backup in the units people read.
fn size_text(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let size = bytes as f64;
    if size < KIB {
        format!("{bytes} B")
    } else if size < KIB * KIB {
        format!("{:.1} KB", size / KIB)
    } else {
        format!("{:.1} MB", size / (KIB * KIB))
    }
}

/// The day a backup was taken, in this computer's time zone.
fn day_of(ms: i64) -> Option<chrono::NaiveDate> {
    use chrono::TimeZone as _;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|time| time.date_naive())
}

/// One backup in the tree: a dot on a rail that joins the backups of one day,
/// then what it holds and the actions on it. A restore asks first, in a block
/// of its own with the danger colour.
fn backup_row(
    tab_id: u64,
    entry: &backup::Entry,
    newest: bool,
    last: bool,
    panel: &HistoryPanel,
    cx: &mut Context<AppView>,
) -> Div {
    let muted = cx.theme().muted_foreground;
    let line_color = muted.opacity(0.35);
    let background = cx.theme().background;
    let danger = cx.theme().danger;
    let asking = panel.confirming.as_deref() == Some(entry.id.as_str());
    let asking_delete = matches!(
        &panel.confirming_delete,
        Some((HistoryTab::Backups, pending)) if *pending == entry.id
    );
    let busy = panel.restoring.as_deref() == Some(entry.id.as_str());
    let (kind, kind_color) = match entry.kind {
        backup::Kind::Update => (i18n::t("backup.kindUpdate"), cx.theme().success),
        backup::Kind::Delete => (i18n::t("backup.kindDelete"), danger),
    };
    let target = match &entry.schema {
        Some(schema) => format!("{schema}.{}", entry.table),
        None => entry.table.clone(),
    };
    let rows = i18n::tv("backup.rowCount", &[("count", entry.rows.to_string())]);
    let dot = div().size(px(9.)).rounded_full().flex_shrink_0();
    let dot = if newest {
        dot.bg(kind_color)
    } else {
        dot.border_2().border_color(kind_color).bg(background)
    };
    let rail = v_flex()
        .items_center()
        .w(px(16.))
        .pt(px(5.))
        .child(dot)
        .children((!last).then(|| div().w(px(2.)).flex_1().bg(line_color)));
    let header = h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(kind_color)
                        .flex_shrink_0()
                        .child(kind),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .min_w_0()
                        .truncate()
                        .child(target),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .flex_shrink_0()
                .child(format_relative_time(entry.created_ms)),
        );
    let full_sql = entry.sql.clone();
    let sql = div()
        .id(SharedString::from(format!("backup-sql-{}", entry.id)))
        .font_family(ui::MONO)
        .text_xs()
        .text_color(muted)
        .line_clamp(2)
        .tooltip(move |window, cx| Tooltip::new(full_sql.clone()).build(window, cx))
        .child(entry.sql.clone());
    let confirm_id = entry.id.clone();
    let restore_id = entry.id.clone();
    let delete_id = entry.id.clone();
    let confirm_delete_id = entry.id.clone();
    let actions = if asking_delete {
        v_flex()
            .gap_1()
            .pt_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(danger)
                    .child(i18n::t("backup.confirmDelete")),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("bk-dno-{tab_id}-{}", entry.id)))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("common.cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_delete(tab_id, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("bk-dyes-{tab_id}-{}", entry.id)))
                            .danger()
                            .xsmall()
                            .label(i18n::t("backup.delete"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_backup(tab_id, confirm_delete_id.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    } else if asking {
        v_flex()
            .gap_1()
            .pt_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(danger)
                    .child(i18n::tv(
                        "backup.confirmRestore",
                        &[("count", entry.rows.to_string())],
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("backup.confirmHint")),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("bk-no-{tab_id}-{}", entry.id)))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("common.cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_restore(tab_id, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("bk-yes-{tab_id}-{}", entry.id)))
                            .danger()
                            .xsmall()
                            .label(i18n::t("backup.restore"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.restore_backup(tab_id, confirm_id.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    } else if busy {
        let stop_id = entry.id.clone();
        h_flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("backup.restoring")),
            )
            .child(
                Button::new(SharedString::from(format!("bk-stop-{tab_id}-{}", entry.id)))
                    .ghost()
                    .xsmall()
                    .label(i18n::t("backup.stop"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stop_restore(stop_id.clone(), cx);
                    })),
            )
            .into_any_element()
    } else {
        h_flex()
            .items_center()
            .justify_between()
            .child(
                Button::new(SharedString::from(format!("bk-rs-{tab_id}-{}", entry.id)))
                    .outline()
                    .xsmall()
                    .label(i18n::t("backup.restore"))
                    .tooltip(i18n::t("backup.restoreTip"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ask_restore(tab_id, restore_id.clone(), cx);
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("bk-del-{tab_id}-{}", entry.id)))
                    .ghost()
                    .xsmall()
                    .label(i18n::t("backup.delete"))
                    .tooltip(i18n::t("backup.deleteTip"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ask_delete(tab_id, HistoryTab::Backups, delete_id.clone(), cx);
                    })),
            )
            .into_any_element()
    };
    let body = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .pb_4()
        .child(header)
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("{rows} · {}", size_text(entry.bytes))),
        )
        .child(sql)
        .child(div().pt_1().child(actions));
    h_flex().gap_3().items_stretch().child(rail).child(body)
}

fn deletion_row(id: u64, entry: &DeleteHistoryEntry, cx: &mut Context<AppView>) -> Div {
    let muted = cx.theme().muted_foreground;
    let keys = if entry.primary_keys.is_empty() {
        i18n::t("query.noPk")
    } else {
        entry
            .primary_keys
            .iter()
            .map(|pk| {
                let value = entry.row.get(pk).map(display_value).unwrap_or_default();
                format!("{pk}={value}")
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let rollback_id = entry.id.clone();
    let remove_id = entry.id.clone();
    v_flex()
        .p_2()
        .gap_1()
        .rounded_md()
        .bg(cx.theme().muted.opacity(0.5))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(i18n::tv(
                    "query.deletedTable",
                    &[("table", format!("{}.{}", entry.schema, entry.table))],
                )),
        )
        .child(
            div()
                .text_xs()
                .font_family(ui::MONO)
                .child(i18n::tv("query.keyLabel", &[("keys", keys)])),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format_relative_time(entry.deleted_at)),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("hd-rb-{id}-{}", entry.id)))
                                .outline()
                                .xsmall()
                                .label(i18n::t("query.rollback"))
                                .tooltip(i18n::t("query.rollbackInsertTitle"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.rollback_history_entry(
                                        id,
                                        HistoryTab::Deletions,
                                        rollback_id.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("hd-del-{id}-{}", entry.id)))
                                .ghost()
                                .xsmall()
                                .icon(ui::icon(IconName::Trash))
                                .tooltip(i18n::t("query.deleteHistoryEntry"))
                                .accessibility_label(i18n::t("query.deleteHistoryEntry"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_history_entry(
                                        id,
                                        HistoryTab::Deletions,
                                        remove_id.clone(),
                                        cx,
                                    );
                                })),
                        ),
                ),
        )
}

/// One rename: names the old and new identifiers, and offers a rollback ALTER and delete.
fn rename_row(id: u64, entry: &RenameHistoryEntry, cx: &mut Context<AppView>) -> Div {
    let muted = cx.theme().muted_foreground;
    let label = match entry.kind {
        RenameKind::Table => i18n::tv(
            "query.renameTableLabel",
            &[
                ("from", format!("{}.{}", entry.schema, entry.old_name)),
                ("to", entry.new_name.clone()),
            ],
        ),
        RenameKind::Column => i18n::tv(
            "query.renameColumnLabel",
            &[
                (
                    "from",
                    format!("{}.{}.{}", entry.schema, entry.table, entry.old_name),
                ),
                ("to", entry.new_name.clone()),
            ],
        ),
    };
    let rollback_id = entry.id.clone();
    let remove_id = entry.id.clone();
    v_flex()
        .p_2()
        .gap_1()
        .rounded_md()
        .bg(cx.theme().muted.opacity(0.5))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format_relative_time(entry.renamed_at)),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("hr-rb-{id}-{}", entry.id)))
                                .outline()
                                .xsmall()
                                .label(i18n::t("query.rollback"))
                                .tooltip(i18n::t("query.rollbackRenameTitle"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.rollback_history_entry(
                                        id,
                                        HistoryTab::Renames,
                                        rollback_id.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("hr-del-{id}-{}", entry.id)))
                                .ghost()
                                .xsmall()
                                .icon(ui::icon(IconName::Trash))
                                .tooltip(i18n::t("query.deleteHistoryEntry"))
                                .accessibility_label(i18n::t("query.deleteHistoryEntry"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_history_entry(
                                        id,
                                        HistoryTab::Renames,
                                        remove_id.clone(),
                                        cx,
                                    );
                                })),
                        ),
                ),
        )
}

/// Text of a stored value for a key summary: strings as they are, the rest as JSON.
fn display_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "NULL".to_string(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Rollback for a deleted row: re-inserts it with every stored column.
pub fn rollback_insert_sql(driver: Driver, entry: &DeleteHistoryEntry) -> String {
    let names: Vec<&String> = entry.row.keys().collect();
    let columns = names
        .iter()
        .map(|name| quote_ident(driver, name))
        .collect::<Vec<_>>()
        .join(", ");
    let values = names
        .iter()
        .map(|name| {
            // Entries saved without column types fall back to type 0 (unknown).
            let oid = entry
                .fields
                .iter()
                .find(|field| &field.name == *name)
                .map_or(0, |field| field.data_type_id);
            stored_value_literal(driver, &entry.row[name.as_str()], oid)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let target = quote_qualified(driver, &[entry.schema.as_str(), entry.table.as_str()]);
    let comment = i18n::tv(
        "sqlComments.rollbackDelete",
        &[("table", format!("{}.{}", entry.schema, entry.table))],
    );
    format!("-- {comment}\nBEGIN;\nINSERT INTO {target} ({columns}) VALUES ({values});\nCOMMIT;")
}

/// The statement that undoes one recorded delete. A Redis row is put back by its
/// restore commands, run on its key's database; a SQL row is inserted again.
pub fn rollback_sql(driver: Driver, entry: &DeleteHistoryEntry) -> Result<String, String> {
    if entry.restore.is_empty() {
        return Ok(rollback_insert_sql(driver, entry));
    }
    let db = redis_driver::parse_schema(&entry.schema)?;
    Ok(redis_edit::statement(db, &entry.restore))
}

/// Rollback for a rename: renames the object back to its old name.
pub fn rollback_rename_sql(driver: Driver, entry: &RenameHistoryEntry) -> String {
    match entry.kind {
        RenameKind::Table => {
            let comment = i18n::tv(
                "sqlComments.rollbackRenameTable",
                &[
                    ("from", format!("{}.{}", entry.schema, entry.new_name)),
                    ("to", entry.old_name.clone()),
                ],
            );
            let target = quote_qualified(driver, &[entry.schema.as_str(), entry.new_name.as_str()]);
            format!(
                "-- {comment}\nBEGIN;\nALTER TABLE {target} RENAME TO {};\nCOMMIT;",
                quote_ident(driver, &entry.old_name)
            )
        }
        RenameKind::Column => {
            let comment = i18n::tv(
                "sqlComments.rollbackRenameColumn",
                &[
                    ("from", entry.new_name.clone()),
                    ("to", entry.old_name.clone()),
                    ("table", format!("{}.{}", entry.schema, entry.table)),
                ],
            );
            let target = quote_qualified(driver, &[entry.schema.as_str(), entry.table.as_str()]);
            format!(
                "-- {comment}\nBEGIN;\nALTER TABLE {target} RENAME COLUMN {} TO {};\nCOMMIT;",
                quote_ident(driver, &entry.new_name),
                quote_ident(driver, &entry.old_name)
            )
        }
    }
}

impl AppView {
    fn history_mut(&mut self, tab_id: u64) -> Option<&mut HistoryPanel> {
        match self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            Some(TabBody::Query(query)) => Some(&mut query.history),
            _ => None,
        }
    }

    /// Reloads the three stored lists into the tab's panel.
    fn reload_history(&mut self, tab_id: u64) {
        let queries = prefs::query_history(&self.backend.store);
        let deletions = prefs::delete_history(&self.backend.store);
        let renames = prefs::rename_history(&self.backend.store);
        let backups = prefs::backups(&self.backend.store);
        if let Some(panel) = self.history_mut(tab_id) {
            panel.queries = queries;
            panel.deletions = deletions;
            panel.renames = renames;
            panel.backups = backups;
        }
    }

    /// Shows or hides the panel; opening it reads the stored lists afresh.
    pub fn toggle_history(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(panel) = self.history_mut(tab_id) else {
            return;
        };
        panel.open = !panel.open;
        let opening = panel.open;
        if opening {
            self.reload_history(tab_id);
        }
        cx.notify();
    }

    /// Asks for a yes before a backup is put back over the rows it changed.
    pub fn ask_restore(&mut self, tab_id: u64, id: String, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.confirming = Some(id);
            panel.confirming_delete = None;
        }
        cx.notify();
    }

    /// Asks for a yes before a query or a backup is deleted.
    pub fn ask_delete(&mut self, tab_id: u64, tab: HistoryTab, id: String, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.confirming = None;
            panel.confirming_delete = Some((tab, id));
        }
        cx.notify();
    }

    pub fn cancel_delete(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.confirming_delete = None;
        }
        cx.notify();
    }

    pub fn cancel_restore(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.confirming = None;
        }
        cx.notify();
    }

    /// Puts the rows of a backup back, on a session of its own. One restore
    /// runs at a time; the panel says so while it runs.
    pub fn restore_backup(&mut self, tab_id: u64, id: String, cx: &mut Context<Self>) {
        let Some(panel) = self.history_mut(tab_id) else {
            return;
        };
        if panel.restoring.is_some() {
            return;
        }
        panel.confirming = None;
        panel.restoring = Some(id.clone());
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::backup::restore(&backend, &id).await },
            move |this, reply: serde_json::Value, cx| {
                if let Some(panel) = this.history_mut(tab_id) {
                    panel.restoring = None;
                }
                let text = match reply["ok"].as_bool() {
                    Some(true) => i18n::tv(
                        "backup.rowsRestored",
                        &[("count", reply["rows"].to_string())],
                    ),
                    _ if reply["error"].as_str() == Some(CANCELED) => {
                        i18n::t("backup.restoreStopped")
                    }
                    _ => reply["error"].as_str().unwrap_or_default().to_string(),
                };
                this.set_status(text);
                this.reload_history(tab_id);
                cx.notify();
            },
        );
    }

    /// Stops a running restore of a backup. The reply then arrives as a
    /// canceled restore; see `restore_backup`.
    pub fn stop_restore(&mut self, id: String, cx: &mut Context<Self>) {
        let key = format!("restore-{id}");
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_cancel(&backend, &key).await },
            |_, _, _| {},
        );
    }

    /// Removes a backup and its file. The panel asks first; see `ask_delete`.
    pub fn delete_backup(&mut self, tab_id: u64, id: String, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.confirming_delete = None;
        }
        let reply = service::backup::delete(&self.backend, &id);
        if reply["ok"] != true {
            self.set_status(reply["error"].as_str().unwrap_or_default().to_string());
        }
        self.reload_history(tab_id);
        cx.notify();
    }

    pub fn set_history_tab(&mut self, tab_id: u64, tab: HistoryTab, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.tab = tab;
            panel.confirming_delete = None;
        }
        cx.notify();
    }

    /// Shows only the pinned or only the failed queries; a second click undoes it.
    fn filter_history(&mut self, tab_id: u64, only: Only, cx: &mut Context<Self>) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.only = (panel.only != Some(only)).then_some(only);
        }
        cx.notify();
    }

    fn pin_history_entry(&mut self, tab_id: u64, id: String, cx: &mut Context<Self>) {
        prefs::toggle_history_pin(&self.backend.store, &id);
        self.reload_history(tab_id);
        cx.notify();
    }

    /// Puts `sql` into the tab's editor (replacing its text) and closes the panel.
    pub fn open_history_sql(
        &mut self,
        tab_id: u64,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(TabBody::Query(query)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let editor = query.editor.clone();
        editor.update(cx, |editor, cx| editor.set_value(sql, window, cx));
        if let Some(panel) = self.history_mut(tab_id) {
            panel.open = false;
        }
        cx.notify();
    }

    /// Removes one entry from the stored list it belongs to.
    pub fn remove_history_entry(
        &mut self,
        tab_id: u64,
        tab: HistoryTab,
        id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.history_mut(tab_id) {
            panel.confirming_delete = None;
        }
        let store = &self.backend.store;
        match tab {
            HistoryTab::Queries => prefs::delete_query_history(store, &id),
            HistoryTab::Deletions => prefs::delete_delete_history(store, &id),
            HistoryTab::Renames => prefs::delete_rename_history(store, &id),
            // Backups are removed with their files: see `delete_backup`.
            HistoryTab::Backups => {}
        }
        self.reload_history(tab_id);
        cx.notify();
    }

    /// Builds the rollback statement for a deletion or rename entry.
    ///
    /// The panel lists entries of every connection, so the statement goes to
    /// the connection the entry was recorded on: into this tab's editor when
    /// that is the tab's own, otherwise into a new tab. An entry whose
    /// connection is unknown or was deleted uses this tab.
    pub fn rollback_history_entry(
        &mut self,
        tab_id: u64,
        tab: HistoryTab,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_connection) = self.tab_connection(tab_id) else {
            return;
        };
        let resolve = |recorded: Option<String>| {
            recorded
                .filter(|connection| self.profile(connection).is_some())
                .unwrap_or_else(|| tab_connection.clone())
        };
        let mut failure = None;
        let rollback = match tab {
            HistoryTab::Queries | HistoryTab::Backups => None,
            HistoryTab::Deletions => prefs::delete_history(&self.backend.store)
                .into_iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| {
                    let connection = resolve(Some(entry.connection_id.clone()));
                    match rollback_sql(self.table_driver(&connection), &entry) {
                        Ok(sql) => Some((connection, sql)),
                        Err(error) => {
                            failure = Some(error);
                            None
                        }
                    }
                }),
            HistoryTab::Renames => prefs::rename_history(&self.backend.store)
                .into_iter()
                .find(|entry| entry.id == id)
                .map(|entry| {
                    let connection = resolve(entry.connection_id.clone());
                    let sql = rollback_rename_sql(self.table_driver(&connection), &entry);
                    (connection, sql)
                }),
        };
        if let Some(error) = failure {
            self.set_status(error);
            cx.notify();
            return;
        }
        let Some((connection, sql)) = rollback else {
            return;
        };
        if connection == tab_connection {
            self.open_history_sql(tab_id, sql, window, cx);
        } else {
            self.new_query_tab_on(connection, Some(sql), window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Driver, rollback_insert_sql, rollback_rename_sql, rollback_sql};
    use crate::core::model::workspace::{DeleteHistoryEntry, RenameHistoryEntry, RenameKind};
    use crate::core::service::{self, Backend};
    use crate::core::storage::store::Store;
    use serde_json::json;

    #[test]
    fn a_redis_delete_rolls_back_to_its_restore_commands() {
        let mut entry = deletion();
        entry.schema = "5".to_string();
        entry.table = "user".to_string();
        entry.restore = vec!["HSETNX \"user\" \"city\" \"Hanoi\"".to_string()];
        assert_eq!(
            rollback_sql(Driver::Redis, &entry).unwrap(),
            "SELECT 5\nHSETNX \"user\" \"city\" \"Hanoi\""
        );
        // A SQL row has no restore commands, so it still rolls back with an INSERT.
        assert!(
            rollback_sql(Driver::Postgres, &deletion())
                .unwrap()
                .contains("INSERT INTO")
        );
        // A schema that is not a database number cannot be restored.
        entry.schema = "public".to_string();
        assert!(rollback_sql(Driver::Redis, &entry).is_err());
    }

    fn deletion() -> DeleteHistoryEntry {
        DeleteHistoryEntry {
            id: "d1".to_string(),
            schema: "public".to_string(),
            table: "users".to_string(),
            row: json!({"id": 7, "name": "Ann"}).as_object().unwrap().clone(),
            primary_keys: vec!["id".to_string()],
            fields: Vec::new(),
            deleted_at: 0,
            connection_id: "c1".to_string(),
            sql_used: String::new(),
            restore: Vec::new(),
        }
    }

    #[test]
    fn rollback_insert_restores_every_stored_column() {
        let sql = rollback_insert_sql(Driver::Postgres, &deletion());
        assert!(sql.contains("INSERT INTO \"public\".\"users\""), "{sql}");
        assert!(sql.contains("\"id\""), "{sql}");
        assert!(sql.contains("\"name\""), "{sql}");
        assert!(sql.contains("'Ann'"), "{sql}");
        assert!(sql.trim_end().ends_with("COMMIT;"), "{sql}");
    }

    /// Needs a PostgreSQL server: set `FLASHDB_TEST_PG` to its host
    /// (user `postgres`, password `test`, database `shop`).
    #[test]
    #[ignore]
    fn rollback_restores_a_deleted_row_on_postgres() {
        let host = std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG");
        let path = std::env::temp_dir().join(format!("flashdb-pg-{}.json", std::process::id()));
        let store = Store::open(path.clone()).expect("test store");
        store
            .set(
                "connections",
                json!([{"id": "pg", "name": "pg", "driver": "postgres", "host": host,
                "port": 5432, "database": "shop", "user": "postgres", "password": "test"}]),
            )
            .expect("save profile");
        let backend = Backend::new(store);
        crate::app::backend_runtime().block_on(async {
            let run = async |sql: &str| {
                let reply = service::query_run(&backend, "pg", sql).await;
                assert_eq!(reply["ok"], json!(true), "{sql}\n{reply}");
                reply
            };
            let connected = service::connection_connect(&backend, "pg").await;
            assert_eq!(connected["ok"], json!(true), "{connected}");
            run("DROP TABLE IF EXISTS rollback_types").await;
            run(
                r#"CREATE TABLE rollback_types (id bigint PRIMARY KEY, tags text[], nums int[],
                docs jsonb[], grid int[], plain json, word jsonb, list jsonb, obj jsonb,
                span interval, raw bytea, note text)"#,
            )
            .await;
            run(r#"INSERT INTO rollback_types VALUES (9007199254740993,
                ARRAY['a,b', 'say "hi"', 'back\slash', '', 'NULL', NULL, 'it''s', '{x}'],
                '{1,NULL,3}', ARRAY['{"a": 1}'::jsonb, '"s"'::jsonb], '{{1,2},{3,4}}',
                '"text"', '"just text"', '[1, "two"]', '{"k": "v"}',
                '1 year 2 days 03:00:00', '\x00ff', 'plain')"#)
            .await;
            let everything = "SELECT rollback_types::text AS row FROM rollback_types";
            let before = run(everything).await["rows"].clone();
            let read = run("SELECT * FROM rollback_types").await;
            let mut entry = deletion();
            entry.table = "rollback_types".to_string();
            entry.row = read["rows"][0].as_object().unwrap().clone();
            entry.fields = serde_json::from_value(read["fields"].clone()).unwrap();
            run("DELETE FROM rollback_types").await;
            run(&rollback_insert_sql(Driver::Postgres, &entry)).await;
            assert_eq!(run(everything).await["rows"], before);
            run("DROP TABLE rollback_types").await;
        });
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rollback_of_a_table_rename_moves_the_table_back() {
        let entry = RenameHistoryEntry {
            id: "r1".to_string(),
            kind: RenameKind::Table,
            schema: "public".to_string(),
            table: "people".to_string(),
            old_name: "users".to_string(),
            new_name: "people".to_string(),
            renamed_at: 0,
            connection_id: None,
        };
        let sql = rollback_rename_sql(Driver::Postgres, &entry);
        assert!(
            sql.contains("ALTER TABLE \"public\".\"people\" RENAME TO \"users\";"),
            "{sql}"
        );
    }

    #[test]
    fn rollback_of_a_column_rename_moves_the_column_back() {
        let entry = RenameHistoryEntry {
            id: "r2".to_string(),
            kind: RenameKind::Column,
            schema: "public".to_string(),
            table: "users".to_string(),
            old_name: "name".to_string(),
            new_name: "full_name".to_string(),
            renamed_at: 0,
            connection_id: None,
        };
        let sql = rollback_rename_sql(Driver::Postgres, &entry);
        assert!(
            sql.contains("RENAME COLUMN \"full_name\" TO \"name\";"),
            "{sql}"
        );
    }
}
