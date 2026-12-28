//! CSV, JSON and XLSX export of result rows. Port of the former `src/lib/exporters.ts`.
//! Native save dialogs and file writes live in the UI layer.

use crate::core::backup::seal::Sealer;
use crate::core::format::{neutral_row, neutral_value};
use rust_xlsxwriter::{Format, Workbook, Worksheet, XlsxError};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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

fn csv_header(columns: &[String]) -> String {
    columns
        .iter()
        .map(|name| csv_escape(&Value::String(name.clone())))
        .collect::<Vec<_>>()
        .join(",")
}

fn csv_row(row: &Map<String, Value>, columns: &[String]) -> String {
    columns
        .iter()
        .map(|column| csv_escape(&neutral_value(row.get(column).unwrap_or(&Value::Null))))
        .collect::<Vec<_>>()
        .join(",")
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
    let header = csv_header(&columns);
    let body = rows
        .iter()
        .map(|row| csv_row(row, &columns))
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

/// The rows a worksheet holds below its header line.
const SHEET_ROWS: u64 = 1_048_575;

fn xlsx_failed(error: XlsxError) -> String {
    error.to_string()
}

fn xlsx_header(sheet: &mut Worksheet, columns: &[String]) -> Result<(), String> {
    let bold = Format::new().set_bold();
    for (col, name) in columns.iter().enumerate() {
        sheet
            .write_string_with_format(0, col as u16, name, &bold)
            .map_err(xlsx_failed)?;
    }
    Ok(())
}

/// Numbers stay numbers, except integers too large for Excel to hold exactly;
/// those are written as text.
fn xlsx_row(
    sheet: &mut Worksheet,
    line: u32,
    columns: &[String],
    row: &Map<String, Value>,
) -> Result<(), String> {
    for (col, name) in columns.iter().enumerate() {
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
        .map_err(xlsx_failed)?;
    }
    Ok(())
}

/// A one-sheet workbook with a bold header line.
pub fn rows_to_xlsx(rows: &[Map<String, Value>], fields: &[String]) -> Result<Vec<u8>, String> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    xlsx_header(sheet, fields)?;
    for (index, row) in rows.iter().enumerate() {
        xlsx_row(sheet, index as u32 + 1, fields, row)?;
    }
    workbook.save_to_buffer().map_err(xlsx_failed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Csv,
    Json,
    Xlsx,
}

impl FileFormat {
    pub fn extension(self) -> &'static str {
        match self {
            FileFormat::Csv => "csv",
            FileFormat::Json => "json",
            FileFormat::Xlsx => "xlsx",
        }
    }
}

/// Writes rows to a file as they arrive, in the same form as the functions
/// above. The file gets its name only once it is whole.
pub struct RowWriter {
    format: FileFormat,
    path: PathBuf,
    /// Where the rows go until then.
    part: PathBuf,
    columns: Vec<String>,
    text: Option<BufWriter<File>>,
    book: Option<Workbook>,
    /// Set for a backup: rows go here as JSON lines, sealed and compressed.
    /// `format` is not used then.
    sealed: Option<Sealer<BufWriter<File>>>,
    rows: u64,
    /// The row count, for whoever shows the progress.
    written: Arc<AtomicU64>,
    stopped: Arc<AtomicBool>,
    done: bool,
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    path.with_file_name(name)
}

impl RowWriter {
    /// A writer for a local backup. The rows are JSON lines, the first being
    /// the column names; the file is sealed with `key` as it is written.
    pub fn create_backup(
        path: &Path,
        key: &[u8; 32],
        written: Arc<AtomicU64>,
    ) -> Result<RowWriter, String> {
        let part = part_of(path);
        let file = BufWriter::new(File::create(&part).map_err(io_failed)?);
        Ok(RowWriter {
            format: FileFormat::Json,
            path: path.to_path_buf(),
            part,
            columns: Vec::new(),
            text: None,
            book: None,
            sealed: Some(Sealer::new(file, key)?),
            rows: 0,
            written,
            stopped: Arc::default(),
            done: false,
        })
    }

    pub fn create(
        path: &Path,
        format: FileFormat,
        written: Arc<AtomicU64>,
    ) -> Result<RowWriter, String> {
        let part = part_of(path);
        let text = match format {
            FileFormat::Xlsx => None,
            _ => Some(BufWriter::new(File::create(&part).map_err(io_failed)?)),
        };
        let book = (format == FileFormat::Xlsx).then(|| {
            let mut book = Workbook::new();
            book.add_worksheet();
            book
        });
        Ok(RowWriter {
            format,
            path: path.to_path_buf(),
            part,
            columns: Vec::new(),
            text,
            book,
            sealed: None,
            rows: 0,
            written,
            stopped: Arc::default(),
            done: false,
        })
    }

    /// Set it to have the next row refused, where the reading of rows cannot
    /// simply be dropped.
    pub fn stopper(&self) -> Arc<AtomicBool> {
        self.stopped.clone()
    }

    fn put(&mut self, text: &str) -> Result<(), String> {
        match &mut self.text {
            Some(out) => out.write_all(text.as_bytes()).map_err(io_failed),
            None => Ok(()),
        }
    }

    fn sheet(&mut self) -> Result<&mut Worksheet, String> {
        let book = self.book.as_mut().ok_or("not a workbook")?;
        book.worksheet_from_index(0).map_err(xlsx_failed)
    }

    /// Takes the column names, before the first row.
    pub fn columns(&mut self, columns: Vec<String>) -> Result<(), String> {
        self.columns = columns;
        if self.sealed.is_some() {
            let header = serde_json::json!({ "columns": self.columns });
            return self.put_sealed(&format!("{header}\n"));
        }
        match self.format {
            FileFormat::Csv => {
                let header = csv_header(&self.columns);
                self.put(&header)
            }
            FileFormat::Json => self.put("["),
            FileFormat::Xlsx => {
                let columns = self.columns.clone();
                xlsx_header(self.sheet()?, &columns)
            }
        }
    }

    fn put_sealed(&mut self, text: &str) -> Result<(), String> {
        match &mut self.sealed {
            Some(out) => out.write_all(text.as_bytes()).map_err(io_failed),
            None => Ok(()),
        }
    }

    pub fn row(&mut self, row: &Map<String, Value>) -> Result<(), String> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err("Query canceled".to_string());
        }
        if self.sealed.is_some() {
            let line = serde_json::to_string(row).map_err(|error| error.to_string())?;
            self.put_sealed(&format!("{line}\n"))?;
            self.rows += 1;
            self.written.store(self.rows, Ordering::Relaxed);
            return Ok(());
        }
        match self.format {
            FileFormat::Csv => {
                let line = csv_row(row, &self.columns);
                self.put("\r\n")?;
                self.put(&line)?;
            }
            FileFormat::Json => {
                let item = serde_json::to_string_pretty(&Value::Object(neutral_row(row)))
                    .map_err(|error| error.to_string())?;
                self.put(if self.rows == 0 { "\n  " } else { ",\n  " })?;
                // Strings hold no line breaks, so each one is layout.
                self.put(&item.replace('\n', "\n  "))?;
            }
            FileFormat::Xlsx => {
                if self.rows >= SHEET_ROWS {
                    return Err(format!(
                        "A worksheet holds at most {SHEET_ROWS} rows. Export as CSV instead."
                    ));
                }
                let (columns, line) = (self.columns.clone(), self.rows as u32 + 1);
                xlsx_row(self.sheet()?, line, &columns, row)?;
            }
        }
        self.rows += 1;
        self.written.store(self.rows, Ordering::Relaxed);
        Ok(())
    }

    /// Completes the file and gives it its name. Returns how many rows it holds.
    pub fn finish(mut self) -> Result<u64, String> {
        if let Some(sealed) = self.sealed.take() {
            sealed.finish().map_err(io_failed)?;
            std::fs::rename(&self.part, &self.path).map_err(io_failed)?;
            self.done = true;
            return Ok(self.rows);
        }
        if self.format == FileFormat::Json {
            self.put(if self.rows == 0 { "]" } else { "\n]" })?;
        }
        if let Some(mut out) = self.text.take() {
            out.flush().map_err(io_failed)?;
        }
        if let Some(mut book) = self.book.take() {
            book.save(&self.part).map_err(xlsx_failed)?;
        }
        std::fs::rename(&self.part, &self.path).map_err(io_failed)?;
        self.done = true;
        Ok(self.rows)
    }
}

fn io_failed(error: std::io::Error) -> String {
    error.to_string()
}

impl Drop for RowWriter {
    /// A canceled or failed export leaves no half of a file behind.
    fn drop(&mut self) {
        if !self.done {
            self.text = None;
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows() -> Vec<Map<String, Value>> {
        [
            json!({"id": 1, "note": "a,b\nc", "tags": ["x", "y"]}),
            json!({"id": 2, "note": "=1+1", "tags": null}),
        ]
        .iter()
        .map(|row| row.as_object().unwrap().clone())
        .collect()
    }

    fn written(name: &str, format: FileFormat, rows: &[Map<String, Value>]) -> String {
        let path = std::env::temp_dir().join(format!("flashdb-{name}-{}", std::process::id()));
        let mut writer = RowWriter::create(&path, format, Arc::default()).unwrap();
        writer
            .columns(vec!["id".into(), "note".into(), "tags".into()])
            .unwrap();
        for row in rows {
            writer.row(row).unwrap();
        }
        assert_eq!(writer.finish().unwrap(), rows.len() as u64);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        text
    }

    /// A file written row by row reads the same as one written at once.
    #[test]
    fn rows_written_one_by_one_match_the_whole_text() {
        let columns = ["id".to_string(), "note".to_string(), "tags".to_string()];
        for rows in [rows(), Vec::new()] {
            assert_eq!(
                written("csv", FileFormat::Csv, &rows),
                rows_to_csv(&rows, &columns)
            );
            assert_eq!(
                written("json", FileFormat::Json, &rows),
                rows_to_json(&rows)
            );
        }
    }

    #[test]
    fn an_abandoned_export_leaves_no_file() {
        let path = std::env::temp_dir().join(format!("flashdb-gone-{}", std::process::id()));
        for format in [FileFormat::Csv, FileFormat::Xlsx] {
            let mut writer = RowWriter::create(&path, format, Arc::default()).unwrap();
            writer.columns(vec!["id".into()]).unwrap();
            drop(writer);
            assert!(!path.exists());
            let mut part = path.clone().into_os_string();
            part.push(".part");
            assert!(!Path::new(&part).exists());
        }
    }
}
