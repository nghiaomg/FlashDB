//! The chart of a query result, in place of its table.

use crate::app::AppView;
use crate::features::query::chart::{Aggregation, ChartKind, Point, aggregate, infer_axes, to_svg};
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::chart::{AreaChart, BarChart, LineChart, PieChart};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::{Map, Value};
use std::collections::HashSet;

/// What the chart of one tab draws.
#[derive(Clone, Copy)]
pub struct ChartChoice {
    pub kind: ChartKind,
    x: usize,
    y: usize,
    aggregation: Aggregation,
}

impl ChartChoice {
    pub fn infer(columns: &[String], rows: &[Map<String, Value>]) -> Option<Self> {
        let axes = infer_axes(columns, rows)?;
        Some(Self {
            kind: axes.kind,
            x: axes.x,
            y: axes.y,
            // A column charted against itself can only be counted.
            aggregation: if axes.x == axes.y {
                Aggregation::Count
            } else {
                Aggregation::Sum
            },
        })
    }
}

const KINDS: [(ChartKind, &str, &str); 4] = [
    (ChartKind::Bar, "chart-bar", "chart.bar"),
    (ChartKind::Line, "chart-line", "chart.line"),
    (ChartKind::Area, "chart-area", "chart.area"),
    (ChartKind::Pie, "chart-pie", "chart.pie"),
];

const AGGREGATIONS: [(Aggregation, &str); 5] = [
    (Aggregation::Sum, "chart.sum"),
    (Aggregation::Average, "chart.average"),
    (Aggregation::Count, "chart.count"),
    (Aggregation::Min, "chart.min"),
    (Aggregation::Max, "chart.max"),
];

/// The chat card a chart belongs to: conversation, reply and script.
pub type ChatCard = (String, usize, usize);

/// Which chart a pick changes.
#[derive(Clone)]
pub enum ChartTarget {
    Tab(u64),
    Chat(ChatCard),
}

impl ChartTarget {
    /// Tells the buttons of one chart from another's.
    fn element(&self) -> u64 {
        match self {
            ChartTarget::Tab(id) => *id,
            // Past every tab id.
            ChartTarget::Chat((_, item, query)) => (1 << 40) + (*item * 100 + *query) as u64,
        }
    }
}

#[derive(Clone, Copy)]
enum Pick {
    X(usize),
    Y(usize),
    Aggregate(Aggregation),
    Kind(ChartKind),
}

pub fn render_chart(
    target: ChartTarget,
    choice: ChartChoice,
    columns: &[String],
    rows: &[Map<String, Value>],
    cx: &mut Context<AppView>,
) -> Div {
    let x = columns.get(choice.x).cloned().unwrap_or_default();
    let y = columns.get(choice.y).cloned().unwrap_or_default();
    let points = aggregate(rows, &x, &y, choice.aggregation);
    let id = target.element();

    let kinds = h_flex().gap_1().children(KINDS.map(|(kind, key, label)| {
        let target = target.clone();
        Button::new((key, id))
            .ghost()
            .small()
            .selected(choice.kind == kind)
            .label(i18n::t(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pick_chart(&target, Pick::Kind(kind), cx);
            }))
    }));
    let column_picker = |key: &'static str, title: String, pick: fn(usize) -> Pick| {
        let app = cx.entity();
        let columns = columns.to_vec();
        let target = target.clone();
        Button::new((key, id))
            .outline()
            .small()
            .label(title)
            .dropdown_menu(move |mut menu, _, _| {
                for (index, column) in columns.iter().enumerate() {
                    let (app, target) = (app.clone(), target.clone());
                    menu = menu.item(PopupMenuItem::new(column.clone()).on_click(
                        move |_, _, cx| {
                            app.update(cx, |this, cx| this.pick_chart(&target, pick(index), cx));
                        },
                    ));
                }
                menu
            })
    };
    let across = column_picker("chart-x", format!("X: {x}"), Pick::X);
    let up = column_picker("chart-y", format!("Y: {y}"), Pick::Y);
    let aggregation_label = AGGREGATIONS
        .iter()
        .find(|(aggregation, _)| *aggregation == choice.aggregation)
        .map(|(_, key)| i18n::t(key))
        .unwrap_or_default();
    let app = cx.entity();
    let aggregated = target.clone();
    let aggregation = Button::new(("chart-aggregation", id))
        .outline()
        .small()
        .label(aggregation_label)
        .dropdown_menu(move |mut menu, _, _| {
            for (aggregation, key) in AGGREGATIONS {
                let target = aggregated.clone();
                menu = menu.item(ui::menu_item(&app, i18n::t(key), move |this, _, cx| {
                    this.pick_chart(&target, Pick::Aggregate(aggregation), cx);
                }));
            }
            menu
        });
    let svg = to_svg(choice.kind, &points, &format!("{y} / {x}"));
    let save = Button::new(("chart-svg", id))
        .ghost()
        .small()
        .icon(ui::icon(IconName::Download))
        .label("SVG")
        .on_click(cx.listener(move |this, _, _, cx| {
            this.save_text_file("chart.svg", svg.clone(), cx);
        }));

    let colors = [
        cx.theme().chart_1,
        cx.theme().chart_2,
        cx.theme().chart_3,
        cx.theme().chart_4,
        cx.theme().chart_5,
    ];
    let names = axis_labels(&points);
    let named = || -> Vec<(Point, SharedString)> {
        points.iter().cloned().zip(names.iter().cloned()).collect()
    };
    let label = |(_, name): &(Point, SharedString)| name.clone();
    let value = |(point, _): &(Point, SharedString)| point.value;
    let whole = |(point, _): &(Point, SharedString)| SharedString::from(point.label.clone());
    let plot = match choice.kind {
        ChartKind::Bar => BarChart::new(named())
            .band(label)
            .value(value)
            .tooltip_title(whole)
            .value_axis(true)
            .into_any_element(),
        ChartKind::Line => LineChart::new(named())
            .x(label)
            .y(value)
            .tooltip_title(whole)
            .dot()
            .y_axis(true)
            .into_any_element(),
        ChartKind::Area => AreaChart::new(named())
            .x(label)
            .y(value)
            .tooltip_title(whole)
            .y_axis(true)
            .into_any_element(),
        ChartKind::Pie => {
            // Each slice needs its place to take a colour.
            let slices: Vec<(usize, Point)> = points.into_iter().enumerate().collect();
            PieChart::new(slices)
                .value(|(_, point)| point.value.max(0.0) as f32)
                .color(move |(index, _)| colors[index % colors.len()])
                .label(|(_, point)| SharedString::from(point.label.clone()))
                .into_any_element()
        }
    };

    v_flex()
        .size_full()
        .gap_2()
        .p_3()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_lg()
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(kinds)
                .child(div().flex_1())
                .child(across)
                .child(up)
                .child(aggregation)
                .child(save),
        )
        .child(div().flex_1().min_h_0().child(plot))
}

/// The names under the plot, cut in the middle where they would run into each
/// other. They stay distinct, since the plot places its marks by them.
fn axis_labels(points: &[Point]) -> Vec<SharedString> {
    // About this many characters fit across the narrowest plot.
    let room = (96 / points.len().max(1)).max(7);
    let mut seen = HashSet::new();
    points
        .iter()
        .map(|point| {
            let letters: Vec<char> = point.label.chars().collect();
            let mut short = if letters.len() > room {
                let tail = (room - 1) / 2;
                let head = room - 1 - tail;
                let head: String = letters[..head].iter().collect();
                let tail: String = letters[letters.len() - tail..].iter().collect();
                format!("{head}…{tail}")
            } else {
                point.label.clone()
            };
            // A space of no width tells twins apart without showing.
            while !seen.insert(short.clone()) {
                short.push('\u{200b}');
            }
            short.into()
        })
        .collect()
}

impl AppView {
    /// Shows or hides the chart of a query tab.
    pub(crate) fn toggle_chart(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(query) = self.query_tab_mut(tab_id) else {
            return;
        };
        if query.chart.take().is_none() {
            let delegate = query.grid.read(cx).delegate();
            let columns: Vec<String> = delegate.fields.iter().map(|f| f.name.clone()).collect();
            query.chart = ChartChoice::infer(&columns, &delegate.rows);
        }
        cx.notify();
    }

    fn pick_chart(&mut self, target: &ChartTarget, pick: Pick, cx: &mut Context<Self>) {
        let chart = match target {
            ChartTarget::Tab(tab_id) => self
                .query_tab_mut(*tab_id)
                .and_then(|query| query.chart.as_mut()),
            ChartTarget::Chat(card) => self.chat.charts.get_mut(card),
        };
        if let Some(chart) = chart {
            match pick {
                Pick::X(x) => chart.x = x,
                Pick::Y(y) => chart.y = y,
                Pick::Aggregate(aggregation) => chart.aggregation = aggregation,
                Pick::Kind(kind) => chart.kind = kind,
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` would come with it.
    use super::{Point, axis_labels};

    #[test]
    fn long_names_are_cut_and_stay_apart() {
        let points: Vec<Point> = ["khách_hàng_0001@example.com", "khách_hàng_0002@example.com"]
            .into_iter()
            .chain(std::iter::repeat_n("ngắn", 6))
            .map(|label| Point {
                label: label.to_string(),
                value: 1.0,
            })
            .collect();
        let names = axis_labels(&points);
        assert_eq!(names[0].as_ref(), "khách_…e.com");
        assert_eq!(names[1].as_ref(), "khách_…e.com\u{200b}");
        assert_eq!(names[2].as_ref(), "ngắn");
    }
}
