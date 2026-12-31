//! Reads an import file into a header line and rows of text: CSV, TSV,
//! semicolon-separated, a JSON array of objects, or the first sheet of an
//! `.xlsx` workbook. Port of `dataImport.ts` and the reading half of
//! `xlsxBridge.ts`.

use crate::core::export::unguard_formula;
use calamine::{Data, Reader, Xlsx};
use serde_json::Value;
use std::io::Cursor;

/// The header line and the data rows of a file. An empty cell is `NULL`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CsvData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Parses delimited text, chosen by the file name and the first line.
/// Largest file the importer reads. A spreadsheet of this size is already
/// far more rows than a grid can show, and reading more would exhaust memory.
pub const LARGEST_IMPORT: usize = 100 * 1024 * 1024;

pub fn read_table(file_name: &str, bytes: &[u8]) -> Result<CsvData, String> {
    if bytes.len() > LARGEST_IMPORT {
        return Err("the file is larger than 100 MB and cannot be imported".to_string());
    }
    let extension = file_name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "xlsx" {
        return read_xlsx(bytes);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the file is not UTF-8 text".to_string())?;
    // Spreadsheets like to write a byte-order mark.
    let text = text.trim_start_matches('\u{feff}');
    match extension.as_str() {
        "json" => read_json(text),
        "tsv" => Ok(parse_delimited(text, '\t')),
        "csv" | "txt" => {
            let first = text.lines().next().unwrap_or_default();
            let delimiter = if first.contains('\t') {
                '\t'
            } else if first.contains(';') && !first.contains(',') {
                ';'
            } else {
                ','
            };
            Ok(parse_delimited(text, delimiter))
        }
        _ => Err("supported files: .csv, .tsv, .txt, .json, .xlsx".to_string()),
    }
}

/// Splits delimited text. Blank lines are skipped and cells are trimmed. A
/// quoted cell may hold the delimiter, line breaks and `""` for a quote.
pub fn parse_delimited(text: &str, delimiter: char) -> CsvData {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut chars = text.chars().peekable();
    let mut end_record = |record: &mut Vec<String>, was_quoted: bool| {
        let record = std::mem::take(record);
        if was_quoted || record.len() > 1 || record.iter().any(|cell| !cell.is_empty()) {
            records.push(record);
        }
    };
    let mut record_quoted = false;
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.next_if_eq(&'"').is_some() => cell.push('"'),
                '"' => quoted = false,
                _ => cell.push(ch),
            }
        } else if ch == '"' && cell.trim().is_empty() {
            cell.clear();
            quoted = true;
            was_quoted = true;
            record_quoted = true;
        } else if ch == delimiter || ch == '\n' {
            // Spaces around a quoted value are padding; inside it they are data.
            let done = std::mem::take(&mut cell);
            record.push(if was_quoted {
                done.trim_end_matches([' ', '\r']).to_string()
            } else {
                done.trim().to_string()
            });
            was_quoted = false;
            if ch == '\n' {
                end_record(&mut record, record_quoted);
                record_quoted = false;
            }
        } else {
            cell.push(ch);
        }
    }
    if !cell.trim().is_empty() || !record.is_empty() || was_quoted {
        record.push(if was_quoted {
            cell
        } else {
            cell.trim().to_string()
        });
        end_record(&mut record, record_quoted);
    }
    for cell in records.iter_mut().flatten() {
        if let Some(rest) = cell.strip_prefix('\'')
            && unguard_formula(cell) == rest
        {
            cell.remove(0);
        }
    }
    let mut records = records.into_iter();
    let headers = records.next().unwrap_or_default();
    CsvData {
        headers,
        rows: records.collect(),
    }
}

fn read_json(text: &str) -> Result<CsvData, String> {
    let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    let objects: Vec<_> = value
        .as_array()
        .ok_or("a JSON import must be an array of objects")?
        .iter()
        .filter_map(Value::as_object)
        .collect();
    let mut headers: Vec<String> = Vec::new();
    for object in &objects {
        for name in object.keys() {
            if !headers.contains(name) {
                headers.push(name.clone());
            }
        }
    }
    let rows = objects
        .iter()
        .map(|object| {
            headers
                .iter()
                .map(|name| match object.get(name) {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => other.to_string(),
                })
                .collect()
        })
        .collect();
    Ok(CsvData { headers, rows })
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty | Data::Error(_) => String::new(),
        Data::DateTime(date) => date
            .as_datetime()
            .map(|stamp| stamp.format("%Y-%m-%d %H:%M:%S%.f").to_string())
            .unwrap_or_default(),
        other => other.to_string(),
    }
}

fn read_xlsx(bytes: &[u8]) -> Result<CsvData, String> {
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|error| error.to_string())?;
    let sheet = book
        .worksheet_range_at(0)
        .ok_or("the workbook has no sheet")?
        .map_err(|error| error.to_string())?;
    let mut rows = sheet
        .rows()
        .map(|row| row.iter().map(cell_text).collect::<Vec<_>>())
        .filter(|row| row.iter().any(|cell| !cell.is_empty()));
    let headers = rows.next().unwrap_or_default();
    Ok(CsvData {
        headers,
        rows: rows.collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::export::{rows_to_csv, rows_to_xlsx};
    use serde_json::{Map, Value, json};

    fn strings(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|cell| cell.to_string()).collect())
            .collect()
    }

    #[test]
    fn quoted_cells_keep_line_breaks_and_stray_quotes_are_literal() {
        let data = read_table("a.csv", b"\xef\xbb\xbfa,b\n\"x\ny\", 5\" pipe\n\n").unwrap();
        assert_eq!(data.headers, ["a", "b"]);
        assert_eq!(data.rows, strings(&[&["x\ny", "5\" pipe"]]));
    }

    #[test]
    fn detects_tabs_and_semicolons_and_keeps_empty_cells() {
        let data = read_table("a.tsv", b"a\tb\n\t2\n").unwrap();
        assert_eq!(data.rows, strings(&[&["", "2"]]));
        let data = read_table("a.csv", b"a;b\n1;2\n").unwrap();
        assert_eq!(data.rows, strings(&[&["1", "2"]]));
    }

    #[test]
    fn json_objects_become_rows_over_the_union_of_their_keys() {
        let data = read_table("a.json", br#"[{"a":1},{"b":{"k":true},"a":null}]"#).unwrap();
        assert_eq!(data.headers, ["a", "b"]);
        assert_eq!(data.rows, strings(&[&["1", ""], &["", r#"{"k":true}"#]]));
        assert!(read_table("a.json", b"{}").is_err());
        assert!(read_table("a.pdf", b"x").is_err());
    }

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

#[cfg(test)]
mod size_cap_tests {
    use super::*;

    #[test]
    fn an_oversized_import_is_refused_before_it_is_read() {
        let big = vec![b'a'; LARGEST_IMPORT + 1];
        assert!(read_table("big.csv", &big).is_err());
    }
}
