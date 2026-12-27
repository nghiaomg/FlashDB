//! CSV, JSON and XLSX export of result rows. Port of the former `src/lib/exporters.ts`.
//! Native save dialogs and file writes live in the UI layer.

use crate::core::format::{neutral_row, neutral_value};
use serde_json::{Map, Value};
use std::borrow::Cow;

/// Spreadsheets run a cell that starts so as a formula; a plain number is safe.
fn is_formula(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r']) && text.parse::<f64>().is_err()
}

/// `text` behind a `'`, which makes a spreadsheet show it rather than run it.
/// Text that already looks so gets one more, so that importing gives it back.
pub fn guard_formula(text: &str) -> Cow<'_, str> {
    if is_formula(text.trim_start_matches('\'')) {
        Cow::Owned(format!("'{text}"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Takes back what [`guard_formula`] put in front.
pub fn unguard_formula(text: &str) -> &str {
    match text.strip_prefix('\'') {
        Some(rest) if is_formula(rest.trim_start_matches('\'')) => rest,
        _ => text,
    }
}

fn csv_escape(value: &Value) -> String {
    let text = match value {
        Value::Null => return String::new(),
        Value::Object(_) | Value::Array(_) => value.to_string(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
    };
    let text = guard_formula(&text);
    if text.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into_owned()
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

/// Integers beyond this lose digits as spreadsheet numbers.
const MAX_EXACT: i64 = 1 << 53;

/// A one-sheet workbook with a bold header line. Numbers stay numbers, except
/// integers too large for Excel to hold exactly; those are written as text.
pub fn rows_to_xlsx(rows: &[Map<String, Value>], fields: &[String]) -> Result<Vec<u8>, String> {
    use rust_xlsxwriter::{Format, Workbook};
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let bold = Format::new().set_bold();
    let failed = |error: rust_xlsxwriter::XlsxError| error.to_string();
    for (col, name) in fields.iter().enumerate() {
        sheet
            .write_string_with_format(0, col as u16, name, &bold)
            .map_err(failed)?;
    }
    for (index, row) in rows.iter().enumerate() {
        let line = index as u32 + 1;
        for (col, name) in fields.iter().enumerate() {
            let col = col as u16;
            match neutral_value(row.get(name).unwrap_or(&Value::Null)) {
                Value::Null => continue,
                Value::Bool(flag) => sheet.write_boolean(line, col, flag),
                Value::Number(number) => {
                    let exact = match number.as_i64() {
                        Some(int) => (-MAX_EXACT..=MAX_EXACT).contains(&int),
                        None => !number.is_u64(),
                    };
                    match number.as_f64().filter(|_| exact) {
                        Some(float) => sheet.write_number(line, col, float),
                        None => sheet.write_string(line, col, number.to_string()),
                    }
                }
                Value::String(text) => sheet.write_string(line, col, text),
                other => sheet.write_string(line, col, other.to_string()),
            }
            .map_err(failed)?;
        }
    }
    workbook.save_to_buffer().map_err(failed)
}

#[cfg(test)]
mod xlsx_tests {
    use super::rows_to_xlsx;
    use crate::features::transfer::import_formats::read_table;
    use serde_json::json;

    #[test]
    fn a_written_workbook_reads_back_without_losing_digits() {
        let rows = vec![
            serde_json::from_value(json!({
                "id": 9_007_199_254_740_993_i64, "n": 1.5, "name": "Ân", "ok": true, "gone": null
            }))
            .unwrap(),
        ];
        let fields: Vec<String> = ["id", "n", "name", "ok", "gone"]
            .map(str::to_string)
            .to_vec();
        let bytes = rows_to_xlsx(&rows, &fields).unwrap();
        let data = read_table("out.xlsx", &bytes).unwrap();
        assert_eq!(data.headers, fields);
        assert_eq!(data.rows, [["9007199254740993", "1.5", "Ân", "true", ""]]);
    }
}

#[cfg(test)]
mod csv_tests {
    use super::rows_to_csv;
    use crate::features::transfer::import_formats::parse_delimited;
    use serde_json::{Map, Value};

    #[test]
    fn cells_cannot_run_as_formulas_and_import_unchanged() {
        let cells = ["=1+1", "@cmd", "-2+3", "'=quoted", "-5", "+1.5e3", "'plain"];
        let rows: Vec<Map<String, Value>> = cells
            .iter()
            .map(|cell| Map::from_iter([("v".to_string(), Value::String(cell.to_string()))]))
            .collect();
        let csv = rows_to_csv(&rows, &["v".to_string()]);
        assert_eq!(
            csv,
            "v\r\n'=1+1\r\n'@cmd\r\n'-2+3\r\n''=quoted\r\n-5\r\n+1.5e3\r\n'plain"
        );
        let back = parse_delimited(&csv, ',');
        let back: Vec<&str> = back.rows.iter().map(|row| row[0].as_str()).collect();
        assert_eq!(back, cells);
    }
}
