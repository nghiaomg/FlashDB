//! Grouping query results for a chart, and drawing one as SVG.
//! Port of `lib/chartBuilder.ts`, without the scatter kind: the chart
//! components here have none.

use crate::domain::format::display_text;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Most groups one chart shows; the largest are kept.
pub const GROUP_LIMIT: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKind {
    Bar,
    Line,
    Area,
    Pie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aggregation {
    Sum,
    Average,
    Count,
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Axes {
    pub x: usize,
    pub y: usize,
    pub kind: ChartKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub label: String,
    pub value: f64,
}

fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) if !text.trim().is_empty() => text.trim().parse().ok()?,
        _ => return None,
    };
    number.is_finite().then_some(number)
}

fn date_like(value: &Value) -> bool {
    let Value::String(text) = value else {
        return false;
    };
    let bytes = text.trim().as_bytes();
    bytes.len() >= 10
        && bytes[..10].iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// A starting choice: a date or label column across, a number column up.
pub fn infer_axes(columns: &[String], rows: &[Map<String, Value>]) -> Option<Axes> {
    struct Stats {
        numeric: f64,
        date: f64,
        distinct: usize,
    }
    if columns.is_empty() {
        return None;
    }
    let sample = &rows[..rows.len().min(200)];
    let stats: Vec<Stats> = columns
        .iter()
        .map(|column| {
            let present: Vec<&Value> = sample
                .iter()
                .filter_map(|row| row.get(column))
                .filter(|value| !value.is_null() && value.as_str() != Some(""))
                .collect();
            let ratio = |count: usize| count as f64 / present.len().max(1) as f64;
            Stats {
                numeric: ratio(present.iter().filter(|v| number(v).is_some()).count()),
                date: ratio(present.iter().filter(|v| date_like(v)).count()),
                distinct: present
                    .iter()
                    .map(|v| display_text(v))
                    .collect::<HashSet<_>>()
                    .len(),
            }
        })
        .collect();
    let few = (rows.len() / 2).max(12);
    let x = stats
        .iter()
        .position(|s| s.date > 0.6)
        .or_else(|| {
            stats
                .iter()
                .position(|s| s.numeric < 0.6 && s.distinct <= few)
        })
        .unwrap_or(0);
    let y = (0..columns.len())
        .find(|&i| i != x && stats[i].numeric > 0.6)
        .unwrap_or(x);
    let kind = if stats[x].date > 0.6 {
        ChartKind::Line
    } else {
        ChartKind::Bar
    };
    Some(Axes { x, y, kind })
}

/// One point per value of `x`, in the order first seen. Past [`GROUP_LIMIT`]
/// groups only the largest are kept, largest first.
pub fn aggregate(
    rows: &[Map<String, Value>],
    x: &str,
    y: &str,
    aggregation: Aggregation,
) -> Vec<Point> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (usize, Vec<f64>)> = HashMap::new();
    for row in rows {
        let label = match row.get(x) {
            None | Some(Value::Null) => String::new(),
            Some(value) => display_text(value),
        };
        let group = groups.entry(label.clone()).or_insert_with(|| {
            order.push(label);
            (0, Vec::new())
        });
        group.0 += 1;
        group.1.extend(row.get(y).and_then(number));
    }
    let mut points: Vec<Point> = order
        .into_iter()
        .map(|label| {
            let (count, values) = &groups[&label];
            let sum: f64 = values.iter().sum();
            let value = match aggregation {
                Aggregation::Count => *count as f64,
                _ if values.is_empty() => 0.0,
                Aggregation::Sum => sum,
                Aggregation::Average => sum / values.len() as f64,
                Aggregation::Min => values.iter().copied().fold(f64::MAX, f64::min),
                Aggregation::Max => values.iter().copied().fold(f64::MIN, f64::max),
            };
            Point { label, value }
        })
        .collect();
    if points.len() > GROUP_LIMIT {
        points.sort_by(|a, b| b.value.total_cmp(&a.value));
        points.truncate(GROUP_LIMIT);
    }
    points
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// A self-contained SVG of the chart, to save to a file.
pub fn to_svg(kind: ChartKind, points: &[Point], title: &str) -> String {
    const WIDTH: f64 = 640.0;
    const HEIGHT: f64 = 360.0;
    const PAD: f64 = 32.0;
    const COLOR: &str = "#4f46e5";
    let mut body = String::new();
    if kind == ChartKind::Pie {
        let total: f64 = points.iter().map(|p| p.value.max(0.0)).sum();
        let (cx, cy, r) = (WIDTH / 2.0, HEIGHT / 2.0, HEIGHT / 2.0 - PAD);
        let mut start = -std::f64::consts::FRAC_PI_2;
        for (index, point) in points.iter().enumerate() {
            if total <= 0.0 || point.value <= 0.0 {
                continue;
            }
            let share = point.value / total;
            let end = start + share * std::f64::consts::TAU;
            let opacity = 0.45 + (index % 5) as f64 * 0.1;
            let label = escape_xml(&point.label);
            if share >= 1.0 {
                body += &format!(
                    "<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{r}\" fill=\"{COLOR}\"><title>{label}</title></circle>"
                );
            } else {
                body += &format!(
                    "<path d=\"M {cx} {cy} L {:.2} {:.2} A {r} {r} 0 {} 1 {:.2} {:.2} Z\" fill=\"{COLOR}\" fill-opacity=\"{opacity:.2}\" stroke=\"#ffffff\"><title>{label} {:.1}%</title></path>",
                    cx + r * start.cos(),
                    cy + r * start.sin(),
                    u8::from(share > 0.5),
                    cx + r * end.cos(),
                    cy + r * end.sin(),
                    share * 100.0,
                );
            }
            start = end;
        }
    } else {
        let max = points.iter().map(|p| p.value).fold(0.0, f64::max);
        let min = points.iter().map(|p| p.value).fold(0.0, f64::min);
        let span = if max > min { max - min } else { 1.0 };
        let y_of = |value: f64| PAD + (max - value) / span * (HEIGHT - PAD * 2.0);
        let step = (WIDTH - PAD * 2.0) / points.len().max(1) as f64;
        let mut line = Vec::new();
        for (index, point) in points.iter().enumerate() {
            let middle = PAD + step * (index as f64 + 0.5);
            let top = y_of(point.value);
            let label = escape_xml(&point.label);
            if kind == ChartKind::Bar {
                body += &format!(
                    "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"{COLOR}\"><title>{label} {}</title></rect>",
                    middle - step * 0.4,
                    top.min(y_of(0.0)),
                    step * 0.8,
                    (y_of(0.0) - top).abs().max(1.0),
                    point.value,
                );
            }
            body += &format!(
                "<text x=\"{middle:.2}\" y=\"{}\" font-size=\"10\" text-anchor=\"middle\">{label}</text>",
                HEIGHT - 10.0
            );
            line.push(format!("{middle:.2},{top:.2}"));
        }
        if matches!(kind, ChartKind::Line | ChartKind::Area) && !line.is_empty() {
            let line = line.join(" ");
            if kind == ChartKind::Area {
                let base = y_of(0.0);
                body += &format!(
                    "<polygon points=\"{:.2},{base:.2} {line} {:.2},{base:.2}\" fill=\"{COLOR}\" fill-opacity=\"0.18\"/>",
                    PAD + step * 0.5,
                    PAD + step * (points.len() as f64 - 0.5),
                );
            }
            body += &format!(
                "<polyline points=\"{line}\" fill=\"none\" stroke=\"{COLOR}\" stroke-width=\"2\"/>"
            );
        }
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH} {HEIGHT}\" width=\"{WIDTH}\" height=\"{HEIGHT}\"><title>{}</title><rect width=\"{WIDTH}\" height=\"{HEIGHT}\" fill=\"#ffffff\"/>{body}</svg>",
        escape_xml(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(values: Value) -> Vec<Map<String, Value>> {
        values
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.as_object().unwrap().clone())
            .collect()
    }

    #[test]
    fn a_label_goes_across_and_a_number_goes_up() {
        let data = rows(json!([{"id": 1, "city": "Hue", "total": "2.5"}]));
        let columns = ["id", "city", "total"].map(String::from);
        let axes = infer_axes(&columns, &data).unwrap();
        assert_eq!((axes.x, axes.y, axes.kind), (1, 0, ChartKind::Bar));
    }

    #[test]
    fn dates_make_a_line() {
        let data = rows(json!([{"day": "2026-01-02", "n": 3}]));
        let columns = ["day", "n"].map(String::from);
        assert_eq!(infer_axes(&columns, &data).unwrap().kind, ChartKind::Line);
    }

    #[test]
    fn values_are_grouped_and_reduced() {
        let data = rows(json!([{"k": "a", "v": 1}, {"k": "b", "v": 5}, {"k": "a", "v": 3}]));
        let values = |aggregation| {
            aggregate(&data, "k", "v", aggregation)
                .iter()
                .map(|point| point.value)
                .collect::<Vec<_>>()
        };
        assert_eq!(values(Aggregation::Sum), [4.0, 5.0]);
        assert_eq!(values(Aggregation::Average), [2.0, 5.0]);
        assert_eq!(values(Aggregation::Count), [2.0, 1.0]);
        assert_eq!(values(Aggregation::Max), [3.0, 5.0]);
    }

    #[test]
    fn only_the_largest_groups_are_kept() {
        let data = rows(Value::Array(
            (0..30).map(|i| json!({"k": i, "v": i})).collect(),
        ));
        let points = aggregate(&data, "k", "v", Aggregation::Sum);
        assert_eq!(points.len(), GROUP_LIMIT);
        assert_eq!(points[0].value, 29.0);
    }

    #[test]
    fn svg_escapes_data() {
        let points = [Point {
            label: "<script>".into(),
            value: 1.0,
        }];
        for kind in [
            ChartKind::Bar,
            ChartKind::Line,
            ChartKind::Area,
            ChartKind::Pie,
        ] {
            let svg = to_svg(kind, &points, "a&b");
            assert!(!svg.contains("<script>"), "{svg}");
            assert!(svg.contains("a&amp;b"));
        }
    }
}
