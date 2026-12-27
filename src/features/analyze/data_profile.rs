//! Per-column statistics and anomaly flags for a result set. Port of
//! `src/lib/dataProfiler.ts`.

use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Numbers {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
    pub p95: f64,
    pub stddev: f64,
    /// Values further than 1.5 interquartile ranges from the middle half.
    pub outliers: usize,
}

#[derive(Debug, Clone, Default)]
pub struct ColumnProfile {
    pub column: String,
    /// `number`, `text`, `boolean`, `date`, `json`, `null` or `mixed`.
    pub kind: &'static str,
    pub nulls: usize,
    pub distinct: usize,
    pub numbers: Option<Numbers>,
    /// The most frequent values with their counts.
    pub top: Vec<(String, usize)>,
    /// Message keys under `profile.`.
    pub anomalies: Vec<&'static str>,
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 10
        && bytes[..10].iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
        && bytes
            .get(10)
            .is_none_or(|b| matches!(b, b' ' | b'T' | b't'))
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        // Exact numerics and big integers arrive as text.
        Value::String(text) => text.trim().parse().ok().filter(|n: &f64| n.is_finite()),
        _ => None,
    }
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::Object(_) | Value::Array(_) => "json",
        Value::String(_) if number(value).is_some() => "number",
        Value::String(text) if is_date(text.trim()) => "date",
        Value::String(_) => "text",
    }
}

/// The nearest-rank percentile of sorted values.
pub fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    let rank = (fraction * sorted.len() as f64).ceil() as usize;
    sorted
        .get(rank.saturating_sub(1).min(sorted.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.)
}

fn statistics(values: &[f64]) -> Option<Numbers> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let count = values.len() as f64;
    let mean = values.iter().sum::<f64>() / count;
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / count;
    let (low, high) = (percentile(&sorted, 0.25), percentile(&sorted, 0.75));
    let fence = 1.5 * (high - low);
    Some(Numbers {
        min: sorted[0],
        max: sorted[sorted.len() - 1],
        mean,
        median: percentile(&sorted, 0.5),
        p95: percentile(&sorted, 0.95),
        stddev: variance.sqrt(),
        outliers: values
            .iter()
            .filter(|v| **v < low - fence || **v > high + fence)
            .count(),
    })
}

pub fn profile(columns: &[String], rows: &[Map<String, Value>], top: usize) -> Vec<ColumnProfile> {
    columns
        .iter()
        .map(|column| {
            let present: Vec<&Value> = rows
                .iter()
                .filter_map(|row| row.get(column))
                .filter(|value| !value.is_null())
                .collect();
            let kinds: BTreeSet<&str> = present.iter().map(|value| kind_of(value)).collect();
            let kind = match kinds.len() {
                0 => "null",
                1 => kinds.first().copied().unwrap_or("null"),
                _ => "mixed",
            };
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for value in &present {
                let key = match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                *counts.entry(key).or_default() += 1;
            }
            let distinct = counts.len();
            let mut frequent: Vec<(String, usize)> = counts.into_iter().collect();
            frequent.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            frequent.truncate(top);
            let numbers = if kind == "number" || kind == "mixed" {
                let values: Vec<f64> = present.iter().filter_map(|v| number(v)).collect();
                statistics(&values)
            } else {
                None
            };
            let nulls = rows.len() - present.len();
            let mut anomalies = Vec::new();
            if !rows.is_empty() {
                if nulls * 2 >= rows.len() {
                    anomalies.push("highNull");
                }
                if distinct <= 1 {
                    anomalies.push("constant");
                }
            }
            if numbers.as_ref().is_some_and(|n| n.outliers > 0) {
                anomalies.push("outliers");
            }
            if kind == "mixed" {
                anomalies.push("mixed");
            }
            ColumnProfile {
                column: column.clone(),
                kind,
                nulls,
                distinct,
                numbers,
                top: frequent,
                anomalies,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flags_outliers_nulls_and_mixed_values() {
        let rows: Vec<Map<String, Value>> = serde_json::from_value(json!([
            {"n": "1.5", "e": null, "m": 1},
            {"n": 2, "e": null, "m": "x"},
            {"n": 2, "e": "2026-01-02", "m": 1},
            {"n": 2, "e": null, "m": 1},
            {"n": 900, "e": null, "m": 1}
        ]))
        .unwrap();
        let columns = ["n".to_string(), "e".to_string(), "m".to_string()];
        let found = profile(&columns, &rows, 1);
        assert_eq!((found[0].kind, found[0].distinct), ("number", 3));
        assert_eq!(found[0].numbers.as_ref().unwrap().median, 2.);
        assert_eq!(found[0].anomalies, ["outliers"]);
        assert_eq!(found[0].top, [("2".to_string(), 3)]);
        assert_eq!((found[1].kind, found[1].nulls), ("date", 4));
        assert_eq!(found[1].anomalies, ["highNull", "constant"]);
        assert_eq!(found[2].kind, "mixed");
    }
}
