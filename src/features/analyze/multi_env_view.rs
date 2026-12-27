//! Runs one read-only query on several connections and compares the results.
//! Each connection is opened for this run alone, inside a read-only
//! transaction, so the app's own sessions are left as they are.

use crate::app::{AppView, run_backend};
use crate::core::security::read_only::is_read_only;
use crate::core::service::{self, Backend};
use crate::core::sql::split::split_sql_statements;
use crate::features::analyze::multi_env::{EnvResult, Verdict, compare};
use crate::i18n;
use crate::ui::grid::{fields_from_reply, rows_from_reply};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::sync::Arc;

struct Target {
    id: String,
    name: String,
    environment: String,
    chosen: bool,
}

struct Line {
    name: String,
    environment: String,
    rows: usize,
    elapsed_ms: u64,
    verdict: Verdict,
    error: Option<String>,
}

pub struct MultiEnvForm {
    backend: Arc<Backend>,
    sql: String,
    /// The tab's own connection comes first: it is the baseline.
    targets: Vec<Target>,
    lines: Vec<Line>,
    running: bool,
}

impl MultiEnvForm {
    fn run(&mut self, cx: &mut Context<Self>) {
        let chosen: Vec<(String, String, String)> = self
            .targets
            .iter()
            .filter(|target| target.chosen)
            .map(|t| (t.id.clone(), t.name.clone(), t.environment.clone()))
            .collect();
        if chosen.len() < 2 || self.running {
            return;
        }
        self.running = true;
        self.lines.clear();
        cx.notify();
        let sql = self.sql.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let mut replies = Vec::new();
                for (id, name, environment) in chosen {
                    let reply = service::query_once_read_only(&backend, &id, &sql).await;
                    replies.push((name, environment, reply));
                }
                replies
            },
            |this: &mut Self, replies, cx| {
                let runs: Vec<Result<EnvResult, String>> = replies
                    .iter()
                    .map(|(_, _, reply)| {
                        if reply["ok"].as_bool() != Some(true) {
                            return Err(AppView::reply_error(reply));
                        }
                        Ok(EnvResult {
                            columns: fields_from_reply(reply)
                                .into_iter()
                                .map(|field| field.name)
                                .collect(),
                            rows: rows_from_reply(reply),
                        })
                    })
                    .collect();
                let verdicts = compare(&runs);
                this.lines = replies
                    .into_iter()
                    .zip(runs)
                    .zip(verdicts)
                    .map(|(((name, environment, reply), run), verdict)| Line {
                        name,
                        environment,
                        rows: run.as_ref().map_or(0, |r| r.rows.len()),
                        elapsed_ms: reply["elapsedMs"].as_u64().unwrap_or(0),
                        verdict,
                        error: run.err(),
                    })
                    .collect();
                this.running = false;
                cx.notify();
            },
        );
    }
}

impl Render for MultiEnvForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let enough = self.targets.iter().filter(|t| t.chosen).count() >= 2;
        let boxes: Vec<_> = self
            .targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                Checkbox::new(("env-target", index))
                    .label(format!("{} · {}", target.name, target.environment))
                    .checked(target.chosen)
                    .disabled(index == 0)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.targets[index].chosen = *checked;
                        this.lines.clear();
                        cx.notify();
                    }))
            })
            .collect();
        let lines: Vec<Div> = self
            .lines
            .iter()
            .map(|line| {
                let (key, color) = match line.verdict {
                    Verdict::Baseline => ("multiEnv.baseline", muted),
                    Verdict::Same => ("multiEnv.same", cx.theme().success),
                    Verdict::Differs => ("multiEnv.differs", cx.theme().warning),
                    Verdict::Failed => ("multiEnv.failed", cx.theme().danger),
                };
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("{} · {}", line.name, line.environment)),
                            )
                            .children(line.error.is_none().then(|| {
                                div().text_color(muted).child(i18n::tv(
                                    "multiEnv.rows",
                                    &[
                                        ("count", line.rows.to_string()),
                                        ("ms", line.elapsed_ms.to_string()),
                                    ],
                                ))
                            }))
                            .child(div().text_color(color).child(i18n::t(key))),
                    )
                    .children(
                        line.error
                            .clone()
                            .map(|error| div().text_xs().text_color(color).child(error)),
                    )
            })
            .collect();
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("multiEnv.hint")),
            )
            .child(
                v_flex()
                    .id("env-targets")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(boxes),
            )
            .child(
                v_flex()
                    .id("env-results")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(lines),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("env-run")
                        .primary()
                        .label(i18n::t(if self.running {
                            "query.running"
                        } else {
                            "multiEnv.run"
                        }))
                        .disabled(!enough || self.running)
                        .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                ),
            )
    }
}

impl AppView {
    /// Opens the comparison for the SQL of a query tab. Only a single statement
    /// that reads is accepted.
    pub fn open_multi_env(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(own) = self.tab_connection(tab_id) else {
            return;
        };
        let Some(driver) = self.profile(&own).map(|p| p.config.driver) else {
            return;
        };
        let sql = self.tab_sql(tab_id, cx);
        if !driver.is_sql()
            || split_sql_statements(driver, &sql).len() != 1
            || !is_read_only(driver, &sql)
        {
            self.set_status(i18n::t("multiEnv.readOnly"));
            cx.notify();
            return;
        }
        let mut targets: Vec<Target> = self
            .profiles
            .iter()
            .filter(|profile| profile.config.driver == driver)
            .map(|profile| Target {
                id: profile.config.id.clone(),
                name: profile.config.name.clone(),
                environment: profile
                    .env_label
                    .clone()
                    .unwrap_or_else(|| profile.env.label()),
                chosen: profile.config.id == own,
            })
            .collect();
        targets.sort_by_key(|target| target.id != own);
        let backend = self.backend.clone();
        let form = cx.new(|_| MultiEnvForm {
            backend,
            sql,
            targets,
            lines: Vec::new(),
            running: false,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("multiEnv.title"))
                .width(px(640.))
                .child(form.clone())
        });
    }
}
