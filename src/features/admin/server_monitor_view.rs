//! Server monitor dialog: live client sessions, who blocks whom, and stopping
//! a session. Port of `ServerMonitorDialog.svelte`.

use crate::app::{AppView, run_backend};
use crate::core::engine::redis_server::ServerOverview;
use crate::core::format::{duration_text, format_relative_time, size_text, span_text};
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::features::admin::server_monitor::{
    ServerSession, activity_query, kill_command, parse_sessions,
};
use crate::i18n;
use crate::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(2);

/// The views of the monitor: the client sessions that any server has, and the
/// figures of a Redis server, which only Redis has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MonitorTab {
    #[default]
    Sessions,
    Server,
}

struct Monitor {
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    sessions: Vec<ServerSession>,
    error: Option<SharedString>,
    loading: bool,
    /// The session whose stop buttons are showing.
    pending: Option<String>,
    /// Refreshes every [`REFRESH`] while set.
    live: Option<Task<()>>,
    /// The view showing.
    tab: MonitorTab,
    /// The Redis figures read last. Only a Redis server has them.
    overview: Option<ServerOverview>,
}

impl Monitor {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.tab == MonitorTab::Server && self.driver == Driver::Redis {
            return self.refresh_server(cx);
        }
        let Some(sql) = activity_query(self.driver) else {
            return;
        };
        if self.loading {
            return;
        }
        self.loading = true;
        let id = self.connection_id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_run(&backend, &id, sql).await },
            |this, reply, cx| {
                this.loading = false;
                if reply["ok"].as_bool() == Some(true) {
                    let rows: Vec<Map<String, Value>> = reply["rows"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|row| row.as_object().cloned())
                        .collect();
                    this.sessions = parse_sessions(this.driver, &rows);
                    this.error = None;
                } else {
                    this.error = Some(AppView::reply_error(&reply).into());
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Reads the Redis figures, unless a read is already running.
    fn refresh_server(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let id = self.connection_id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::redis_overview(&backend, &id).await },
            |this, reply, cx| {
                this.loading = false;
                if reply["ok"].as_bool() == Some(true) {
                    this.overview = serde_json::from_value(reply["overview"].clone()).ok();
                    this.error = None;
                } else {
                    this.error = Some(AppView::reply_error(&reply).into());
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn select_tab(&mut self, tab: MonitorTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.pending = None;
            self.refresh(cx);
        }
        cx.notify();
    }

    fn tab_button(&self, tab: MonitorTab, cx: &mut Context<Self>) -> Button {
        let active = self.tab == tab;
        let label = match tab {
            MonitorTab::Sessions => i18n::t("monitor.tabSessions"),
            MonitorTab::Server => i18n::t("monitor.tabServer"),
        };
        Button::new(("monitor-tab", tab as usize))
            .small()
            .map(|button| {
                if active {
                    button.primary()
                } else {
                    button.ghost()
                }
            })
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| this.select_tab(tab, cx)))
    }

    /// The client sessions list, with the kill buttons.
    fn session_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<Div> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(index, session)| self.row(index, session, cx))
            .collect();
        v_flex()
            .id("monitor-sessions")
            .h(px(420.))
            .overflow_y_scroll()
            .when(rows.is_empty(), |list| {
                list.child(div().child(i18n::t("monitor.empty")))
            })
            .children(rows)
    }

    fn server_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.overview.as_ref() {
            Some(overview) => server_overview_panel(overview, cx).into_any_element(),
            None => div()
                .h(px(420.))
                .child(i18n::t("monitor.server.loading"))
                .into_any_element(),
        }
    }

    fn toggle_live(&mut self, cx: &mut Context<Self>) {
        if self.live.take().is_none() {
            self.refresh(cx);
            // Dropping the task, with the dialog or this button, ends the loop.
            self.live = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(REFRESH).await;
                    if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn stop(&mut self, id: String, terminate: bool, cx: &mut Context<Self>) {
        let Some(command) = kill_command(self.driver, &id, terminate) else {
            return;
        };
        self.pending = None;
        let connection = self.connection_id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_run(&backend, &connection, &command).await },
            |this, reply, cx| {
                if reply["ok"].as_bool() == Some(true) {
                    this.refresh(cx);
                } else {
                    this.error = Some(AppView::reply_error(&reply).into());
                }
                cx.notify();
            },
        );
    }

    fn row(&self, index: usize, session: &ServerSession, cx: &mut Context<Self>) -> Div {
        let id = session.id.clone();
        let blocked = !session.blocked_by.is_empty();
        let confirming = self.pending.as_deref() == Some(id.as_str());
        let time = session
            .seconds
            .map(|seconds| format!("{seconds} s"))
            .unwrap_or_default();
        let actions = if confirming {
            let cancel_id = id.clone();
            let kill_id = id.clone();
            h_flex()
                .gap_1()
                // Redis has no way to stop a command and keep the client.
                .when(self.driver != Driver::Redis, |row| {
                    row.child(
                        Button::new(("monitor-cancel", index))
                            .outline()
                            .xsmall()
                            .label(i18n::t("monitor.cancelQuery"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.stop(cancel_id.clone(), false, cx)
                            })),
                    )
                })
                .child(
                    Button::new(("monitor-kill", index))
                        .danger()
                        .xsmall()
                        .label(i18n::t("monitor.kill"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.stop(kill_id.clone(), true, cx)),
                        ),
                )
        } else {
            h_flex().child(
                Button::new(("monitor-stop", index))
                    .ghost()
                    .xsmall()
                    .label(i18n::t("monitor.stop"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pending = Some(id.clone());
                        cx.notify();
                    })),
            )
        };
        h_flex()
            .gap_2()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(div().w(px(60.)).child(session.id.clone()))
            .child(
                div()
                    .w(px(90.))
                    .overflow_hidden()
                    .child(session.user.clone()),
            )
            .child(
                div()
                    .w(px(90.))
                    .overflow_hidden()
                    .child(session.database.clone()),
            )
            .child(
                div()
                    .w(px(70.))
                    .overflow_hidden()
                    .child(session.state.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(session.command.clone()),
            )
            .child(div().w(px(56.)).child(time))
            .when(blocked, |row| {
                row.child(div().text_color(cx.theme().danger).child(i18n::tv(
                    "monitor.blockedBy",
                    &[("ids", session.blocked_by.join(", "))],
                )))
            })
            .child(actions)
    }
}

/// One figure of the Redis overview: a label, its value, and a line of detail.
fn tile(cx: &App, label: String, value: String, detail: String, value_color: Hsla) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.35))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(value_color)
                .child(value),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail),
        )
}

/// A titled panel of the Redis overview.
fn card(cx: &App, title: String, body: Div) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(body)
}

/// The Redis figures: four tiles, then the databases and the channels, then the
/// slow log. Every figure is read; nothing here sends a command that changes the server.
fn server_overview_panel(overview: &ServerOverview, cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let foreground = cx.theme().foreground;
    let border = cx.theme().border;
    let limit = if overview.max_memory == 0 {
        i18n::t("monitor.server.noLimit")
    } else {
        size_text(overview.max_memory)
    };
    // Memory near its limit is the one figure here that is a warning on its own.
    let near_limit =
        overview.max_memory > 0 && overview.used_memory * 100 >= overview.max_memory * 85;
    let memory_color = if near_limit {
        cx.theme().warning
    } else {
        foreground
    };
    let (hit_value, hit_detail) = match overview.hit_rate() {
        Some(rate) => (
            format!("{:.1}%", rate * 100.0),
            i18n::tv(
                "monitor.server.hitRateSub",
                &[
                    ("hits", overview.keyspace_hits.to_string()),
                    ("misses", overview.keyspace_misses.to_string()),
                ],
            ),
        ),
        None => ("—".to_string(), i18n::t("monitor.server.noLookups")),
    };
    let tiles = h_flex()
        .gap_2()
        .child(tile(
            cx,
            i18n::t("monitor.server.clients"),
            overview.connected_clients.to_string(),
            i18n::tv(
                "monitor.server.clientsSub",
                &[("blocked", overview.blocked_clients.to_string())],
            ),
            foreground,
        ))
        .child(tile(
            cx,
            i18n::t("monitor.server.memory"),
            size_text(overview.used_memory),
            i18n::tv(
                "monitor.server.memorySub",
                &[
                    ("peak", size_text(overview.used_memory_peak)),
                    ("limit", limit),
                ],
            ),
            memory_color,
        ))
        .child(tile(
            cx,
            i18n::t("monitor.server.throughput"),
            overview.ops_per_sec.to_string(),
            i18n::tv(
                "monitor.server.throughputSub",
                &[("total", overview.total_commands.to_string())],
            ),
            foreground,
        ))
        .child(tile(
            cx,
            i18n::t("monitor.server.hitRate"),
            hit_value,
            hit_detail,
            foreground,
        ));

    let database_rows: Vec<Div> = overview
        .databases
        .iter()
        .map(|db| {
            // A database with no expiry has no average TTL to show.
            let ttl = if db.avg_ttl_ms == 0 {
                "—".to_string()
            } else {
                span_text(db.avg_ttl_ms / 1000)
            };
            h_flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .child(
                    div()
                        .w(px(56.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(db.name.clone()),
                )
                .child(div().flex_1().min_w_0().text_color(muted).child(i18n::tv(
                    "monitor.server.dbLine",
                    &[
                        ("keys", db.keys.to_string()),
                        ("expires", db.expires.to_string()),
                        ("ttl", ttl),
                    ],
                )))
        })
        .collect();
    let databases = v_flex()
        .gap_1()
        .when(database_rows.is_empty(), |list| {
            list.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("monitor.server.noKeys")),
            )
        })
        .children(database_rows);

    let channel_rows: Vec<Div> = overview
        .channels
        .iter()
        .map(|channel| {
            h_flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(ui::MONO)
                        .child(channel.name.clone()),
                )
                .child(div().text_color(muted).child(i18n::tv(
                    "monitor.server.listeners",
                    &[("count", channel.subscribers.to_string())],
                )))
        })
        .collect();
    let channels = v_flex()
        .gap_1()
        .child(div().text_xs().text_color(muted).child(i18n::tv(
            "monitor.server.channelsSub",
            &[("total", overview.channel_total.to_string())],
        )))
        .when(channel_rows.is_empty(), |list| {
            list.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("monitor.server.noChannels")),
            )
        })
        .children(channel_rows);

    let slow_rows: Vec<Div> = overview
        .slowlog
        .iter()
        .map(|entry| {
            h_flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .child(
                    div()
                        .w(px(110.))
                        .text_color(muted)
                        .child(format_relative_time(entry.time_secs * 1000)),
                )
                .child(
                    div()
                        .w(px(72.))
                        .font_family(ui::MONO)
                        .child(duration_text(entry.duration_us)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(ui::MONO)
                        .child(entry.command.clone()),
                )
        })
        .collect();
    let slowlog = v_flex()
        .gap_1()
        .when(slow_rows.is_empty(), |list| {
            list.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("monitor.server.noSlowlog")),
            )
        })
        .children(slow_rows);

    v_flex()
        .id("monitor-server")
        .h(px(420.))
        .overflow_y_scroll()
        .gap_3()
        .child(div().text_xs().text_color(muted).child(i18n::tv(
            "monitor.server.header",
            &[
                ("version", overview.version.clone()),
                ("mode", overview.mode.clone()),
                ("role", overview.role.clone()),
                ("uptime", span_text(overview.uptime_secs)),
            ],
        )))
        .child(tiles)
        .child(
            h_flex()
                .gap_2()
                .items_start()
                .child(card(cx, i18n::t("monitor.server.databases"), databases))
                .child(card(cx, i18n::t("monitor.server.channels"), channels)),
        )
        .child(card(cx, i18n::t("monitor.server.slowlog"), slowlog))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(i18n::t("monitor.server.readOnly")),
        )
}

impl Render for Monitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.live.is_some();
        let redis = self.driver == Driver::Redis;
        let body: AnyElement = if redis && self.tab == MonitorTab::Server {
            self.server_panel(cx)
        } else {
            self.session_panel(cx).into_any_element()
        };
        let mut bar = h_flex().gap_2();
        if redis {
            bar = bar
                .child(self.tab_button(MonitorTab::Sessions, cx))
                .child(self.tab_button(MonitorTab::Server, cx));
        }
        v_flex()
            .gap_2()
            .child(
                bar.child(
                    Button::new("monitor-live")
                        .small()
                        .map(|button| {
                            if live {
                                button.primary()
                            } else {
                                button.outline()
                            }
                        })
                        .label(i18n::t("monitor.live"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_live(cx))),
                )
                .child(
                    Button::new("monitor-refresh")
                        .outline()
                        .small()
                        .loading(self.loading && !live)
                        .label(i18n::t("monitor.refresh"))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_color(cx.theme().danger).child(error)),
            )
            .child(body)
    }
}

impl AppView {
    /// Opens the monitor for the active connection.
    pub fn open_server_monitor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection_id) = self.active_connection.clone() else {
            self.set_status(i18n::t("messages.noActiveConnection"));
            cx.notify();
            return;
        };
        let driver = self.table_driver(&connection_id);
        if activity_query(driver).is_none() {
            self.set_status(i18n::t("monitor.unsupported"));
            cx.notify();
            return;
        }
        let backend = self.backend.clone();
        let monitor = cx.new(|cx| {
            let mut monitor = Monitor {
                backend,
                connection_id,
                driver,
                sessions: Vec::new(),
                error: None,
                loading: false,
                pending: None,
                live: None,
                tab: MonitorTab::default(),
                overview: None,
            };
            monitor.refresh(cx);
            monitor
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("monitor.title"))
                .width(px(920.))
                .child(monitor.clone())
        });
    }
}
