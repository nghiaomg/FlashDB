//! CSV and JSON export of result rows. Port of the former `src/lib/exporters.ts`.
//! Native save dialogs and file writes live in the UI layer.

use crate::domain::format::{neutral_row, neutral_value};
use serde_json::{Map, Value};

fn csv_escape(value: &Value) -> String {
    let text = match value {
        Value::Null => return String::new(),
        Value::Object(_) | Value::Array(_) => value.to_string(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
    };
    if text.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// CSV text for a result set. When there are no rows, the header comes from
/// the field list (or is empty when there are no fields either).
pub fn rows_to_csv(rows: &[Map<String, Value>], fields: &[String]) -> String {
    if rows.is_empty() && fields.is_empty() {
        return String::new();
    }
    let columns: Vec<String> = if !fields.is_empty() {
        fields.to_vec()
    } else {
        rows.first()
            .map(|row| row.keys().cloned().collect())
            .unwrap_or_default()
    };
    let header = columns
        .iter()
        .map(|name| csv_escape(&Value::String(name.clone())))
        .collect::<Vec<_>>()
        .join(",");
    let body = rows
        .iter()
        .map(|row| {
            columns
                .iter()
                .map(|column| csv_escape(&neutral_value(row.get(column).unwrap_or(&Value::Null))))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    if body.is_empty() {
        header
    } else {
        format!("{header}\r\n{body}")
    }
}

/// Pretty-printed JSON array of the rows, with intervals in ISO-8601 form.
pub fn rows_to_json(rows: &[Map<String, Value>]) -> String {
    let neutral: Vec<Value> = rows
        .iter()
        .map(|row| Value::Object(neutral_row(row)))
        .collect();
    serde_json::to_string_pretty(&neutral).unwrap_or_else(|_| "[]".to_string())
}
