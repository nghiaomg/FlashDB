//! How the chat mode looks: history and connections on the left, the
//! conversation and its composer in a centred column.

use crate::app::{AppView, parse_hex_color};
use crate::core::export::FileFormat;
use crate::core::model::conversation::{Item, Query, State};
use crate::core::model::driver::Driver;
use crate::features::chat::result::{can_run_again, rows_not_kept};
use crate::features::query::chart_view::{ChartTarget, ChatCard, render_chart};
use crate::features::settings::page::Section;
use crate::i18n;
use crate::ui;
use crate::ui::logo::driver_logo;
use crate::ui::markdown;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

const COLUMN: f32 = 760.;
const PREVIEW_ROWS: usize = 8;
const PREVIEW_COLUMNS: usize = 6;

fn cell(value: Option<&Value>) -> String {
    let text = match value {
        None | Some(Value::Null) => "NULL".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    };
    text.chars().take(80).collect()
}

impl AppView {
    pub(crate) fn render_chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_1()
            .min_h_0()
            .child(self.render_chat_sidebar(cx))
            .child(self.render_conversation(cx))
    }

    fn render_chat_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, selected, side) = (
            theme.muted_foreground,
            theme.border,
            theme.secondary,
            theme.sidebar,
        );
        let heading = |key: &str| {
            div()
                .px_2()
                .pt_3()
                .pb_1()
                .text_xs()
                .text_color(muted)
                .child(i18n::t(key))
        };
        let history = self.chat.history.iter().enumerate().map(|(index, chat)| {
            let (open, delete) = (chat.id.clone(), chat.id.clone());
            h_flex()
                .id(("chat", index))
                .group("chat-row")
                .flex_shrink_0()
                .h(px(30.))
                .px_2()
                .gap_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(selected))
                .when(chat.id == self.chat.current.id, |row| row.bg(selected))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(chat.title.clone()),
                )
                .child(
                    div()
                        .invisible()
                        .group_hover("chat-row", |d| d.visible())
                        .child(
                            Button::new(("delete-chat", index))
                                .ghost()
                                .xsmall()
                                .label("×")
                                .tooltip(i18n::t("chat.delete"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_chat(&delete, cx);
                                })),
                        ),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.open_chat(&open, cx)))
        });
        let current = self.chat_connection();
        let connections = self.profiles.iter().enumerate().map(|(index, profile)| {
            let id = profile.config.id.clone();
            let online = self.connected.contains(&id);
            let dot = if online {
                rgb(0x22c55e).into()
            } else {
                Hsla::from(rgb(parse_hex_color(&profile.accent()))).opacity(0.35)
            };
            h_flex()
                .id(("chat-connection", index))
                .flex_shrink_0()
                .h(px(30.))
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(selected))
                .when(current.as_deref() == Some(id.as_str()), |row| {
                    row.bg(selected)
                })
                .child(div().size(px(7.)).flex_shrink_0().rounded_full().bg(dot))
                .child(driver_logo(profile.config.driver, px(16.), cx))
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(profile.config.name.clone()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_chat_connection(id.clone(), window, cx)
                }))
        });
        let action_row = |id: &'static str, icon: IconName, label: &str| {
            h_flex()
                .id(id)
                .flex_shrink_0()
                .h(px(30.))
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(move |row| row.bg(selected))
                .child(ui::icon(icon))
                .child(i18n::t(label))
        };
        v_flex()
            .w(px(248.))
            .h_full()
            .flex_shrink_0()
            .p_2()
            .bg(side)
            .border_r_1()
            .border_color(border)
            .child(
                Button::new("new-chat")
                    .outline()
                    .w_full()
                    .label(i18n::t("chat.new"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
            )
            .child(heading("chat.recent"))
            .child(
                v_flex()
                    .id("chat-history")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(history),
            )
            .child(heading("chat.connections"))
            .child(
                v_flex()
                    .id("chat-connections")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .children(connections),
            )
            .child(
                action_row("chat-add-connection", IconName::Plus, "chat.addConnection").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.open_connection_dialog(None, window, cx)
                    }),
                ),
            )
            .child(
                action_row("chat-settings", IconName::Settings, "chat.settings").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.open_settings(Section::Agent, window, cx)
                    }),
                ),
            )
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let ready = self.chat.config.is_ready();
        let driver = self
            .chat_connection()
            .map(|id| self.table_driver(&id))
            .unwrap_or(Driver::Postgres);
        let suggestions = match driver {
            Driver::MongoDb => [
                "chat.suggestTables",
                "chat.suggestDocuments",
                "chat.suggestSlow",
            ],
            Driver::Redis => [
                "chat.suggestTables",
                "chat.suggestKeys",
                "chat.suggestExpiry",
            ],
            _ => [
                "chat.suggestTables",
                "chat.suggestCounts",
                "chat.suggestSlow",
            ],
        }
        .into_iter()
        .map(|key| {
            Button::new(key)
                .outline()
                .small()
                .label(i18n::t(key))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.chat.input.update(cx, |input, cx| {
                        input.set_value(i18n::t(key), window, cx);
                    });
                    this.send_chat(window, cx);
                }))
        })
        .collect::<Vec<_>>();
        v_flex()
            .items_center()
            .gap_3()
            .pt(px(120.))
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(i18n::t("chat.welcome")),
            )
            .child(
                div()
                    .max_w(px(460.))
                    .text_center()
                    .text_color(muted)
                    .child(i18n::t("chat.welcomeHint")),
            )
            .child(if ready {
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .children(suggestions)
            } else {
                h_flex().child(
                    Button::new("setup-api")
                        .primary()
                        .label(i18n::t("chat.setUp"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings(Section::Agent, window, cx)
                        })),
                )
            })
    }

    fn render_preview(&self, query: &Query, cx: &App) -> Div {
        let border = cx.theme().border;
        let columns = &query.columns[..query.columns.len().min(PREVIEW_COLUMNS)];
        let line = |values: Vec<String>, head: bool| {
            h_flex()
                .border_b_1()
                .border_color(border)
                .when(head, |row| {
                    row.text_color(cx.theme().muted_foreground)
                        .font_weight(FontWeight::MEDIUM)
                })
                .children(values.into_iter().map(|value| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .py_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(value)
                }))
        };
        let hidden_columns = query.columns.len() - columns.len();
        let mut note = i18n::tv("chat.rows", &[("count", query.row_count.to_string())]);
        if hidden_columns > 0 {
            note.push_str(&i18n::tv(
                "chat.moreColumns",
                &[("count", hidden_columns.to_string())],
            ));
        }
        v_flex()
            .text_xs()
            .when(!columns.is_empty() && !query.rows.is_empty(), |table| {
                table.child(line(columns.to_vec(), true)).children(
                    query
                        .rows
                        .iter()
                        .take(PREVIEW_ROWS)
                        .map(|row| line(columns.iter().map(|c| cell(row.get(c))).collect(), false)),
                )
            })
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
    }

    fn render_query(&self, index: (usize, usize), query: &Query, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (border, muted, code, danger, mono) = (
            theme.border,
            theme.muted_foreground,
            theme.muted,
            theme.danger,
            theme.mono_font_family.clone(),
        );
        let key = index.0 * 100 + index.1;
        let state = match query.state {
            State::Waiting => "chat.waiting",
            State::Running => "chat.running",
            State::Done => "chat.done",
            State::Failed => "chat.failed",
            State::Declined => "chat.declined",
        };
        let (run, decline) = (query.id.clone(), query.id.clone());
        let sql = query.sql.clone();
        let card: ChatCard = (self.chat.current.id.clone(), index.0, index.1);
        let done = query.state == State::Done;
        let chartable = done && !query.rows.is_empty() && !query.columns.is_empty();
        let exportable = chartable
            || (done
                && query.row_count > 0
                && can_run_again(
                    self.table_driver(&self.chat.current.connection_id),
                    &query.sql,
                ));
        let chart = self
            .chat
            .charts
            .get(&card)
            .filter(|_| chartable)
            .map(|choice| {
                let target = ChartTarget::Chat(card.clone());
                render_chart(target, *choice, &query.columns, &query.rows, cx)
            });
        let charted = chart.is_some();
        let partial = (query.rows.len() as u64) < query.row_count;
        let chart = chart.map(|chart| {
            v_flex()
                .px_2()
                .py_2()
                .gap_1()
                .child(div().h(px(320.)).child(chart))
                .when(partial, |area| {
                    area.child(div().text_xs().text_color(muted).child(i18n::tv(
                        "chat.chartPartial",
                        &[("count", query.rows.len().to_string())],
                    )))
                })
        });
        let title = if query.purpose.is_empty() {
            match self.table_driver(&self.chat.current.connection_id) {
                Driver::MongoDb => "MongoDB",
                Driver::Redis => "Redis",
                _ => "SQL",
            }
            .to_string()
        } else {
            query.purpose.clone()
        };
        v_flex()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(if query.state == State::Failed {
                                danger
                            } else {
                                muted
                            })
                            .child(i18n::t(state)),
                    ),
            )
            .child(
                div()
                    .id(("sql", key))
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .bg(code)
                    .text_xs()
                    .font_family(mono)
                    .child(query.sql.clone()),
            )
            .when(
                !charted && query.state == State::Done && !query.rows.is_empty(),
                |card| card.child(self.render_preview(query, cx)),
            )
            .children(chart)
            .when(
                query.state == State::Done && query.rows.is_empty(),
                |card| {
                    card.child(
                        div()
                            .px_3()
                            .py_1()
                            .text_xs()
                            .text_color(muted)
                            .child(i18n::tv(
                                if rows_not_kept(
                                    self.table_driver(&self.chat.current.connection_id),
                                    query,
                                ) {
                                    "chat.rowsNotKept"
                                } else {
                                    "chat.rows"
                                },
                                &[("count", query.row_count.to_string())],
                            )),
                    )
                },
            )
            .when(query.state == State::Failed, |card| {
                // Errors are not saved, so a reopened chat has the report only.
                let error = match query.columns.first() {
                    Some(error) => error.clone(),
                    None if query.report.starts_with("Blocked") => i18n::t("chat.blocked"),
                    None if query.report.starts_with("Not run") => i18n::t("chat.unchecked"),
                    None => query.report.clone(),
                };
                card.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .text_color(danger)
                        .child(error),
                )
            })
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .when(query.state == State::Waiting, |bar| {
                        bar.child(
                            Button::new(("run", key))
                                .primary()
                                .small()
                                .disabled(self.chat.is_busy())
                                .label(i18n::t("chat.run"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_chat_query(&run, true, cx)
                                })),
                        )
                        .child(
                            Button::new(("decline", key))
                                .outline()
                                .small()
                                .label(i18n::t("chat.decline"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.decline_chat_query(&decline, cx)
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .when(chartable, |bar| {
                        let card = card.clone();
                        bar.child(
                            Button::new(("chat-chart", key))
                                .ghost()
                                .xsmall()
                                .label(i18n::t("chart.title"))
                                .selected(charted)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_chat_chart(card.clone(), cx)
                                })),
                        )
                    })
                    .when(exportable, |bar| {
                        bar.child(self.render_chat_export(key, card, query, cx))
                    })
                    .child(
                        Button::new(("classic", key))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("chat.openClassic"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_in_classic(sql.clone(), window, cx)
                            })),
                    ),
            )
    }

    fn render_chat_export(
        &self,
        key: usize,
        card: ChatCard,
        query: &Query,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let app = cx.entity();
        let note = self.chat_export_note(query);
        Button::new(("chat-export", key))
            .ghost()
            .xsmall()
            .icon(ui::icon(IconName::Download))
            .label(i18n::t("classic.export"))
            .dropdown_menu(move |mut menu, _, _| {
                if let Some(note) = &note {
                    menu = menu.label(note.clone());
                }
                for (format, label) in [
                    (FileFormat::Csv, "result.exportCsv"),
                    (FileFormat::Json, "result.exportJson"),
                    (FileFormat::Xlsx, "result.exportXlsx"),
                ] {
                    let card = card.clone();
                    menu = menu.item(ui::menu_item(&app, i18n::t(label), move |this, _, cx| {
                        this.export_chat_result(card.clone(), format, cx)
                    }));
                }
                menu
            })
    }

    fn render_transcript(&self, cx: &mut Context<Self>) -> Div {
        let bubble = cx.theme().secondary;
        let mut column = v_flex().gap_4().py_6();
        for (index, item) in self.chat.current.items.iter().enumerate() {
            column = match item {
                Item::User(text) => column.child(
                    h_flex().justify_end().child(
                        div()
                            .max_w(px(560.))
                            .px_3()
                            .py_2()
                            .rounded_xl()
                            .bg(bubble)
                            .child(markdown::view(("user", index), text.clone())),
                    ),
                ),
                Item::Assistant { text, queries, .. } => {
                    let cards: Vec<Div> = queries
                        .iter()
                        .enumerate()
                        .map(|(n, query)| self.render_query((index, n), query, cx))
                        .collect();
                    column.child(
                        v_flex()
                            .gap_3()
                            .when(!text.is_empty(), |reply| {
                                reply.child(
                                    markdown::view(("reply", index), text.clone()).selectable(true),
                                )
                            })
                            .children(cards),
                    )
                }
            };
        }
        if let Some(text) = &self.chat.streaming {
            column = column.child(if text.is_empty() {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("chat.thinking"))
            } else {
                div().child(markdown::view("streaming", text.clone()))
            });
        }
        column.when_some(self.chat.error.clone(), |column, error| {
            column.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().danger)
                    .text_color(cx.theme().danger)
                    .child(error),
            )
        })
    }

    /// The model and effort menus. Only Anthropic's models have these names
    /// and levels, so other providers get the model name alone.
    fn render_model_pickers(&self, cx: &mut Context<Self>) -> AnyElement {
        let model = self.chat.config.model().to_string();
        if self.chat.config.provider != crate::core::llm::Provider::Anthropic {
            return div().child(model).into_any_element();
        }
        let efforts = std::iter::once(i18n::t("chat.effortAuto"))
            .chain(
                crate::core::llm::EFFORTS
                    .iter()
                    .map(|level| level.to_string()),
            )
            .collect::<Vec<_>>();
        let effort = match self.chat.config.effort() {
            Some(level) => level.to_string(),
            None => i18n::t("chat.effortAutoShort"),
        };
        h_flex()
            .gap_2()
            .child(ui::chooser(
                "chat-model",
                model,
                self.chat_models(),
                &cx.entity(),
                |this, index, cx| this.pick_chat_model(index, cx),
            ))
            .child(ui::chooser(
                "chat-effort",
                format!("{}: {effort}", i18n::t("chat.effort")),
                efforts,
                &cx.entity(),
                |this, index, cx| this.pick_chat_effort(index, cx),
            ))
            .into_any_element()
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, background) = (theme.border, theme.muted_foreground, theme.background);
        let busy = self.chat.is_busy();
        let connection = self
            .chat_connection()
            .and_then(|id| self.profile(&id))
            .map(|p| format!("{} · {}", p.config.name, p.env_name()))
            .unwrap_or_else(|| i18n::t("chat.noConnection"));
        v_flex()
            .gap_2()
            .pb_3()
            .child(
                v_flex()
                    .rounded_xl()
                    .border_1()
                    .border_color(border)
                    .bg(background)
                    .shadow_sm()
                    .p_2()
                    .gap_1()
                    .child(Textarea::new(&self.chat.input).appearance(false))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_3()
                            .px_1()
                            .text_xs()
                            .text_color(muted)
                            .child(div().child(connection))
                            .child(
                                Switch::new("auto-run")
                                    .small()
                                    .checked(self.chat.auto_run)
                                    .label(i18n::t("chat.autoRun"))
                                    .tooltip(i18n::t("chat.autoRunHint"))
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        this.set_auto_run(*on, cx)
                                    })),
                            )
                            .child(
                                Switch::new("share-rows")
                                    .small()
                                    .checked(self.chat.share_rows)
                                    .label(i18n::t("chat.shareRows"))
                                    .tooltip(i18n::t("chat.shareRowsHint"))
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        this.set_share_rows(*on, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(self.render_model_pickers(cx))
                            .child(if busy {
                                Button::new("stop")
                                    .outline()
                                    .small()
                                    .label(i18n::t("chat.stop"))
                                    .selected(true)
                                    .on_click(cx.listener(|this, _, _, cx| this.stop_chat(cx)))
                            } else {
                                Button::new("send")
                                    .primary()
                                    .small()
                                    .label(i18n::t("chat.send"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.send_chat(window, cx)
                                        }),
                                    )
                            }),
                    ),
            )
            .child(
                div()
                    .text_center()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("chat.disclaimer")),
            )
    }

    fn render_conversation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.chat.current.items.is_empty() && self.chat.streaming.is_none() {
            self.render_welcome(cx)
                .when_some(self.chat.error.clone(), |welcome, error| {
                    welcome.child(div().text_color(cx.theme().danger).child(error))
                })
        } else {
            self.render_transcript(cx)
        };
        let centred = |child: AnyElement| {
            h_flex()
                .w_full()
                .justify_center()
                .px_6()
                .child(div().w_full().max_w(px(COLUMN)).child(child))
        };
        v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id("chat-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.chat.scroll)
                    .child(centred(body.into_any_element())),
            )
            .child(centred(self.render_composer(cx).into_any_element()))
    }
}
