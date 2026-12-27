//! Server monitor dialog: live client sessions, who blocks whom, and stopping
//! a session. Port of `ServerMonitorDialog.svelte`.

use crate::app::{AppView, run_backend};
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::features::admin::server_monitor::{
    ServerSession, activity_query, kill_command, parse_sessions,
};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(2);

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
}

impl Monitor {
    fn refresh(&mut self, cx: &mut Context<Self>) {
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

impl Render for Monitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.live.is_some();
        let sessions = std::mem::take(&mut self.sessions);
        let rows: Vec<Div> = sessions
            .iter()
            .enumerate()
            .map(|(index, session)| self.row(index, session, cx))
            .collect();
        self.sessions = sessions;
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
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
            .child(
                v_flex()
                    .id("monitor-sessions")
                    .h(px(420.))
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |list| {
                        list.child(div().child(i18n::t("monitor.empty")))
                    })
                    .children(rows),
            )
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
