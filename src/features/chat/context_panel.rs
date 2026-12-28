//! The chat's context panel, on the right of the conversation: a summary of the
//! session, the connection, its tables with their columns and suggested
//! questions, and the queries the assistant ran. The rules are plain functions,
//! so that they can be tested apart from the view.

use crate::app::{AppView, parse_hex_color};
use crate::core::model::conversation::{Item, Query, State};
use crate::features::chat::commands::only_reads;
use crate::features::chat::view::{panel_note, section_heading};
use crate::features::query::chart_view::ChatCard;
use crate::i18n;
use crate::ui;
use crate::ui::logo::driver_logo;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The panel's width, and the window width from which it fits beside the chat.
pub const PANEL_WIDTH: f32 = 244.;
pub const PANEL_FITS: f32 = 1080.;

/// A table of a connection: (connection id, schema, table).
pub type TableKey = (String, String, String);

/// What the panel knows about a table once it has been opened.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableDetail {
    pub loading: bool,
    pub loaded: bool,
    /// (column name, data type) in table order.
    pub columns: Vec<(String, String)>,
    pub primary_key: Vec<String>,
    pub error: Option<String>,
}

/// What a column holds, judged from its type name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Temporal,
    Numeric,
    Text,
    Other,
}

pub fn column_kind(data_type: &str) -> Kind {
    let lower = data_type.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            if ["date", "time", "year", "interval"]
                .iter()
                .any(|part| word.contains(part))
            {
                Kind::Temporal
            } else if word.contains("char")
                || word.contains("text")
                || word.contains("string")
                || word == "enum"
            {
                Kind::Text
            } else if matches!(
                word,
                "bigint" | "smallint" | "tinyint" | "mediumint" | "bigserial" | "smallserial"
            ) || [
                "int", "float", "double", "decimal", "numeric", "real", "money", "number", "serial",
            ]
            .iter()
            .any(|part| word.starts_with(part))
            {
                Kind::Numeric
            } else {
                Kind::Other
            }
        })
        .find(|kind| *kind != Kind::Other)
        .unwrap_or(Kind::Other)
}

/// A question the panel offers about a table: its message key and the values
/// that fill it in.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub key: &'static str,
    pub args: Vec<(&'static str, String)>,
}

/// A column that names an identity or a link (`id`, `user_id`): counting or
/// totalling it means nothing, so the suggestions leave it out.
fn is_key_like(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "id" || lower.ends_with("_id")
}

/// Questions worth asking about a table, from its columns: its row count, rows
/// per day when it has a date, totals when it has a number, and so on.
pub fn suggestions(
    table: &str,
    columns: &[(String, String)],
    primary_key: &[String],
) -> Vec<Suggestion> {
    // The first column of a kind that is not part of the key.
    let first = |wanted: Kind| {
        columns
            .iter()
            .filter(|(name, _)| !primary_key.contains(name))
            .filter(|(name, _)| wanted != Kind::Numeric || !is_key_like(name))
            .find(|(_, data_type)| column_kind(data_type) == wanted)
            .map(|(name, _)| name.clone())
    };
    let table = table.to_string();
    let mut out = vec![Suggestion {
        key: "chat.sugCount",
        args: vec![("table", table.clone())],
    }];
    if let Some(column) = first(Kind::Temporal) {
        out.push(Suggestion {
            key: "chat.sugByDay",
            args: vec![("table", table.clone()), ("column", column)],
        });
    }
    if let Some(column) = first(Kind::Numeric) {
        out.push(Suggestion {
            key: "chat.sugSum",
            args: vec![("table", table.clone()), ("column", column)],
        });
    }
    if let Some(column) = first(Kind::Text) {
        out.push(Suggestion {
            key: "chat.sugDistinct",
            args: vec![("table", table.clone()), ("column", column)],
        });
    }
    // A key cannot repeat, so duplicates are looked for in the first other column.
    if let Some((column, _)) = columns.iter().find(|(name, _)| !primary_key.contains(name)) {
        out.push(Suggestion {
            key: "chat.sugDuplicates",
            args: vec![("table", table.clone()), ("column", column.clone())],
        });
    }
    out.push(Suggestion {
        key: "chat.sugSample",
        args: vec![("table", table)],
    });
    out
}

/// The session's totals: the queries that ran, reads and writes apart, the rows
/// the reads returned, and the time the queries took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub reads: u64,
    pub writes: u64,
    pub rows: u64,
    pub elapsed_ms: u64,
}

/// Adds up the queries that ran, done or failed. `reads` says whether a query
/// only reads; a failed write still counts as a write.
pub fn summarize<'a>(queries: impl IntoIterator<Item = (&'a Query, bool)>) -> Summary {
    let mut total = Summary::default();
    for (query, reads) in queries {
        if !matches!(query.state, State::Done | State::Failed) {
            continue;
        }
        total.elapsed_ms += query.elapsed_ms;
        if !reads {
            total.writes += 1;
            continue;
        }
        total.reads += 1;
        if query.state == State::Done {
            total.rows += query.row_count;
        }
    }
    total
}

/// A duration as a person reads it: "850 ms", "1.2 s", "2 min 5 s".
pub fn duration_label(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", ms as f64 / 1_000.0)
    } else {
        format!("{} min {} s", ms / 60_000, (ms % 60_000) / 1_000)
    }
}

impl AppView {
    /// The panel on the right of the chat; the header button shows or hides it.
    pub(crate) fn render_context_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, side, selected, success, danger, mono) = (
            theme.muted_foreground,
            theme.border,
            theme.sidebar,
            theme.secondary,
            theme.success,
            theme.danger,
            theme.mono_font_family.clone(),
        );
        let connection = self.chat_connection();
        let conn_id = connection.clone().unwrap_or_default();
        let live = connection
            .as_deref()
            .is_some_and(|id| self.connected.contains(id));
        let profile = connection.as_deref().and_then(|id| self.profile(id));
        let driver = self.table_driver(&self.chat.current.connection_id);
        let busy = self.chat.is_busy();

        // The summary counts every query of the conversation.
        let runs: Vec<(&Query, bool)> = self
            .chat
            .current
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Assistant { queries, .. } => Some(queries),
                Item::User(_) => None,
            })
            .flatten()
            .map(|query| (query, only_reads(driver, &query.sql)))
            .collect();
        let total = summarize(runs.iter().copied());
        let tile = |label: &str, value: String| {
            v_flex()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .child(div().text_xs().text_color(muted).child(label.to_string()))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value),
                )
        };
        let summary = v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(tile(&i18n::t("chat.statReads"), total.reads.to_string()))
                    .child(tile(&i18n::t("chat.statWrites"), total.writes.to_string())),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(tile(&i18n::t("chat.statRows"), total.rows.to_string()))
                    .child(tile(
                        &i18n::t("chat.statTime"),
                        duration_label(total.elapsed_ms),
                    )),
            );

        let connection_card = match profile {
            Some(profile) => {
                let accent = profile.accent();
                let read_only = profile.is_read_only();
                v_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(driver_logo(profile.config.driver, px(16.), cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(profile.config.name.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .child(div().size(px(7.)).rounded_full().bg(if live {
                                success
                            } else {
                                muted
                            }))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(parse_hex_color(&accent)))
                                    .child(profile.env_name()),
                            )
                            .child(div().text_color(muted).child(i18n::t(if live {
                                "chat.connected"
                            } else {
                                "chat.notConnected"
                            })))
                            .when(read_only, |row| {
                                row.child(
                                    div().text_color(muted).child(i18n::t("statusbar.readOnly")),
                                )
                            }),
                    )
                    .into_any_element()
            }
            None => panel_note(i18n::t("chat.noConnection").to_string(), muted).into_any_element(),
        };

        // Tables come from the cache the connection fills when it opens. Pinned
        // ones go first, in the order they were pinned.
        let tables: Vec<(String, String)> = connection
            .as_deref()
            .filter(|_| live)
            .and_then(|id| self.schemas.get(id))
            .map(|cache| cache.borrow().locations.clone())
            .unwrap_or_default();
        let qualified = |(schema, table): &(String, String)| format!("{schema}.{table}");
        let pins: Vec<String> = self.chat.pinned.get(&conn_id).cloned().unwrap_or_default();
        let mut ordered: Vec<(String, String)> = pins
            .iter()
            .filter_map(|pin| {
                tables
                    .iter()
                    .find(|table| qualified(table) == *pin)
                    .cloned()
            })
            .collect();
        ordered.extend(
            tables
                .iter()
                .filter(|table| !pins.contains(&qualified(table)))
                .cloned(),
        );
        let search = self
            .chat
            .table_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let shown: Vec<(String, String)> = ordered
            .into_iter()
            .filter(|table| search.is_empty() || qualified(table).to_lowercase().contains(&search))
            .take(300)
            .collect();

        let expanded = self.chat.expanded_table.clone();
        let table_list =
            if !live {
                panel_note(i18n::t("chat.connectToSeeTables").to_string(), muted).into_any_element()
            } else if tables.is_empty() {
                panel_note(i18n::t("chat.tablesEmpty").to_string(), muted).into_any_element()
            } else {
                v_flex()
                    .gap_2()
                    .child(Input::new(&self.chat.table_search).small().cleanable(true))
                    .child(if shown.is_empty() {
                        panel_note(i18n::t("chat.noMatchingTables").to_string(), muted)
                            .into_any_element()
                    } else {
                        v_flex()
                            .id("chat-panel-tables")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .children(shown.into_iter().enumerate().map(
                                |(index, (schema, table))| {
                                    let name = format!("{schema}.{table}");
                                    let key: TableKey =
                                        (conn_id.clone(), schema.clone(), table.clone());
                                    let is_open = expanded.as_ref() == Some(&key);
                                    let pinned = pins.contains(&name);
                                    let detail = self
                                        .chat
                                        .table_details
                                        .get(&key)
                                        .cloned()
                                        .unwrap_or_default();
                                    let mut row = v_flex().flex_shrink_0().child(
                                        h_flex()
                                            .id(("chat-table", index))
                                            .h(px(28.))
                                            .px_2()
                                            .gap_1()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(move |row| row.bg(selected))
                                            .child(ui::icon(if is_open {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            }))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .font_family(mono.clone())
                                                    .text_xs()
                                                    .child(name.clone()),
                                            )
                                            .child(
                                                Button::new(("chat-pin", index))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(ui::icon(IconName::Pin))
                                                    .selected(pinned)
                                                    .tooltip(i18n::t(if pinned {
                                                        "chat.unpinTable"
                                                    } else {
                                                        "chat.pinTable"
                                                    }))
                                                    .on_click({
                                                        let (conn, name) =
                                                            (conn_id.clone(), name.clone());
                                                        cx.listener(move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            this.toggle_pinned_table(
                                                                &conn,
                                                                name.clone(),
                                                                cx,
                                                            );
                                                        })
                                                    }),
                                            )
                                            .on_click({
                                                let key = key.clone();
                                                cx.listener(move |this, _, _, cx| {
                                                    this.toggle_table(key.clone(), cx)
                                                })
                                            }),
                                    );
                                    if is_open {
                                        let mut block = v_flex().gap_1().pl_6().pr_2().pb_2();
                                        if detail.loading {
                                            block = block.child(panel_note(
                                                i18n::t("chat.loadingColumns").to_string(),
                                                muted,
                                            ));
                                        } else if let Some(error) = detail.error.clone() {
                                            block = block.child(
                                                div()
                                                    .px_2()
                                                    .text_xs()
                                                    .text_color(danger)
                                                    .child(error),
                                            );
                                        } else if detail.loaded {
                                            block =
                                                block.children(detail.columns.iter().take(40).map(
                                                    |(column, data_type)| {
                                                        h_flex()
                                                            .gap_2()
                                                            .text_xs()
                                                            .child(
                                                                div()
                                                                    .font_family(mono.clone())
                                                                    .child(column.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .text_ellipsis()
                                                                    .text_color(muted)
                                                                    .child(data_type.clone()),
                                                            )
                                                            .when(
                                                                detail.primary_key.contains(column),
                                                                |row| {
                                                                    row.child(
                                                                        div()
                                                                            .px_1()
                                                                            .rounded_sm()
                                                                            .border_1()
                                                                            .border_color(border)
                                                                            .text_color(muted)
                                                                            .child("PK"),
                                                                    )
                                                                },
                                                            )
                                                    },
                                                ));
                                            block = block.child(
                                                div()
                                                    .pt_1()
                                                    .px_1()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(
                                                        i18n::t("chat.suggestedQuestions")
                                                            .to_string(),
                                                    ),
                                            );
                                            for (number, suggestion) in suggestions(
                                                &name,
                                                &detail.columns,
                                                &detail.primary_key,
                                            )
                                            .into_iter()
                                            .enumerate()
                                            {
                                                let text =
                                                    i18n::tv(suggestion.key, &suggestion.args);
                                                block = block.child(
                                                    div()
                                                        .id(("chat-suggest", index * 10 + number))
                                                        .px_2()
                                                        .py_1()
                                                        .rounded_md()
                                                        .text_xs()
                                                        .cursor_pointer()
                                                        .hover(move |row| row.bg(selected))
                                                        .child(text.clone())
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.fill_chat_input(
                                                                    text.clone(),
                                                                    window,
                                                                    cx,
                                                                )
                                                            },
                                                        )),
                                                );
                                            }
                                            let ask = i18n::tv(
                                                "chat.askTable",
                                                &[("name", name.clone())],
                                            );
                                            block = block.child(
                                                Button::new(("chat-ask-table", index))
                                                    .outline()
                                                    .small()
                                                    .w_full()
                                                    .label(
                                                        i18n::t("chat.askAboutTable").to_string(),
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.fill_chat_input(
                                                                ask.clone(),
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    )),
                                            );
                                        }
                                        row = row.child(block);
                                    }
                                    row
                                },
                            ))
                            .into_any_element()
                    })
                    .into_any_element()
            };

        // The newest queries first; a long conversation shows its last twenty.
        let mut recent: Vec<(ChatCard, &Query)> = Vec::new();
        for (item_index, item) in self.chat.current.items.iter().enumerate() {
            if let Item::Assistant { queries, .. } = item {
                for (query_index, query) in queries.iter().enumerate() {
                    recent.push((
                        (self.chat.current.id.clone(), item_index, query_index),
                        query,
                    ));
                }
            }
        }
        let recent: Vec<(ChatCard, &Query)> = recent.into_iter().rev().take(20).collect();
        let queries_body = if recent.is_empty() {
            panel_note(i18n::t("chat.noQueries").to_string(), muted).into_any_element()
        } else {
            v_flex()
                .id("chat-panel-queries")
                .max_h(px(300.))
                .overflow_y_scroll()
                .children(
                    recent
                        .into_iter()
                        .enumerate()
                        .map(|(index, (card, query))| {
                            let anchor = self.chat.anchor(&card);
                            let reads = only_reads(driver, &query.sql);
                            let ran = matches!(query.state, State::Done | State::Failed);
                            let (dot, status) = match query.state {
                                State::Done => {
                                    let rows = i18n::tv(
                                        "chat.rows",
                                        &[("count", query.row_count.to_string())],
                                    );
                                    let status = if query.elapsed_ms > 0 {
                                        format!("{rows} · {}", duration_label(query.elapsed_ms))
                                    } else {
                                        rows
                                    };
                                    (success, status)
                                }
                                State::Failed => (danger, i18n::t("chat.failed").to_string()),
                                State::Declined => (muted, i18n::t("chat.declined").to_string()),
                                State::Running => (muted, i18n::t("chat.running").to_string()),
                                State::Waiting => (muted, i18n::t("chat.waiting").to_string()),
                            };
                            let runnable = ran && reads && live && !busy;
                            let id = query.id.clone();
                            let sql = query.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                            h_flex()
                                .id(("chat-panel-query", index))
                                .h(px(28.))
                                .px_2()
                                .gap_2()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(move |row| row.bg(selected))
                                .child(div().size(px(7.)).flex_shrink_0().rounded_full().bg(dot))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(mono.clone())
                                        .text_xs()
                                        .child(sql),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(status),
                                )
                                .when(ran && reads, |row| {
                                    row.child(
                                        Button::new(("chat-rerun", index))
                                            .ghost()
                                            .xsmall()
                                            .icon(ui::icon(IconName::Play))
                                            .tooltip(i18n::t("chat.rerun"))
                                            .disabled(!runnable)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.rerun_chat_query(&id, cx);
                                            })),
                                    )
                                })
                                .on_click(
                                    cx.listener(move |_, _, window, cx| {
                                        anchor.scroll_to(window, cx)
                                    }),
                                )
                        }),
                )
                .into_any_element()
        };

        v_flex()
            .id("chat-panel")
            .w(px(PANEL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .p_2()
            .bg(side)
            .border_l_1()
            .border_color(border)
            .overflow_y_scroll()
            .child(section_heading("chat.sessionSummary", muted))
            .child(summary)
            .child(section_heading("chat.connections", muted))
            .child(connection_card)
            .child(section_heading("chat.tables", muted))
            .child(table_list)
            .child(section_heading("chat.queriesRun", muted))
            .child(queries_body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The UI glob above brings gpui's own `test` attribute into scope.
    use core::prelude::v1::test;

    fn column(name: &str, data_type: &str) -> (String, String) {
        (name.to_string(), data_type.to_string())
    }

    #[test]
    fn a_column_kind_comes_from_its_type_name() {
        assert_eq!(column_kind("integer"), Kind::Numeric);
        assert_eq!(column_kind("bigint"), Kind::Numeric);
        assert_eq!(column_kind("numeric(10,2)"), Kind::Numeric);
        assert_eq!(column_kind("double precision"), Kind::Numeric);
        assert_eq!(column_kind("timestamp without time zone"), Kind::Temporal);
        assert_eq!(column_kind("DATETIME"), Kind::Temporal);
        assert_eq!(column_kind("interval"), Kind::Temporal);
        assert_eq!(column_kind("character varying(255)"), Kind::Text);
        assert_eq!(column_kind("TEXT"), Kind::Text);
        // "point" and "print" contain "int" but are not numbers.
        assert_eq!(column_kind("point"), Kind::Other);
        assert_eq!(column_kind("jsonb"), Kind::Other);
        assert_eq!(column_kind(""), Kind::Other);
    }

    #[test]
    fn suggestions_follow_the_columns_and_skip_the_key_as_a_total() {
        let columns = vec![
            column("id", "integer"),
            column("created_at", "timestamp without time zone"),
            column("user_id", "integer"),
            column("total", "numeric(10,2)"),
            column("status", "character varying(20)"),
        ];
        let keys: Vec<&str> = suggestions("public.orders", &columns, &["id".to_string()])
            .iter()
            .map(|s| s.key)
            .collect();
        assert_eq!(
            keys,
            [
                "chat.sugCount",
                "chat.sugByDay",
                "chat.sugSum",
                "chat.sugDistinct",
                "chat.sugDuplicates",
                "chat.sugSample",
            ]
        );
        let by_day = suggestions("public.orders", &columns, &["id".to_string()])
            .into_iter()
            .find(|s| s.key == "chat.sugByDay")
            .unwrap();
        assert_eq!(
            by_day.args,
            vec![
                ("table", "public.orders".to_string()),
                ("column", "created_at".to_string()),
            ]
        );
        // user_id is a link, not an amount, so the total is of total.
        let sum = suggestions("public.orders", &columns, &["id".to_string()])
            .into_iter()
            .find(|s| s.key == "chat.sugSum")
            .unwrap();
        assert!(sum.args.contains(&("column", "total".to_string())));
        let duplicates = suggestions("public.orders", &columns, &["id".to_string()])
            .into_iter()
            .find(|s| s.key == "chat.sugDuplicates")
            .unwrap();
        assert!(
            duplicates
                .args
                .contains(&("column", "created_at".to_string()))
        );
    }

    #[test]
    fn a_table_with_no_columns_still_gets_the_plain_questions() {
        let keys: Vec<&str> = suggestions("events", &[], &[])
            .iter()
            .map(|s| s.key)
            .collect();
        assert_eq!(keys, ["chat.sugCount", "chat.sugSample"]);
    }

    #[test]
    fn the_summary_counts_only_queries_that_ran() {
        let done_read = Query {
            state: State::Done,
            row_count: 5,
            elapsed_ms: 120,
            ..Default::default()
        };
        let failed_read = Query {
            state: State::Failed,
            elapsed_ms: 30,
            ..Default::default()
        };
        let done_write = Query {
            state: State::Done,
            row_count: 3,
            elapsed_ms: 40,
            ..Default::default()
        };
        let declined = Query {
            state: State::Declined,
            ..Default::default()
        };
        let total = summarize([
            (&done_read, true),
            (&failed_read, true),
            (&done_write, false),
            (&declined, false),
        ]);
        assert_eq!(
            total,
            Summary {
                reads: 2,
                writes: 1,
                rows: 5,
                elapsed_ms: 190,
            }
        );
    }

    #[test]
    fn durations_read_as_people_say_them() {
        assert_eq!(duration_label(850), "850 ms");
        assert_eq!(duration_label(1_200), "1.2 s");
        assert_eq!(duration_label(125_000), "2 min 5 s");
    }
}
