//! Column statistics and Markdown export for a result set. Port of
//! `src/lib/resultStats.ts`.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnStats {
    pub total: usize,
    pub nulls: usize,
    /// Smallest, largest, sum and mean of the values that read as numbers.
    pub numeric: Option<(f64, f64, f64, f64)>,
}

fn numeric(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(number) => number.as_f64(),
        // Large integers and decimals arrive as strings.
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }?;
    number.is_finite().then_some(number)
}

pub fn column_stats(rows: &[Map<String, Value>], column: &str) -> ColumnStats {
    let mut stats = ColumnStats {
        total: rows.len(),
        ..ColumnStats::default()
    };
    let (mut count, mut min, mut max, mut sum) = (0usize, f64::MAX, f64::MIN, 0.0);
    for row in rows {
        match row.get(column) {
            None | Some(Value::Null) => stats.nulls += 1,
            Some(value) => {
                if let Some(number) = numeric(value) {
                    count += 1;
                    min = min.min(number);
                    max = max.max(number);
                    sum += number;
                }
            }
        }
    }
    if count > 0 && sum.is_finite() {
        stats.numeric = Some((min, max, sum, sum / count as f64));
    }
    stats
}

fn cell(value: Option<&Value>) -> String {
    let text = match value {
        None | Some(Value::Null) => return "NULL".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    };
    text.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .replace('|', "\\|")
}

/// A Markdown table of the first `max_rows` rows; empty without columns.
pub fn to_markdown(columns: &[String], rows: &[Map<String, Value>], max_rows: usize) -> String {
    if columns.is_empty() {
        return String::new();
    }
    let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    let header = columns
        .iter()
        .map(|name| cell(Some(&Value::String(name.clone()))))
        .collect();
    let mut lines = vec![line(header), line(vec!["---".to_string(); columns.len()])];
    lines.extend(
        rows.iter()
            .take(max_rows)
            .map(|row| line(columns.iter().map(|name| cell(row.get(name))).collect())),
    );
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(value: Value) -> Vec<Map<String, Value>> {
        serde_json::from_value(value).expect("rows")
    }

    #[test]
    fn counts_nulls_and_summarizes_numbers_including_numeric_strings() {
        let rows = rows(json!([{"n": 1}, {"n": "3"}, {"n": null}, {"n": "abc"}, {}]));
        assert_eq!(
            column_stats(&rows, "n"),
            ColumnStats {
                total: 5,
                nulls: 2,
                numeric: Some((1.0, 3.0, 4.0, 2.0)),
            }
        );
        assert_eq!(column_stats(&rows, "missing").numeric, None);
    }

    #[test]
    fn markdown_escapes_pipes_and_newlines_and_caps_rows() {
        let rows = rows(json!([{"a|b": "x|y\nz"}, {"a|b": null}]));
        assert_eq!(
            to_markdown(&["a|b".to_string()], &rows, 1),
            "| a\\|b |\n| --- |\n| x\\|y z |"
        );
        assert_eq!(to_markdown(&[], &rows, 10), "");
    }
}
