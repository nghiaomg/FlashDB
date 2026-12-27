//! EXPLAIN result: the plan as an indented tree with each node's own cost and
//! time, plus index suggestions. Port of `PlanTreeNode.svelte`.

use crate::app::AppView;
use crate::features::query::plan_analyzer::{PlanNode, Severity, analyze};
use crate::i18n;
use crate::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

const BAR_WIDTH: f32 = 120.;

fn severity_color(severity: Severity, cx: &App) -> Hsla {
    match severity {
        Severity::Normal => cx.theme().primary,
        Severity::Warn => cx.theme().warning,
        Severity::Critical => cx.theme().danger,
    }
}

fn metric(label: String, value: String, cx: &App) -> Div {
    h_flex()
        .gap_1()
        .child(div().text_color(cx.theme().muted_foreground).child(label))
        .child(value)
}

fn render_node(node: &PlanNode, cx: &mut Context<AppView>) -> Div {
    let color = severity_color(node.severity, cx);
    let title = if node.relation.is_empty() {
        node.node_type.clone()
    } else {
        format!(
            "{} {}",
            node.node_type,
            i18n::tv("plan.onRelation", &[("relation", node.relation.clone())])
        )
    };
    let rows = match node.actual_rows {
        Some(actual) => format!("{:.0} / {actual:.0}", node.plan_rows),
        None => format!("{:.0}", node.plan_rows),
    };
    let bar = div()
        .w(px(BAR_WIDTH))
        .h(px(4.))
        .bg(cx.theme().border)
        .child(
            div()
                .h_full()
                .w(px(BAR_WIDTH * node.cost_share as f32 / 100.))
                .bg(color),
        );
    v_flex()
        .ml(px(node.depth as f32 * 18.))
        .pl_2()
        .border_l_2()
        .border_color(color)
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .when(node.row_skew >= 3., |row| {
                    row.child(
                        div()
                            .text_color(color)
                            .child(format!("{:.1}×", node.row_skew)),
                    )
                })
                .when(node.bottleneck, |row| {
                    row.child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(i18n::t("plan.bottleneck")),
                    )
                }),
        )
        .child(
            h_flex()
                .gap_3()
                .flex_wrap()
                .items_center()
                .text_xs()
                .child(metric(
                    i18n::t("plan.selfCost"),
                    format!("{:.2} ({:.1}%)", node.self_cost, node.cost_share),
                    cx,
                ))
                .child(bar)
                .child(metric(
                    i18n::t("plan.totalCost"),
                    format!("{:.2}", node.total_cost),
                    cx,
                ))
                .child(metric(i18n::t("plan.planRows"), rows, cx))
                .when(node.self_time_ms > 0., |row| {
                    row.child(div().child(format!(
                        "{:.1} ms ({:.1}%)",
                        node.self_time_ms, node.time_share
                    )))
                }),
        )
        .when(!node.filter.is_empty(), |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(node.filter.clone()),
            )
        })
}

pub fn render_plan(plan: &Value, cx: &mut Context<AppView>) -> impl IntoElement {
    let analysis = analyze(plan);
    // Engines without a JSON plan answer with text: show it as it is.
    let fallback = analysis.nodes.is_empty().then(|| match plan {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    });
    let nodes: Vec<Div> = analysis
        .nodes
        .iter()
        .map(|node| render_node(node, cx))
        .collect();
    let indexes: Vec<Div> = analysis
        .indexes
        .into_iter()
        .enumerate()
        .map(|(index, statement)| {
            let copy = statement.clone();
            h_flex()
                .gap_2()
                .items_center()
                .child(div().child(statement))
                .child(
                    Button::new(("plan-index", index))
                        .ghost()
                        .xsmall()
                        .label(i18n::t("query.copyToClipboard"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        }),
                )
        })
        .collect();
    v_flex()
        .id("plan-scroll")
        .size_full()
        .overflow_y_scroll()
        .gap_2()
        .p_2()
        .font_family(ui::MONO)
        .children(nodes)
        .children(fallback.map(|text| div().child(text)))
        .children(indexes)
}
