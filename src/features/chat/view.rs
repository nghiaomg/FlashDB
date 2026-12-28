//! How the chat mode looks: history and connections on the left, the
//! conversation and its composer in a centred column.

use crate::app::{AppView, parse_hex_color};
use crate::core::export::FileFormat;
use crate::core::model::ai_access::AiAccess;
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
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

const COLUMN: f32 = 760.;

/// The small muted label over each group in the chat's side panels.
fn section_heading(key: &str, muted: Hsla) -> Div {
    div()
        .px_2()
        .pt_3()
        .pb_1()
        .text_xs()
        .text_color(muted)
        .child(i18n::t(key))
}

/// A line of muted text where a list would be, such as "no tables yet".
fn panel_note(text: String, muted: Hsla) -> Div {
    div().px_2().py_1().text_xs().text_color(muted).child(text)
}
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
            .when(self.chat.panel_open, |row| {
                row.child(self.render_context_panel(cx))
            })
    }

    fn render_chat_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, selected, side) = (
            theme.muted_foreground,
            theme.border,
            theme.secondary,
            theme.sidebar,
        );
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
            .child(section_heading("chat.recent", muted))
            .child(
                v_flex()
                    .id("chat-history")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(history),
            )
            .child(section_heading("chat.connections", muted))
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

    /// The model and the effort in one control, as the composer shows them: the
    /// model's name, the effort's name and a bar of how hard it thinks. Its menu
    /// has a search box over the models, then the efforts in one row. Only
    /// Anthropic's models have these names and levels, so other providers get the
    /// model name alone.
    fn render_model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::core::llm::{EFFORTS, display_name, matching_models};
        let model = self.chat.config.model().to_string();
        if self.chat.config.provider != crate::core::llm::Provider::Anthropic {
            return div().child(model).into_any_element();
        }
        let (muted, accent, track) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.primary, theme.border)
        };
        let level = self.chat.config.effort();
        let level_label = match level {
            Some(level) => i18n::t(&format!("chat.effort.{level}")),
            None => i18n::t("chat.effortAutoShort"),
        };
        // Index 0 is the model's own default; the others follow `EFFORTS`.
        let selected_effort = level.map_or(0, |level| {
            EFFORTS
                .iter()
                .position(|known| *known == level)
                .map_or(0, |i| i + 1)
        });
        let bar = div().w(px(28.)).h(px(4.)).rounded_full().bg(track).child(
            div()
                .h_full()
                .rounded_full()
                .bg(accent)
                .w(px(28. * selected_effort as f32 / EFFORTS.len() as f32)),
        );
        let search = self.chat.model_search.clone();
        let query = search.read(cx).value().trim().to_string();
        let found = matching_models(&self.chat_models(), &query);
        let efforts: Vec<(&'static str, String)> =
            std::iter::once(("", i18n::t("chat.effortAutoShort")))
                .chain(
                    EFFORTS
                        .iter()
                        .map(|level| (*level, i18n::t(&format!("chat.effort.{level}")))),
                )
                .collect();
        let chosen = level.unwrap_or("");
        let focus = search.read(cx).focus_handle(cx);
        let open = self.chat.model_menu_open;
        let this = cx.entity();
        let toggle = this.clone();

        let trigger = Button::new("chat-model-effort")
            .ghost()
            .small()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(display_name(&model)),
            )
            .child(div().text_color(muted).child(level_label))
            .child(bar);

        Popover::new("chat-model-picker")
            .anchor(Anchor::BottomLeft)
            .open(open)
            .track_focus(&focus)
            .on_open_change(move |open, window, cx| {
                toggle.update(cx, |this, cx| this.set_model_menu_open(*open, window, cx));
            })
            .trigger(trigger)
            .content(move |_, _, _| {
                let rows = found.iter().enumerate().map(|(index, name)| {
                    let (this, picked) = (this.clone(), name.clone());
                    Button::new(("chat-model-row", index))
                        .ghost()
                        .small()
                        .w_full()
                        .justify_start()
                        .selected(*name == model)
                        .child(div().flex_1().child(display_name(name)))
                        .child(div().text_xs().text_color(muted).child(name.clone()))
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| {
                                this.set_chat_model(picked.clone(), window, cx)
                            });
                        })
                });
                // When the list has no match, the text can still name a model id.
                let typed = query.clone();
                let use_typed = (found.is_empty() && !query.is_empty()).then(|| {
                    let this = this.clone();
                    Button::new("chat-model-use")
                        .ghost()
                        .small()
                        .w_full()
                        .justify_start()
                        .child(
                            div()
                                .flex_1()
                                .child(i18n::tv("chat.useModel", &[("name", query.clone())])),
                        )
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| {
                                this.set_chat_model(typed.clone(), window, cx)
                            });
                        })
                });
                let chips = efforts.iter().enumerate().map(|(index, (value, label))| {
                    let (this, value) = (this.clone(), *value);
                    Button::new(("chat-effort", index))
                        .small()
                        .ghost()
                        .selected(value == chosen)
                        .child(label.clone())
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.set_chat_effort(value, window, cx));
                        })
                });
                let close = this.clone();
                v_flex()
                    .w(px(340.))
                    .gap_2()
                    // The search box takes Escape for its own use, so the popover
                    // would not close on it; this closes the menu first.
                    .capture_key_down(move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            close
                                .update(cx, |this, cx| this.set_model_menu_open(false, window, cx));
                        }
                    })
                    .child(Input::new(&search).small().cleanable(true))
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(muted)
                            .child(i18n::t("chat.model")),
                    )
                    .child(
                        v_flex()
                            .id("chat-model-list")
                            .max_h(px(240.))
                            .overflow_y_scroll()
                            .children(rows)
                            .children(use_typed),
                    )
                    .child(
                        div()
                            .px_1()
                            .text_xs()
                            .text_color(muted)
                            .child(i18n::t("chat.effort")),
                    )
                    .child(h_flex().flex_wrap().gap_1().children(chips))
            })
            .into_any_element()
    }

    /// The AI's access and whether it sees the rows of a result, in one menu. The
    /// button names the access, so the footer says what the AI may do unasked.
    fn render_access_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let access = self.chat.access;
        let share_rows = self.chat.share_rows;
        let (foreground, warning) = {
            let theme = cx.theme();
            (theme.foreground, theme.warning)
        };
        let this = cx.entity();
        Button::new("chat-access")
            .ghost()
            .small()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(match access {
                        AiAccess::Full => warning,
                        _ => foreground,
                    })
                    .child(i18n::t(access.label_key())),
            )
            .child(ui::icon(IconName::ChevronDown))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                let mut menu = menu.label(i18n::t("chat.access"));
                for choice in AiAccess::ALL {
                    let item =
                        ui::menu_item(&this, i18n::t(choice.label_key()), move |this, _, cx| {
                            this.set_access(choice, cx)
                        });
                    menu = menu.item(item.checked(choice == access));
                }
                let menu = menu.separator().item(
                    ui::menu_item(&this, i18n::t("chat.shareRows"), move |this, _, cx| {
                        let on = !this.chat.share_rows;
                        this.set_share_rows(on, cx)
                    })
                    .checked(share_rows),
                );
                // A menu line does not wrap, so the note is short and only says
                // what full access changes; Settings has the whole explanation.
                match access {
                    AiAccess::Full => menu.separator().label(i18n::t("chat.accessFullNote")),
                    _ => menu,
                }
            })
            .into_any_element()
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, background, foreground, success) = (
            theme.border,
            theme.muted_foreground,
            theme.background,
            theme.foreground,
            theme.success,
        );
        let busy = self.chat.is_busy();
        // The connection the chat talks to is the first thing the composer
        // states: its name, whether it is live, and its environment in its colour.
        let connection = self.chat_connection().and_then(|id| {
            let live = self.connected.contains(&id);
            self.profile(&id).map(|p| {
                (
                    p.config.name.clone(),
                    p.config.driver,
                    p.env_name(),
                    p.accent(),
                    live,
                )
            })
        });
        let chip = match connection {
            Some((name, driver, env, accent, live)) => h_flex()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(background)
                .child(driver_logo(driver, px(16.), cx))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(foreground)
                        .child(name),
                )
                .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(if live {
                    success
                } else {
                    muted
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(parse_hex_color(&accent)))
                        .child(env),
                )
                .into_any_element(),
            None => div()
                .text_sm()
                .text_color(muted)
                .child(i18n::t("chat.noConnection"))
                .into_any_element(),
        };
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
                            .gap_2()
                            .px_1()
                            .text_xs()
                            .text_color(muted)
                            .child(chip)
                            .child(self.render_access_picker(cx))
                            .child(div().flex_1())
                            .child(self.render_model_picker(cx))
                            .child(self.render_panel_toggle(cx))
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

    /// The button under the composer that shows or hides the context panel.
    fn render_panel_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, tip) = if self.chat.panel_open {
            (IconName::PanelRightClose, "chat.hidePanel")
        } else {
            (IconName::PanelRightOpen, "chat.showPanel")
        };
        Button::new("chat-panel-toggle")
            .ghost()
            .small()
            .icon(ui::icon(icon))
            .tooltip(i18n::t(tip))
            .selected(self.chat.panel_open)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_chat_panel(cx)))
    }

    /// The panel on the right: the connection the chat is about, its tables to
    /// ask about, and the queries the assistant has run in this conversation.
    fn render_context_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
        let profile = connection.as_deref().and_then(|id| self.profile(id));
        let live = connection
            .as_deref()
            .is_some_and(|id| self.connected.contains(id));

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
            None => panel_note(i18n::t("chat.noConnection"), muted).into_any_element(),
        };

        // Tables come from the cache the connection fills when it opens.
        let tables: Vec<String> = connection
            .as_deref()
            .filter(|_| live)
            .and_then(|id| self.schemas.get(id))
            .map(|cache| {
                cache
                    .borrow()
                    .locations
                    .iter()
                    .map(|(schema, table)| format!("{schema}.{table}"))
                    .collect()
            })
            .unwrap_or_default();
        let query = self
            .chat
            .table_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let shown: Vec<String> = tables
            .iter()
            .filter(|name| query.is_empty() || name.to_lowercase().contains(&query))
            .take(300)
            .cloned()
            .collect();
        let tables_body = if !live {
            panel_note(i18n::t("chat.connectToSeeTables"), muted).into_any_element()
        } else if tables.is_empty() {
            panel_note(i18n::t("chat.tablesEmpty"), muted).into_any_element()
        } else {
            v_flex()
                .gap_2()
                .child(Input::new(&self.chat.table_search).small().cleanable(true))
                .child(if shown.is_empty() {
                    panel_note(i18n::t("chat.noMatchingTables"), muted).into_any_element()
                } else {
                    v_flex()
                        .id("chat-panel-tables")
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .children(shown.into_iter().enumerate().map(|(index, name)| {
                            let ask = name.clone();
                            h_flex()
                                .id(("chat-table", index))
                                .flex_shrink_0()
                                .h(px(28.))
                                .px_2()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(move |row| row.bg(selected))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(mono.clone())
                                        .text_xs()
                                        .child(name),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ask_about_table(&ask, window, cx)
                                }))
                        }))
                        .into_any_element()
                })
                .into_any_element()
        };

        // Newest first; a conversation can run many queries, so only the last 20.
        let queries: Vec<&Query> = self
            .chat
            .current
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Assistant { queries, .. } => Some(queries),
                Item::User(_) => None,
            })
            .flatten()
            .rev()
            .take(20)
            .collect();
        let queries_body = if queries.is_empty() {
            panel_note(i18n::t("chat.noQueries"), muted).into_any_element()
        } else {
            v_flex()
                .id("chat-panel-queries")
                .max_h(px(260.))
                .overflow_y_scroll()
                .children(queries.into_iter().enumerate().map(|(index, query)| {
                    let (dot, label) = match query.state {
                        State::Done => (success, None),
                        State::Failed => (danger, Some("chat.failed")),
                        State::Declined => (muted, Some("chat.declined")),
                        State::Running => (muted, Some("chat.running")),
                        State::Waiting => (muted, Some("chat.waiting")),
                    };
                    let status = match label {
                        Some(key) => i18n::t(key),
                        None => i18n::tv("chat.rows", &[("count", query.row_count.to_string())]),
                    };
                    let sql = query.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                    h_flex()
                        .id(("chat-panel-query", index))
                        .flex_shrink_0()
                        .h(px(28.))
                        .px_2()
                        .gap_2()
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
                }))
                .into_any_element()
        };

        v_flex()
            .id("chat-panel")
            .w(px(244.))
            .h_full()
            .flex_shrink_0()
            .p_2()
            .bg(side)
            .border_l_1()
            .border_color(border)
            .overflow_y_scroll()
            .child(section_heading("chat.connections", muted))
            .child(connection_card)
            .child(section_heading("chat.tables", muted))
            .child(tables_body)
            .child(section_heading("chat.queriesRun", muted))
            .child(queries_body)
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
