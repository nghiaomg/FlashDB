//! Statistics of the current result and latency of the current query. Port of
//! `DataProfileBenchDrawer.svelte`.

use crate::app::{AppView, TabBody, run_backend};
use crate::core::security::read_only::is_read_only;
use crate::core::service::{self, Backend};
use crate::features::analyze::benchmark::{Summary, delta, summarize};
use crate::features::analyze::data_profile::{ColumnProfile, profile};
use crate::i18n;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use std::time::Instant;

const WARMUP: usize = 3;
const RUNS: usize = 10;

struct ProfileView {
    backend: Arc<Backend>,
    connection_id: String,
    sql: String,
    /// Why the query cannot be measured.
    refused: Option<&'static str>,
    rows: usize,
    columns: Vec<ColumnProfile>,
    baseline: Option<Summary>,
    latest: Option<Summary>,
    running: bool,
    error: Option<SharedString>,
}

async fn measure(backend: &Backend, id: &str, sql: &str) -> Result<Summary, String> {
    // Measuring runs the script many times over.
    if service::query_may_write(backend, id, sql).await {
        return Err(i18n::t("profile.readOnly").to_string());
    }
    let mut samples = Vec::with_capacity(RUNS);
    for run in 0..WARMUP + RUNS {
        let started = Instant::now();
        let reply = service::query_run(backend, id, sql).await;
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        if reply["ok"].as_bool() != Some(true) {
            return Err(AppView::reply_error(&reply));
        }
        if run >= WARMUP {
            samples.push(elapsed);
        }
    }
    Ok(summarize(&samples))
}

impl ProfileView {
    /// The first measurement becomes the baseline the later ones compare to.
    fn run(&mut self, cx: &mut Context<Self>) {
        self.running = true;
        self.error = None;
        let (id, sql) = (self.connection_id.clone(), self.sql.clone());
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { measure(&backend, &id, &sql).await },
            |this: &mut Self, result, cx| {
                this.running = false;
                match result {
                    Ok(summary) if this.baseline.is_none() => this.baseline = Some(summary),
                    Ok(summary) => this.latest = Some(summary),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

fn latency(label: String, summary: &Summary) -> String {
    format!(
        "{label}: p50 {:.2} ms · p95 {:.2} ms · p99 {:.2} ms · min {:.2} · max {:.2}",
        summary.p50, summary.p95, summary.p99, summary.min, summary.max
    )
}

fn describe(column: &ColumnProfile, rows: usize) -> String {
    let mut parts = vec![
        column.kind.to_string(),
        format!("null {}/{rows}", column.nulls),
        format!("{} {}", i18n::t("profile.distinct"), column.distinct),
    ];
    if let Some(n) = &column.numbers {
        parts.push(format!(
            "min {} · avg {:.3} · median {} · p95 {} · max {}",
            n.min, n.mean, n.median, n.p95, n.max
        ));
    }
    parts.join(" · ")
}

impl Render for ProfileView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let benchmark = v_flex()
            .gap_1()
            .text_xs()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("profile-bench")
                            .primary()
                            .small()
                            .loading(self.running)
                            .disabled(self.running || self.refused.is_some())
                            .label(i18n::t(if self.baseline.is_some() {
                                "profile.again"
                            } else {
                                "profile.measure"
                            }))
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                    )
                    .child(div().text_color(muted).child(i18n::tv(
                        "profile.runs",
                        &[("runs", RUNS.to_string()), ("warmup", WARMUP.to_string())],
                    ))),
            )
            .children(self.refused.map(|key| div().child(i18n::t(key))))
            .children(
                self.baseline
                    .as_ref()
                    .map(|s| div().child(latency(i18n::t("profile.baseline"), s))),
            )
            .children(
                self.latest
                    .as_ref()
                    .map(|s| div().child(latency(i18n::t("profile.latest"), s))),
            )
            .children(
                self.baseline
                    .as_ref()
                    .zip(self.latest.as_ref())
                    .map(|(a, b)| {
                        div().child(i18n::tv(
                            "profile.delta",
                            &[("percent", format!("{:+.1}", delta(a, b)))],
                        ))
                    }),
            )
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_color(cx.theme().danger).child(e)),
            );
        let columns = self.columns.iter().map(|column| {
            let top: Vec<String> = column
                .top
                .iter()
                .map(|(value, count)| {
                    let short: String = value.chars().take(30).collect();
                    format!("{short} ×{count}")
                })
                .collect();
            v_flex()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_xs()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(column.column.clone()),
                        )
                        .children(column.anomalies.iter().map(|key| {
                            div()
                                .text_color(cx.theme().warning)
                                .child(i18n::t(&format!("profile.{key}")))
                        })),
                )
                .child(div().child(describe(column, self.rows)))
                .child(div().text_color(muted).child(top.join(" · ")))
        });
        let columns: Vec<_> = columns.collect();
        v_flex()
            .gap_3()
            .child(benchmark)
            .child(div().h(px(1.)).bg(cx.theme().border))
            .when(columns.is_empty(), |view| {
                view.child(div().text_xs().child(i18n::t("profile.noResult")))
            })
            .child(
                v_flex()
                    .id("profile-columns")
                    .max_h(px(380.))
                    .overflow_y_scroll()
                    .children(columns),
            )
    }
}

impl AppView {
    /// Profiles the rows of the active query tab and measures its script.
    pub fn open_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self
            .active_tab
            .and_then(|active| self.tabs.iter().find(|tab| tab.id == active))
            .and_then(|tab| match &tab.body {
                TabBody::Query(query) => Some(query),
                _ => None,
            });
        let Some(query) = query else {
            self.set_status(i18n::t("profile.needsQuery"));
            cx.notify();
            return;
        };
        let sql = query.editor_text(cx);
        let delegate = query.grid.read(cx).delegate();
        let names: Vec<String> = delegate.fields.iter().map(|f| f.name.clone()).collect();
        let columns = profile(&names, &delegate.rows, 5);
        let rows = delegate.rows.len();
        let connection_id = query.connection_id.clone();
        let driver = self.table_driver(&connection_id);
        let refused = if !driver.is_sql() {
            Some("profile.sqlOnly")
        } else if !is_read_only(driver, &sql) {
            Some("profile.readOnly")
        } else {
            None
        };
        let backend = self.backend.clone();
        let view = cx.new(|_| ProfileView {
            backend,
            connection_id,
            sql,
            refused,
            rows,
            columns,
            baseline: None,
            latest: None,
            running: false,
            error: None,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("profile.title"))
                .width(px(760.))
                .child(view.clone())
        });
    }
}
