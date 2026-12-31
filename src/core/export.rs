//! CSV, JSON and XLSX export of result rows. Port of the former `src/lib/exporters.ts`.
//! Native save dialogs and file writes live in the UI layer.

use crate::core::backup::seal::Sealer;
use crate::core::format::{interval_to_iso, is_interval, neutral_row, neutral_value};
use crate::core::grid_filter::{Compiled, GridView};
use crate::core::security::masking;
use rust_xlsxwriter::{Format, Workbook, Worksheet, XlsxError};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::HashMap;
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

/// A missing value, for a row shorter than its columns.
static NULL: Value = Value::Null;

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

/// The values of `row` in the order of `columns`; a column the row lacks is null.
fn cells_of(row: &Map<String, Value>, columns: &[String]) -> Vec<Value> {
    columns
        .iter()
        .map(|name| row.get(name).cloned().unwrap_or(Value::Null))
        .collect()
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
/// those are written as text. `cells` are the values of one line, by column.
fn xlsx_cells(sheet: &mut Worksheet, line: u32, cells: &[Value]) -> Result<(), String> {
    for (col, value) in cells.iter().enumerate() {
        let col = col as u16;
        match neutral_value(value) {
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
        xlsx_cells(sheet, index as u32 + 1, &cells_of(row, fields))?;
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

/// Receives the values of each row, in the order of the columns.
pub type RowSink = Box<dyn FnMut(&[Value]) -> Result<(), String> + Send>;

/// Writes rows to a file as they arrive, in the same form as the functions
/// above. The file gets its name only once it is whole.
pub struct RowWriter {
    format: FileFormat,
    path: PathBuf,
    /// Where the rows go until then.
    part: PathBuf,
    columns: Vec<String>,
    /// The keys of a JSON object: each name once, as JSON text, with the
    /// position of its last column. A name that repeats keeps its last value,
    /// as a map does.
    keys: Vec<(String, usize)>,
    /// One row's text, reused from row to row.
    line: Vec<u8>,
    text: Option<BufWriter<File>>,
    book: Option<Workbook>,
    /// Set for a backup: rows go here as JSON lines, sealed and compressed.
    /// `format` is not used then.
    sealed: Option<Sealer<BufWriter<File>>>,
    /// Set for a writer that takes rows in memory or elsewhere: no file.
    sink: Option<RowSink>,
    rows: u64,
    /// The rows read, kept or not, for whoever shows the progress.
    written: Arc<AtomicU64>,
    /// The rows read so far, kept or not.
    seen: u64,
    stopped: Arc<AtomicBool>,
    done: bool,
    /// The view the rows are filtered and shown by, until the columns come.
    view: Option<GridView>,
    /// The view compiled against the columns, when it keeps less than all.
    filter: Option<Compiled>,
    /// Every column the rows come with, when `filter` is set.
    source: Vec<String>,
    /// Whether sensitive columns are masked, as the grid shows them.
    mask: bool,
    /// The mask of each column, in column order, when `mask` is set.
    categories: Vec<Option<masking::Category>>,
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    path.with_file_name(name)
}

/// The keys of a JSON object built from `columns`, as a map makes them: each
/// name once, where it first appears, with the value of its last column.
fn object_keys(columns: &[String]) -> Vec<(String, usize)> {
    let mut keys: Vec<(String, usize)> = Vec::new();
    let mut slot: HashMap<&str, usize> = HashMap::new();
    for (index, name) in columns.iter().enumerate() {
        match slot.get(name.as_str()) {
            Some(&at) => keys[at].1 = index,
            None => {
                slot.insert(name.as_str(), keys.len());
                keys.push((Value::String(name.clone()).to_string(), index));
            }
        }
    }
    keys
}

/// One CSV cell, the text [`csv_escape`] gives for the value `neutral_value`
/// gives, written without copying the value.
fn push_csv_cell(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Null => {}
        Value::Bool(flag) => {
            let text = if *flag { "true" } else { "false" };
            out.extend_from_slice(text.as_bytes());
        }
        // A number starts with a digit or a sign and parses, so it is no formula.
        Value::Number(number) => {
            let _ = write!(out, "{number}");
        }
        Value::String(text) => push_csv_text(out, text),
        Value::Object(_) if !is_interval(value) => push_csv_text(out, &value.to_string()),
        other => match neutral_value(other) {
            Value::String(text) => push_csv_text(out, &text),
            Value::Null => {}
            neutral => push_csv_text(out, &neutral.to_string()),
        },
    }
}

/// Text as a CSV cell: guarded against formulas, quoted when it must be.
fn push_csv_text(out: &mut Vec<u8>, text: &str) {
    let text = guard_formula(text);
    if text.contains(['"', ',', '\r', '\n']) {
        out.push(b'"');
        out.extend_from_slice(text.replace('"', "\"\"").as_bytes());
        out.push(b'"');
    } else {
        out.extend_from_slice(text.as_bytes());
    }
}

/// A row of CSV: `count` cells, separated by commas.
fn push_csv_row(out: &mut Vec<u8>, count: usize, cells: &[Value]) {
    for index in 0..count {
        if index > 0 {
            out.push(b',');
        }
        push_csv_cell(out, cells.get(index).unwrap_or(&NULL));
    }
}

/// A row of a JSON file: one object, laid out as `serde_json::to_string_pretty`
/// lays out a row of [`rows_to_json`], indented one level deeper.
fn push_json_object(
    out: &mut Vec<u8>,
    keys: &[(String, usize)],
    cells: &[Value],
) -> Result<(), String> {
    if keys.is_empty() {
        out.extend_from_slice(b"{}");
        return Ok(());
    }
    out.push(b'{');
    for (number, (key, index)) in keys.iter().enumerate() {
        if number > 0 {
            out.push(b',');
        }
        out.extend_from_slice(b"\n    ");
        out.extend_from_slice(key.as_bytes());
        out.extend_from_slice(b": ");
        push_json_value(out, cells.get(*index).unwrap_or(&NULL))?;
    }
    out.extend_from_slice(b"\n  }");
    Ok(())
}

/// A value of a JSON row: intervals in ISO-8601 form, as [`neutral_row`] gives
/// them. A layout of more than one line gets four more spaces on each line.
fn push_json_value(out: &mut Vec<u8>, value: &Value) -> Result<(), String> {
    let failed = |error: serde_json::Error| error.to_string();
    if is_interval(value) {
        return serde_json::to_writer(&mut *out, &interval_to_iso(value)).map_err(failed);
    }
    match value {
        Value::Array(_) => {
            let text = serde_json::to_string_pretty(&neutral_value(value)).map_err(failed)?;
            out.extend_from_slice(text.replace('\n', "\n    ").as_bytes());
            Ok(())
        }
        Value::Object(_) => {
            let text = serde_json::to_string_pretty(value).map_err(failed)?;
            out.extend_from_slice(text.replace('\n', "\n    ").as_bytes());
            Ok(())
        }
        scalar => serde_json::to_writer(&mut *out, scalar).map_err(failed),
    }
}

/// A row of a backup: one JSON object on a line, its values as they are.
fn push_compact_row(
    out: &mut Vec<u8>,
    keys: &[(String, usize)],
    cells: &[Value],
) -> Result<(), String> {
    out.push(b'{');
    for (number, (key, index)) in keys.iter().enumerate() {
        if number > 0 {
            out.push(b',');
        }
        out.extend_from_slice(key.as_bytes());
        out.push(b':');
        serde_json::to_writer(&mut *out, cells.get(*index).unwrap_or(&NULL))
            .map_err(|error| error.to_string())?;
    }
    out.push(b'}');
    Ok(())
}

fn write_to(out: &mut Option<BufWriter<File>>, bytes: &[u8]) -> Result<(), String> {
    match out {
        Some(out) => out.write_all(bytes).map_err(io_failed),
        None => Ok(()),
    }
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
        let file =
            BufWriter::new(crate::core::security::files::create_private(&part).map_err(io_failed)?);
        Ok(RowWriter {
            format: FileFormat::Json,
            path: path.to_path_buf(),
            part,
            columns: Vec::new(),
            keys: Vec::new(),
            line: Vec::new(),
            text: None,
            book: None,
            sealed: Some(Sealer::new(file, key)?),
            sink: None,
            rows: 0,
            written,
            seen: 0,
            stopped: Arc::default(),
            done: false,
            view: None,
            mask: false,
            categories: Vec::new(),
            filter: None,
            source: Vec::new(),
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
            _ => Some(BufWriter::new(
                crate::core::security::files::create_private(&part).map_err(io_failed)?,
            )),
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
            keys: Vec::new(),
            line: Vec::new(),
            text,
            book,
            sealed: None,
            sink: None,
            rows: 0,
            written,
            seen: 0,
            stopped: Arc::default(),
            done: false,
            view: None,
            mask: false,
            categories: Vec::new(),
            filter: None,
            source: Vec::new(),
        })
    }

    /// Writes only the rows and columns the view keeps: the columns it shows,
    /// in the order the rows come with, and the rows that pass its filters.
    pub fn with_view(mut self, view: GridView) -> Self {
        self.view = Some(view);
        self
    }

    /// Writes sensitive columns masked, as the grid shows them when masking is
    /// on, so that a file and a copy show the same values.
    pub fn with_masking(mut self) -> Self {
        self.mask = true;
        self
    }

    /// A writer that hands each row to `sink` and writes no file. The rows
    /// are the same ones a file would hold, value by value.
    pub fn sink(sink: RowSink) -> RowWriter {
        RowWriter {
            format: FileFormat::Json,
            path: PathBuf::new(),
            part: PathBuf::new(),
            columns: Vec::new(),
            keys: Vec::new(),
            line: Vec::new(),
            text: None,
            book: None,
            sealed: None,
            sink: Some(sink),
            rows: 0,
            written: Arc::default(),
            seen: 0,
            stopped: Arc::default(),
            done: true,
            view: None,
            mask: false,
            categories: Vec::new(),
            filter: None,
            source: Vec::new(),
        }
    }

    /// Set it to have the next row refused, where the reading of rows cannot
    /// simply be dropped.
    pub fn stopper(&self) -> Arc<AtomicBool> {
        self.stopped.clone()
    }

    fn put(&mut self, text: &str) -> Result<(), String> {
        write_to(&mut self.text, text.as_bytes())
    }

    fn put_sealed(&mut self, text: &str) -> Result<(), String> {
        match &mut self.sealed {
            Some(out) => out.write_all(text.as_bytes()).map_err(io_failed),
            None => Ok(()),
        }
    }

    /// Takes the column names, before the first row.
    pub fn columns(&mut self, columns: Vec<String>) -> Result<(), String> {
        let columns = match self.view.take() {
            None => columns,
            Some(view) => {
                let compiled = view.compile(&columns);
                let shown: Vec<String> = compiled
                    .shown
                    .iter()
                    .map(|&column| columns[column].clone())
                    .collect();
                if !compiled.is_open(columns.len()) {
                    self.source = columns;
                    self.filter = Some(compiled);
                }
                shown
            }
        };
        self.keys = object_keys(&columns);
        if self.mask {
            self.categories = columns.iter().map(|name| masking::category(name)).collect();
        }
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
                let book = self.book.as_mut().ok_or("not a workbook")?;
                let sheet = book.worksheet_from_index(0).map_err(xlsx_failed)?;
                xlsx_header(sheet, &columns)
            }
        }
    }

    /// Writes one row given as a map, by column name.
    pub fn row(&mut self, row: &Map<String, Value>) -> Result<(), String> {
        let cells = match self.filter.is_some() {
            true => cells_of(row, &self.source),
            false => cells_of(row, &self.columns),
        };
        self.cells(&cells)
    }

    /// Writes one row whose values are given in the order of the columns from
    /// [`RowWriter::columns`]. A value that is missing is null. This is the
    /// way a row is written: no map is built for it.
    pub fn cells(&mut self, cells: &[Value]) -> Result<(), String> {
        if self.stopped.load(Ordering::Relaxed) {
            return Err("Query canceled".to_string());
        }
        self.seen += 1;
        self.written.store(self.seen, Ordering::Relaxed);
        let masked: Vec<Value>;
        let cells: &[Value] = if self.categories.iter().any(Option::is_some) {
            masked = cells
                .iter()
                .enumerate()
                .map(|(column, value)| match self.categories.get(column) {
                    Some(Some(category)) if !value.is_null() => {
                        Value::String(masking::mask(value, *category))
                    }
                    _ => value.clone(),
                })
                .collect();
            &masked
        } else {
            cells
        };
        let shown: Vec<Value>;
        let cells: &[Value] = match &self.filter {
            None => cells,
            Some(filter) => {
                let value_at = |column: usize| cells.get(column).unwrap_or(&NULL);
                if !filter.keeps(value_at) {
                    return Ok(());
                }
                shown = filter
                    .shown
                    .iter()
                    .map(|&column| cells.get(column).cloned().unwrap_or(Value::Null))
                    .collect();
                shown.as_slice()
            }
        };
        let count = self.columns.len();
        self.line.clear();
        if let Some(sink) = self.sink.as_mut() {
            sink(cells)?;
        } else if let Some(out) = self.sealed.as_mut() {
            push_compact_row(&mut self.line, &self.keys, cells)?;
            self.line.push(b'\n');
            out.write_all(&self.line).map_err(io_failed)?;
        } else {
            match self.format {
                FileFormat::Csv => {
                    self.line.extend_from_slice(b"\r\n");
                    push_csv_row(&mut self.line, count, cells);
                    write_to(&mut self.text, &self.line)?;
                }
                FileFormat::Json => {
                    let separator: &[u8] = if self.rows == 0 { b"\n  " } else { b",\n  " };
                    self.line.extend_from_slice(separator);
                    push_json_object(&mut self.line, &self.keys, cells)?;
                    write_to(&mut self.text, &self.line)?;
                }
                FileFormat::Xlsx => {
                    if self.rows >= SHEET_ROWS {
                        return Err(format!(
                            "A worksheet holds at most {SHEET_ROWS} rows. Export as CSV instead."
                        ));
                    }
                    let line = self.rows as u32 + 1;
                    let cells = &cells[..count.min(cells.len())];
                    let book = self.book.as_mut().ok_or("not a workbook")?;
                    let sheet = book.worksheet_from_index(0).map_err(xlsx_failed)?;
                    xlsx_cells(sheet, line, cells)?;
                }
            }
        }
        self.rows += 1;
        Ok(())
    }

    /// Completes the file and gives it its name. Returns how many rows it holds.
    pub fn finish(mut self) -> Result<u64, String> {
        if self.sink.is_some() {
            return Ok(self.rows);
        }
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
    use crate::core::pg_values::interval_json;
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

    fn columns() -> Vec<String> {
        ["id", "note", "tags"].map(String::from).to_vec()
    }

    fn written(name: &str, format: FileFormat, rows: &[Map<String, Value>]) -> String {
        let path = std::env::temp_dir().join(format!("flashdb-{name}-{}", std::process::id()));
        let mut writer = RowWriter::create(&path, format, Arc::default()).unwrap();
        writer.columns(columns()).unwrap();
        for row in rows {
            writer.row(row).unwrap();
        }
        assert_eq!(writer.finish().unwrap(), rows.len() as u64);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        text
    }

    /// A sensitive column is written masked when masking is on, and a null
    /// stays null, so a file matches what the grid shows.
    #[test]
    fn a_file_masks_sensitive_columns_as_the_grid_does() {
        let path = std::env::temp_dir().join(format!("flashdb-mask-{}", std::process::id()));
        let mut writer = RowWriter::create(&path, FileFormat::Json, Arc::default())
            .unwrap()
            .with_masking();
        writer
            .columns(["email", "note"].map(String::from).to_vec())
            .unwrap();
        writer
            .cells(&[json!("ann@example.vn"), json!("hi")])
            .unwrap();
        writer.cells(&[Value::Null, json!("bye")]).unwrap();
        writer.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(text.contains("a***@example.vn"), "{text}");
        assert!(!text.contains("ann@example.vn"), "{text}");
        assert!(
            text.contains("\"email\":null") || text.contains("null"),
            "{text}"
        );
    }

    /// A file written row by row reads the same as one written at once.
    #[test]
    fn rows_written_one_by_one_match_the_whole_text() {
        for rows in [rows(), Vec::new()] {
            assert_eq!(
                written("csv", FileFormat::Csv, &rows),
                rows_to_csv(&rows, &columns())
            );
            assert_eq!(
                written("json", FileFormat::Json, &rows),
                rows_to_json(&rows)
            );
        }
    }

    /// Every kind of value, written from its cells, reads as the map helpers
    /// write it.
    #[test]
    fn cells_match_the_map_helpers_for_every_kind_of_value() {
        let names: Vec<String> = [
            "id", "text", "list", "span", "meta", "flag", "ratio", "tricky",
        ]
        .map(String::from)
        .to_vec();
        let span = interval_json(1, 2, 3);
        let maps: Vec<Map<String, Value>> = [
            json!({"id": 1, "text": "a,b\nc \"q\"", "list": ["x", span.clone(), null],
                   "span": span.clone(), "meta": {"k": [1, span.clone()]}, "flag": true,
                   "ratio": 2.5, "tricky": "-x"}),
            json!({"id": -7, "text": "=1+1", "list": [], "span": null, "meta": {},
                   "flag": false, "ratio": 1.0, "tricky": "'=2"}),
            json!({"id": 3, "text": "", "list": [[1, 2], {"a": {"b": 1}}], "span": span,
                   "meta": {"n": null}, "flag": null, "ratio": -0.5, "tricky": "@x"}),
        ]
        .iter()
        .map(|row| row.as_object().unwrap().clone())
        .collect();
        for format in [FileFormat::Csv, FileFormat::Json] {
            let path = std::env::temp_dir().join(format!("flashdb-cells-{}", std::process::id()));
            let mut writer = RowWriter::create(&path, format, Arc::default()).unwrap();
            writer.columns(names.clone()).unwrap();
            for row in &maps {
                writer.cells(&cells_of(row, &names)).unwrap();
            }
            assert_eq!(writer.finish().unwrap(), maps.len() as u64);
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let expected = match format {
                FileFormat::Csv => rows_to_csv(&maps, &names),
                _ => rows_to_json(&maps),
            };
            assert_eq!(text, expected, "{format:?}");
        }
    }

    /// A sink gets each row's values in column order and writes no file.
    #[test]
    fn a_sink_gets_the_values_of_every_row() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<Value>>::new()));
        let keep = seen.clone();
        let mut writer = RowWriter::sink(Box::new(move |cells: &[Value]| {
            keep.lock().unwrap().push(cells.to_vec());
            Ok(())
        }));
        writer.columns(columns()).unwrap();
        for row in rows() {
            writer.row(&row).unwrap();
        }
        assert_eq!(writer.finish().unwrap(), 2);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                vec![json!(1), json!("a,b\nc"), json!(["x", "y"])],
                vec![json!(2), json!("=1+1"), Value::Null],
            ]
        );
    }

    /// A name that repeats is one key in JSON, with the last value, as a map
    /// has it. In CSV each column keeps its own value.
    #[test]
    fn a_repeated_column_name_keeps_its_last_value_in_json() {
        let names = ["id", "id", "note"].map(String::from).to_vec();
        let row = json!({"id": 2, "note": "n"}).as_object().unwrap().clone();
        let path = std::env::temp_dir().join(format!("flashdb-dup-{}", std::process::id()));
        let cells = [json!(1), json!(2), json!("n")];
        let mut json_writer = RowWriter::create(&path, FileFormat::Json, Arc::default()).unwrap();
        json_writer.columns(names.clone()).unwrap();
        json_writer.cells(&cells).unwrap();
        json_writer.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(text, rows_to_json(std::slice::from_ref(&row)));
        assert_eq!(text.matches("\"id\"").count(), 1);

        let mut csv_writer = RowWriter::create(&path, FileFormat::Csv, Arc::default()).unwrap();
        csv_writer.columns(names).unwrap();
        csv_writer.cells(&cells).unwrap();
        csv_writer.finish().unwrap();
        let csv = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(csv, "id,id,note\r\n1,2,n");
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

    /// A view writes the rows it keeps, in the columns it shows. The progress
    /// counts every row read, kept or not.
    #[test]
    fn a_view_writes_the_rows_and_columns_it_keeps() {
        use crate::core::grid_filter::ColumnFilter;
        let view = GridView {
            shown: ["note", "id"].map(String::from).to_vec(),
            text: String::new(),
            columns: vec![ColumnFilter {
                column: "id".into(),
                text: "1".into(),
            }],
            any_column: false,
        };
        let path =
            std::env::temp_dir().join(format!("flashdb-rowwriter-view-{}", std::process::id()));
        let read = Arc::new(AtomicU64::new(0));
        let mut writer = RowWriter::create(&path, FileFormat::Csv, read.clone())
            .unwrap()
            .with_view(view);
        writer.columns(columns()).unwrap();
        writer
            .cells(&[json!(1), json!("a,b\nc"), json!(["x", "y"])])
            .unwrap();
        writer
            .cells(&[json!(2), json!("keep out"), Value::Null])
            .unwrap();
        assert_eq!(writer.finish().unwrap(), 1);
        assert_eq!(read.load(Ordering::Relaxed), 2);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(text.starts_with("note,id"), "{text}");
        assert!(text.contains("\"a,b\nc\",1"), "{text}");
        assert!(
            !text.contains("keep out") && !text.contains("tags"),
            "{text}"
        );
    }
}
