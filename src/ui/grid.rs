//! Data grid: a [`TableDelegate`] over result rows, used by the query result
//! view and the table preview. Port of `ResultView.svelte` / `DataExplorer.svelte`
//! grid rendering. Tables with a primary key also get inline cell editing:
//! double-click a cell, type, and press Enter (or click away) to stage the
//! change. Staged changes are written only when the user applies them.

use crate::core::copy::{self, Format};
use crate::core::engine::redis_edit;
use crate::core::format::display_text;
use crate::core::grid_filter::{ColumnFilter, GridView};
use crate::core::model::driver::Driver;
use crate::core::model::snapshot::ForeignKey;
use crate::core::security::masking;
use crate::core::sql::sql_builders::PendingCellEdit;
use crate::i18n;
use crate::ui;
use crate::ui::pg_types;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// One result column: its name and PostgreSQL type OID (0 when unknown).
#[derive(Clone, Debug, PartialEq)]
pub struct GridField {
    pub name: String,
    pub oid: u32,
}

/// The cell being edited, the text input holding its text, and the
/// subscription that commits the text.
pub struct CellEditor {
    pub row: usize,
    pub col: usize,
    pub input: Entity<InputState>,
    _events: Subscription,
}

/// What a grid does with a row, given its index.
pub type RowAction = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// What a grid does with a cell, given its row and column.
pub type CellAction = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;

/// Ties a table tab's grid back to its tab, so header clicks, the row delete
/// button and foreign-key arrows can reach it. Result grids have no link and
/// stay read-only.
#[derive(Clone)]
pub struct TableLink {
    /// Delete the row at this index.
    pub delete: RowAction,
    /// Open the row that the cell at `(row, column)` refers to.
    pub follow: CellAction,
    /// The sort order changed.
    pub sorted: Rc<dyn Fn(&mut App)>,
}

/// A block of cells picked by dragging: the cell pressed, and the cell the
/// pointer is over. Rows and columns are the grid's own indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellBlock {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

impl CellBlock {
    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.from.0.min(self.to.0)..=self.from.0.max(self.to.0)
    }

    pub fn cols(&self) -> std::ops::RangeInclusive<usize> {
        self.from.1.min(self.to.1)..=self.from.1.max(self.to.1)
    }
}

/// Server-side sort of a table tab, set by clicking a column header.
#[derive(Clone, Debug, PartialEq)]
pub struct SortOrder {
    pub column: String,
    pub descending: bool,
}

/// A change to one staged cell, and the change the cell had before it.
#[derive(Debug, Clone)]
pub struct CellUndo {
    pub pk_values: Map<String, Value>,
    pub column: String,
    /// `None` when the cell showed the stored value before this change.
    pub before: Option<PendingCellEdit>,
}

static NULL: Value = Value::Null;

#[derive(Default)]
pub struct RowsDelegate {
    /// The columns the grid shows, in order: `all_fields` without the hidden ones.
    pub fields: Vec<GridField>,
    /// Every column of the result or table, shown or hidden.
    pub all_fields: Vec<GridField>,
    /// Names of the columns hidden from the grid. Their values stay in the rows.
    pub hidden: Vec<String>,
    /// The column filters. A filter with empty text does nothing.
    pub column_filters: Vec<ColumnFilter>,
    /// Whether a row must pass any column filter, rather than every one.
    pub any_column: bool,
    pub rows: Vec<Map<String, Value>>,
    /// Primary-key columns. Inline editing is enabled only when this is non-empty.
    pub primary_keys: Vec<String>,
    /// Set for a Redis key. Its values are text: nothing is read as a number or
    /// as NULL. The `key` column is read-only, and a binary value shown as `\x`
    /// hex is locked, since writing that text back would change the bytes.
    pub redis: bool,
    /// Staged cell changes, at most one per cell.
    pub edits: Vec<PendingCellEdit>,
    /// Each change to a staged cell, with the change the cell had before it,
    /// newest last, so one cell can be undone at a time.
    pub undo: Vec<CellUndo>,
    /// Sort the tab's rows are loaded with; `None` keeps the database order.
    pub sort: Option<SortOrder>,
    /// Columns that are foreign keys, by name.
    pub references: HashMap<String, ForeignKey>,
    /// Columns, in lower case, whose `old → new` cells stand out.
    pub highlighted: HashSet<String>,
    /// Set for table tabs only.
    pub link: Option<TableLink>,
    /// Hide the values of columns that hold personal data.
    pub masked: bool,
    /// The cells picked for copying, and whether the pointer is still down.
    pub picked: Option<CellBlock>,
    picking: bool,
    /// Every row of a result grid, before the filter and the sort.
    pub source: Vec<Map<String, Value>>,
    /// Text the rows of a result grid must contain, in any shown cell.
    pub filter: String,
    /// Column index and whether it sorts descending, for a result grid.
    pub local_sort: Option<(usize, bool)>,
    editing: Option<CellEditor>,
}

impl RowsDelegate {
    pub fn new(fields: Vec<GridField>, rows: Vec<Map<String, Value>>) -> Self {
        Self {
            all_fields: fields.clone(),
            fields,
            source: rows.clone(),
            rows,
            ..Self::default()
        }
    }

    /// Sets the columns of the result or table. Columns that stay hidden are
    /// still hidden.
    pub fn set_fields(&mut self, all: Vec<GridField>) {
        self.all_fields = all;
        self.refresh_fields();
    }

    /// Rebuilds the shown columns from `all_fields` and the hidden names. The
    /// sort follows its column, whatever index that column now has.
    fn refresh_fields(&mut self) {
        let sorted = self
            .local_sort
            .and_then(|(col, descending)| Some((self.fields.get(col)?.name.clone(), descending)));
        self.fields = self
            .all_fields
            .iter()
            .filter(|field| !self.hidden.contains(&field.name))
            .cloned()
            .collect();
        self.local_sort = sorted.and_then(|(name, descending)| {
            let col = self.fields.iter().position(|field| field.name == name)?;
            Some((col, descending))
        });
        self.apply_view();
    }

    /// Hides a shown column or shows a hidden one. Hiding also drops the
    /// column's filter: no filter works on a column the grid does not show.
    pub fn toggle_hidden(&mut self, column: &str) {
        match self.hidden.iter().position(|name| name == column) {
            Some(ix) => {
                self.hidden.remove(ix);
            }
            None => {
                // The grid keeps one column on screen, so there is always one to show.
                if self.fields.len() <= 1 {
                    return;
                }
                self.hidden.push(column.to_string());
                self.column_filters.retain(|filter| filter.column != column);
            }
        }
        self.refresh_fields();
    }

    pub fn is_hidden(&self, column: &str) -> bool {
        self.hidden.iter().any(|name| name == column)
    }

    pub fn show_all_columns(&mut self) {
        self.hidden.clear();
        self.refresh_fields();
    }

    /// Shows every column and drops every filter: for a new result.
    pub fn reset_columns(&mut self) {
        self.column_filters.clear();
        self.show_all_columns();
    }

    /// What the grid shows, for copies and exports: its columns, text and filters.
    pub fn view(&self) -> GridView {
        GridView {
            shown: self.fields.iter().map(|field| field.name.clone()).collect(),
            text: self.filter.clone(),
            columns: self.column_filters.clone(),
            any_column: self.any_column,
        }
    }

    /// Sets the text a column's values must contain. Empty text filters nothing.
    pub fn set_column_filter(&mut self, column: &str, text: String) {
        if let Some(filter) = self
            .column_filters
            .iter_mut()
            .find(|filter| filter.column == column)
        {
            filter.text = text;
        } else {
            self.column_filters.push(ColumnFilter {
                column: column.to_string(),
                text,
            });
        }
        self.apply_view();
    }

    pub fn remove_column_filter(&mut self, column: &str) {
        self.column_filters.retain(|filter| filter.column != column);
        self.apply_view();
    }

    /// Whether a row must pass any column filter, rather than every one.
    pub fn set_any_column(&mut self, any: bool) {
        self.any_column = any;
        self.apply_view();
    }

    /// Replaces the rows of a result grid: a new result starts unsorted.
    pub fn load_rows(&mut self, rows: Vec<Map<String, Value>>) {
        self.source = rows;
        self.local_sort = None;
        self.apply_view();
    }

    /// Filters the rows of a result grid by text, in any cell.
    pub fn set_filter(&mut self, text: String) {
        self.filter = text;
        self.apply_view();
    }

    /// The rows the grid shows: the loaded rows that pass the filter, in the
    /// order of the sort.
    fn apply_view(&mut self) {
        let source: Vec<String> = self
            .all_fields
            .iter()
            .map(|field| field.name.clone())
            .collect();
        let view = self.view().compile(&source);
        let mut rows: Vec<Map<String, Value>> = self
            .source
            .iter()
            .filter(|row| view.keeps(|column| row.get(&source[column]).unwrap_or(&NULL)))
            .cloned()
            .collect();
        if let Some((col, descending)) = self.local_sort
            && let Some(name) = self.fields.get(col).map(|field| field.name.clone())
        {
            rows.sort_by(|a, b| {
                let order = compare_cells(a.get(&name), b.get(&name));
                if descending { order.reverse() } else { order }
            });
        }
        self.rows = rows;
    }

    /// Starts a pick at a cell: a click, or the first cell of a drag.
    pub fn pick_start(&mut self, row: usize, col: usize) {
        self.picked = Some(CellBlock {
            from: (row, col),
            to: (row, col),
        });
        self.picking = true;
    }

    /// The pointer is over a cell. While the button is down the pick grows to it.
    pub fn pick_over(&mut self, row: usize, col: usize, pressed: bool) {
        if !pressed {
            self.picking = false;
        }
        if let (true, Some(block)) = (self.picking, self.picked.as_mut()) {
            block.to = (row, col);
        }
    }

    /// The picked cells, clipped to the rows and columns the grid holds.
    fn picked_within(&self) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
        let block = self.picked?;
        let rows = *block.rows().start()..(*block.rows().end() + 1).min(self.rows.len());
        let cols = *block.cols().start()..(*block.cols().end() + 1).min(self.fields.len());
        (!rows.is_empty() && !cols.is_empty()).then_some((rows, cols))
    }

    /// Rows and columns of the picked block, for the copy bar.
    pub fn picked_size(&self) -> Option<(usize, usize)> {
        self.picked_within()
            .map(|(rows, cols)| (rows.len(), cols.len()))
    }

    pub fn is_picked(&self, row: usize, col: usize) -> bool {
        self.picked_within()
            .is_some_and(|(rows, cols)| rows.contains(&row) && cols.contains(&col))
    }

    /// The picked cells as text. Hidden columns copy what the grid shows for
    /// them, so the masked values stay masked.
    pub fn copy_text(&self, format: Format, driver: Driver, target: &str) -> String {
        let Some((rows, cols)) = self.picked_within() else {
            return String::new();
        };
        let names: Vec<String> = cols
            .clone()
            .map(|col| self.fields[col].name.clone())
            .collect();
        let values: Vec<Vec<Value>> = rows
            .map(|row| cols.clone().map(|col| self.copy_value(row, col)).collect())
            .collect();
        copy::block_text(format, driver, target, &names, &values)
    }

    fn copy_value(&self, row: usize, col: usize) -> Value {
        let value = self.current_value(row, col);
        match self.hidden_as(col).filter(|_| !value.is_null()) {
            Some(category) => Value::String(masking::mask(&value, category)),
            None => value,
        }
    }

    pub fn editable(&self) -> bool {
        !self.primary_keys.is_empty()
    }

    /// A trailing delete column appears only for tables that can identify a row.
    pub fn has_row_actions(&self) -> bool {
        self.link.is_some() && self.editable()
    }

    /// Primary-key columns cannot be edited inline: changing them would
    /// change the row's identity.
    pub fn is_primary_key(&self, col: usize) -> bool {
        self.fields
            .get(col)
            .is_some_and(|field| self.primary_keys.contains(&field.name))
    }

    /// Whether a cell cannot take an edit: a primary-key column, and for a Redis
    /// key also its `key` column and any binary value.
    pub fn cell_locked(&self, row: usize, col: usize) -> bool {
        if self.is_primary_key(col) {
            return true;
        }
        if !self.redis {
            return false;
        }
        let Some(field) = self.fields.get(col) else {
            return true;
        };
        field.name == "key" || redis_edit::is_hex_form(&edit_text(&self.current_value(row, col)))
    }

    /// Whether any column is one that masking would hide.
    pub fn has_sensitive(&self) -> bool {
        self.fields
            .iter()
            .any(|field| masking::category(&field.name).is_some())
    }

    /// The rows as they may be shown: a chart must not reveal what the grid hides.
    /// Hidden columns are masked too.
    pub fn visible_rows(&self) -> Vec<Map<String, Value>> {
        let mut rows = self.rows.clone();
        for field in &self.all_fields {
            let Some(category) = self.category_of(&field.name) else {
                continue;
            };
            for value in rows.iter_mut().filter_map(|row| row.get_mut(&field.name)) {
                if !value.is_null() {
                    *value = Value::String(masking::mask(value, category));
                }
            }
        }
        rows
    }

    /// The category that hides a column's values, while masking is on.
    fn category_of(&self, name: &str) -> Option<masking::Category> {
        if !self.masked {
            return None;
        }
        masking::category(name)
    }

    fn hidden_as(&self, col: usize) -> Option<masking::Category> {
        self.category_of(&self.fields.get(col)?.name)
    }

    /// Drops every staged change and closes any open cell editor.
    pub fn clear_edits(&mut self) {
        self.edits.clear();
        self.undo.clear();
        self.editing = None;
    }

    /// Whether a cell editor is open: keys then belong to the editor.
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Display text of a cell (empty for missing columns).
    pub fn text(&self, row: usize, col: usize) -> String {
        let (Some(field), Some(record)) = (self.fields.get(col), self.rows.get(row)) else {
            return String::new();
        };
        match record.get(&field.name) {
            Some(value) => display_text(value),
            None => String::new(),
        }
    }

    /// Whether a column holds numbers: by its PostgreSQL type where the engine
    /// names one. Otherwise by its values, since SQLite and others name none.
    fn is_numeric(&self, col: usize) -> bool {
        let Some(field) = self.fields.get(col) else {
            return false;
        };
        if pg_types::is_numeric(field.oid) {
            return true;
        }
        let mut numbers = false;
        for row in &self.rows {
            match row.get(&field.name) {
                Some(Value::Number(_)) => numbers = true,
                Some(Value::Null) | None => {}
                Some(_) => return false,
            }
        }
        numbers
    }

    /// The stored value of a cell, or `Null` when the cell does not exist.
    fn stored_value(&self, row: usize, col: usize) -> Value {
        match self
            .fields
            .get(col)
            .and_then(|field| self.rows.get(row)?.get(&field.name))
        {
            Some(value) => value.clone(),
            None => Value::Null,
        }
    }

    /// The row's primary-key values, keyed by column name.
    fn pk_values(&self, row: usize) -> Option<Map<String, Value>> {
        let record = self.rows.get(row)?;
        Some(
            self.primary_keys
                .iter()
                .map(|pk| (pk.clone(), record.get(pk).cloned().unwrap_or(Value::Null)))
                .collect(),
        )
    }

    fn pending(&self, row: usize, col: usize) -> Option<&PendingCellEdit> {
        let field = self.fields.get(col)?;
        let pk = self.pk_values(row)?;
        self.edits
            .iter()
            .find(|edit| edit.column == field.name && edit.pk_values == pk)
    }

    /// The value a cell shows: its staged value, or the stored one.
    fn current_value(&self, row: usize, col: usize) -> Value {
        match self.pending(row, col) {
            Some(edit) => edit.new_value.clone(),
            None => self.stored_value(row, col),
        }
    }

    /// Stages the text typed into a cell. Text equal to the stored display text
    /// drops any staged change for that cell, so an untouched or reverted cell
    /// never produces an UPDATE.
    pub fn stage(&mut self, row: usize, col: usize, text: &str) {
        let (Some(field), Some(pk_values)) = (self.fields.get(col).cloned(), self.pk_values(row))
        else {
            return;
        };
        // A pasted value reaches here without passing through `begin_edit`, so
        // the Redis locks are checked again.
        if self.redis && self.cell_locked(row, col) {
            return;
        }
        let stored = self.stored_value(row, col);
        // Compare on the displayed text: a stored number or object is shown,
        // and typed back, in its display form.
        let change = (text != edit_text(&stored)).then(|| PendingCellEdit {
            pk_values: pk_values.clone(),
            column: field.name.clone(),
            new_value: if self.redis {
                Value::String(text.to_string())
            } else {
                parse_edit_value(text, field.oid)
            },
            old_value: stored.clone(),
            data_type_id: field.oid as i32,
        });
        self.replace_edit(&field.name, &pk_values, change);
    }

    /// Puts one cell's staged change in place of its old one (or removes it),
    /// remembering the old one for undo. A change that alters nothing is not recorded.
    fn replace_edit(
        &mut self,
        column: &str,
        pk_values: &Map<String, Value>,
        change: Option<PendingCellEdit>,
    ) {
        let before = self
            .edits
            .iter()
            .position(|edit| edit.column == column && &edit.pk_values == pk_values)
            .map(|ix| self.edits.remove(ix));
        if before.is_none() && change.is_none() {
            return;
        }
        self.undo.push(CellUndo {
            pk_values: pk_values.clone(),
            column: column.to_string(),
            before,
        });
        self.edits.extend(change);
    }

    /// Undoes the last change to a cell. Returns false when nothing is left to undo.
    pub fn undo_last(&mut self) -> bool {
        let Some(undo) = self.undo.pop() else {
            return false;
        };
        self.edits
            .retain(|edit| !(edit.column == undo.column && edit.pk_values == undo.pk_values));
        self.edits.extend(undo.before);
        true
    }

    /// Stages tab-separated text, as a spreadsheet copies rows, starting at the
    /// cell `(row, col)`. Cells past the rows or columns the grid holds are
    /// dropped. Returns how many cells were staged.
    pub fn paste(&mut self, row: usize, col: usize, text: &str) -> usize {
        let mut staged = 0;
        for (dr, line) in text.trim_end_matches(['\r', '\n']).split('\n').enumerate() {
            for (dc, cell) in line.trim_end_matches('\r').split('\t').enumerate() {
                let (r, c) = (row + dr, col + dc);
                if r < self.rows.len() && c < self.fields.len() {
                    self.stage(r, c, cell);
                    staged += 1;
                }
            }
        }
        staged
    }
}

/// The delete button in a row's trailing cell. It asks the table tab to build
/// the DELETE statement for that row.
/// Orders two cells: numbers by value, anything else as text ignoring case.
/// NULLs come last.
fn compare_cells(a: Option<&Value>, b: Option<&Value>) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Greater, Less};
    match (a.filter(|v| !v.is_null()), b.filter(|v| !v.is_null())) {
        (None, None) => Equal,
        (None, Some(_)) => Greater,
        (Some(_), None) => Less,
        (Some(Value::Number(x)), Some(Value::Number(y))) => {
            x.as_f64().partial_cmp(&y.as_f64()).unwrap_or(Equal)
        }
        (Some(x), Some(y)) => display_text(x)
            .to_lowercase()
            .cmp(&display_text(y).to_lowercase()),
    }
}

fn row_action_button(link: Option<TableLink>, row_ix: usize, muted: Hsla) -> impl IntoElement {
    h_flex().size_full().justify_center().child(
        Button::new(("row-delete", row_ix))
            .ghost()
            .xsmall()
            // Quiet until wanted: a trash icon on every row is noise.
            .icon(crate::ui::icon(gpui_kit::assets::IconName::Trash).text_color(muted))
            .tooltip(i18n::t("data.deleteRow"))
            .on_click(move |_, window, cx| {
                if let Some(link) = &link {
                    (link.delete)(row_ix, window, cx);
                }
            }),
    )
}

/// Text shown in an editor for a value: `NULL` for null, the display text otherwise.
fn edit_text(value: &Value) -> String {
    if value.is_null() {
        "NULL".to_string()
    } else {
        display_text(value)
    }
}

/// Converts text typed into a cell to the value written back. The word `NULL`
/// stores a NULL; integers in numeric columns and `true`/`false` in boolean
/// columns become typed values; everything else is sent as text and the
/// database casts it.
pub fn parse_edit_value(text: &str, oid: u32) -> Value {
    if text == "NULL" {
        return Value::Null;
    }
    let trimmed = text.trim();
    if pg_types::is_numeric(oid)
        && let Ok(integer) = trimmed.parse::<i64>()
    {
        return Value::from(integer);
    }
    if pg_types::is_bool(oid) {
        match trimmed.to_ascii_lowercase().as_str() {
            "true" | "t" => return Value::Bool(true),
            "false" | "f" => return Value::Bool(false),
            _ => {}
        }
    }
    Value::String(text.to_string())
}

/// Opens a text input over one cell. Enter or losing focus stages the text.
fn begin_edit(
    table: &mut TableState<RowsDelegate>,
    row: usize,
    col: usize,
    window: &mut Window,
    cx: &mut Context<TableState<RowsDelegate>>,
) {
    let delegate = table.delegate();
    if !delegate.editable() || delegate.rows.get(row).is_none() || delegate.cell_locked(row, col) {
        return;
    }
    let initial = edit_text(&table.delegate().current_value(row, col));
    let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let events = cx.subscribe_in(
        &input,
        window,
        move |table: &mut TableState<RowsDelegate>, input, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let text = input.read(cx).value().to_string();
                let delegate = table.delegate_mut();
                delegate.stage(row, col, &text);
                delegate.editing = None;
                table.refresh(cx);
            }
        },
    );
    input.update(cx, |input, cx| input.focus(window, cx));
    table.delegate_mut().editing = Some(CellEditor {
        row,
        col,
        input,
        _events: events,
    });
    table.refresh(cx);
}

impl TableDelegate for RowsDelegate {
    fn columns_count(&self, _: &App) -> usize {
        self.fields.len() + usize::from(self.has_row_actions())
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let Some(field) = self.fields.get(col_ix) else {
            return Column::new("__row_actions", "")
                .width(px(88.))
                .resizable(false);
        };
        let column = Column::new(field.name.clone(), field.name.clone())
            .width(px(180.))
            .min_width(px(64.))
            .resizable(true);
        // Table tabs sort on the server, result grids on their own rows.
        let column = column.sortable();
        if self.is_numeric(col_ix) {
            column.text_right()
        } else {
            column
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if col_ix >= self.fields.len() {
            return row_action_button(self.link.clone(), row_ix, cx.theme().muted_foreground)
                .into_any_element();
        }
        if let Some(editor) = self
            .editing
            .as_ref()
            .filter(|editor| editor.row == row_ix && editor.col == col_ix)
        {
            return div()
                .size_full()
                .child(Input::new(&editor.input).small())
                .into_any_element();
        }
        let staged = self.pending(row_ix, col_ix).is_some();
        let picked = self.is_picked(row_ix, col_ix);
        let value = self.current_value(row_ix, col_ix);
        let null = value.is_null();
        let numeric = self.is_numeric(col_ix);
        let hidden = self.hidden_as(col_ix).filter(|_| !null);
        let cell = div()
            .size_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .when(null, |this| {
                this.italic().text_color(cx.theme().muted_foreground)
            })
            .when(numeric && !null, |this| this.font_family(ui::MONO))
            .when(staged, |this| this.bg(cx.theme().secondary))
            .when(picked, |this| this.bg(cx.theme().primary.opacity(0.2)))
            .when(
                self.highlighted
                    .contains(&self.fields[col_ix].name.to_lowercase())
                    && value.as_str().is_some_and(|text| text.contains(" → ")),
                |this| this.bg(cx.theme().warning.opacity(0.2)),
            )
            .child(match hidden {
                _ if null => "NULL".to_string(),
                Some(category) => masking::mask(&value, category),
                None => display_text(&value),
            });
        // Every cell can be picked, hidden ones too, so a drag reaches past them.
        let cell = cell
            .id(SharedString::from(format!("cell-{row_ix}-{col_ix}")))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |table, _: &MouseDownEvent, _, cx| {
                    table.delegate_mut().pick_start(row_ix, col_ix);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |table, event: &MouseMoveEvent, _, cx| {
                let pressed = event.pressed_button == Some(MouseButton::Left);
                table.delegate_mut().pick_over(row_ix, col_ix, pressed);
                cx.notify();
            }));
        // A hidden value can be neither read in full nor edited.
        if hidden.is_some() {
            return cell.into_any_element();
        }
        let follow = self
            .references
            .contains_key(&self.fields[col_ix].name)
            .then(|| self.link.clone())
            .flatten()
            .filter(|_| !null);
        // Double-click edits where editing is possible, and otherwise (or
        // with Shift) opens the whole value.
        let editable = self.editable() && !self.is_primary_key(col_ix);
        let column = self.fields[col_ix].name.clone();
        let cell = cell.on_click(cx.listener(move |table, event: &ClickEvent, window, cx| {
            if event.click_count() < 2 {
                return;
            }
            if editable && !event.modifiers().shift {
                begin_edit(table, row_ix, col_ix, window, cx);
            } else {
                crate::ui::cell_view::open(column.clone(), &value, window, cx);
            }
        }));
        let Some(link) = follow else {
            return cell.into_any_element();
        };
        let button = Button::new(SharedString::from(format!("follow-{row_ix}-{col_ix}")))
            .ghost()
            .xsmall()
            .icon(crate::ui::icon(gpui_kit::assets::IconName::ArrowRight))
            .tooltip(i18n::t("data.openReference"))
            .on_click(move |_, window, cx| (link.follow)(row_ix, col_ix, window, cx));
        h_flex()
            .size_full()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(cell))
            .child(button)
            .into_any_element()
    }

    /// Header clicks cycle a column through descending, ascending and none. The
    /// sort is applied by reloading the first page on the server.
    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(field) = self.fields.get(col_ix) else {
            return;
        };
        let Some(link) = self.link.clone() else {
            self.local_sort = match sort {
                ColumnSort::Ascending => Some((col_ix, false)),
                ColumnSort::Descending => Some((col_ix, true)),
                ColumnSort::Default => None,
            };
            self.apply_view();
            return;
        };
        self.sort = match sort {
            ColumnSort::Ascending => Some(SortOrder {
                column: field.name.clone(),
                descending: false,
            }),
            ColumnSort::Descending => Some(SortOrder {
                column: field.name.clone(),
                descending: true,
            }),
            ColumnSort::Default => None,
        };
        // Deferred: the reload reads this grid, which is still being updated here.
        cx.defer(move |cx| (link.sorted)(cx));
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        Some(self.text(row_ix, col_ix).into())
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(i18n::t("result.noRows"))
    }
}

/// The bar above a grid while cells are picked: how many, and what to copy
/// them as. `target` is the table an `INSERT` writes to, already quoted.
pub fn copy_bar(
    grid: &Entity<TableState<RowsDelegate>>,
    driver: Driver,
    target: String,
    cx: &App,
) -> AnyElement {
    let Some((rows, cols)) = grid.read(cx).delegate().picked_size() else {
        return div().into_any_element();
    };
    let mut bar = h_flex()
        .w_full()
        .flex_shrink_0()
        .flex_wrap()
        .gap_2()
        .items_center()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(i18n::tv(
            "grid.selectedBlock",
            &[("rows", rows.to_string()), ("cols", cols.to_string())],
        ))
        .child(i18n::t("grid.copyAs"));
    let formats = [
        (Format::Csv, "CSV", None),
        (Format::Json, "JSON", None),
        (Format::Insert, "INSERT", None),
        (
            Format::InList,
            "IN (…)",
            Some(i18n::t("grid.copyInListHint")),
        ),
    ];
    for (index, (format, label, hint)) in formats.into_iter().enumerate() {
        let grid = grid.clone();
        let target = target.clone();
        let button = Button::new(("copy-block", index))
            .outline()
            .xsmall()
            .label(label);
        let button = match hint {
            Some(hint) => button.tooltip(hint),
            None => button,
        };
        bar = bar.child(button.on_click(move |_, _, cx| {
            let text = grid.read(cx).delegate().copy_text(format, driver, &target);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }));
    }
    bar.into_any_element()
}

/// Builds grid fields from the `fields` array of a backend reply.
pub fn fields_from_reply(reply: &Value) -> Vec<GridField> {
    reply["fields"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| GridField {
                    name: item["name"].as_str().unwrap_or("").to_string(),
                    oid: item["dataTypeID"].as_u64().unwrap_or(0) as u32,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Builds grid rows from the `rows` array of a backend reply.
pub fn rows_from_reply(reply: &Value) -> Vec<Map<String, Value>> {
    reply["rows"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_object().cloned())
                .collect()
        })
        .unwrap_or_default()
}

/// Primary-key column names from a `schema_primary_keys` reply.
pub fn primary_key_names(reply: &Value) -> Vec<String> {
    reply["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["column_name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    // Explicit imports: a glob import would also bring in gpui's `test` macro,
    // which shadows the built-in `#[test]` attribute.
    use super::{CellBlock, GridField, RowsDelegate, parse_edit_value};
    use crate::core::copy::Format;
    use crate::core::model::driver::Driver;
    use serde_json::{Map, Value, json};

    const INT4: u32 = 23;
    const TEXT: u32 = 25;
    const BOOL: u32 = 16;
    const NUMERIC: u32 = 1700;

    /// Two rows of two columns, to pick and copy from.
    fn block() -> RowsDelegate {
        let fields = vec![
            GridField {
                name: "id".into(),
                oid: INT4,
            },
            GridField {
                name: "name".into(),
                oid: TEXT,
            },
        ];
        let rows = [(1, "alpha"), (2, "it's")]
            .into_iter()
            .map(|(id, name)| {
                let mut row = Map::new();
                row.insert("id".into(), json!(id));
                row.insert("name".into(), json!(name));
                row
            })
            .collect();
        RowsDelegate::new(fields, rows)
    }

    fn ids(grid: &RowsDelegate) -> Vec<Value> {
        grid.rows.iter().map(|row| row["id"].clone()).collect()
    }

    #[test]
    fn a_filter_keeps_the_rows_with_the_text_in_any_cell_ignoring_case() {
        let mut grid = block();
        grid.set_filter("it's".into());
        assert_eq!(ids(&grid), vec![json!(2)]);
        grid.set_filter("ALPHA".into());
        assert_eq!(ids(&grid), vec![json!(1)]);
        grid.set_filter("2".into());
        assert_eq!(ids(&grid), vec![json!(2)]);
        grid.set_filter(String::new());
        assert_eq!(ids(&grid), vec![json!(1), json!(2)]);
    }

    #[test]
    fn a_sort_orders_numbers_by_value_and_text_by_letter() {
        let mut grid = block();
        grid.local_sort = Some((1, true));
        grid.apply_view();
        assert_eq!(ids(&grid), vec![json!(2), json!(1)]);
        grid.local_sort = Some((0, true));
        grid.apply_view();
        assert_eq!(ids(&grid), vec![json!(2), json!(1)]);
        grid.local_sort = Some((0, false));
        grid.apply_view();
        assert_eq!(ids(&grid), vec![json!(1), json!(2)]);
    }

    #[test]
    fn nulls_sort_last_and_a_new_result_starts_unsorted() {
        let mut grid = block();
        grid.source[0].insert("id".into(), Value::Null);
        grid.local_sort = Some((0, false));
        grid.apply_view();
        assert_eq!(ids(&grid), vec![json!(2), Value::Null]);
        grid.load_rows(block().source);
        assert_eq!(grid.local_sort, None);
        assert_eq!(ids(&grid), vec![json!(1), json!(2)]);
    }

    #[test]
    fn a_drag_picks_the_block_between_its_corners() {
        let mut grid = block();
        assert_eq!(grid.picked_size(), None);
        // Pressed on the second row's name, dragged up to the first row's id.
        grid.pick_start(1, 1);
        grid.pick_over(0, 0, true);
        grid.pick_over(0, 0, false);
        assert_eq!(grid.picked_size(), Some((2, 2)));
        assert!(grid.is_picked(0, 0) && grid.is_picked(1, 1));
        assert_eq!(
            grid.copy_text(Format::Csv, Driver::Postgres, ""),
            "id,name\n1,alpha\n2,it's"
        );
    }

    #[test]
    fn releasing_the_button_ends_the_drag() {
        let mut grid = block();
        grid.pick_start(0, 0);
        grid.pick_over(1, 1, true);
        // The pointer comes back without the button: the pick stops growing.
        grid.pick_over(0, 1, false);
        grid.pick_over(1, 0, true);
        assert_eq!(
            grid.picked,
            Some(CellBlock {
                from: (0, 0),
                to: (1, 1)
            })
        );
    }

    #[test]
    fn a_pick_is_clipped_to_the_rows_the_grid_holds() {
        let mut grid = block();
        grid.pick_start(0, 0);
        grid.pick_over(7, 9, true);
        assert_eq!(grid.picked_size(), Some((2, 2)));
        grid.rows.truncate(1);
        assert_eq!(grid.picked_size(), Some((1, 2)));
    }

    #[test]
    fn a_hidden_column_copies_its_masked_value() {
        let mut grid = block();
        grid.fields[1].name = "email".into();
        grid.masked = true;
        grid.pick_start(0, 1);
        let text = grid.copy_text(Format::Json, Driver::Postgres, "");
        assert!(!text.contains("alpha"), "{text}");
    }

    fn sample() -> RowsDelegate {
        let fields = vec![
            GridField {
                name: "id".into(),
                oid: INT4,
            },
            GridField {
                name: "name".into(),
                oid: TEXT,
            },
        ];
        let mut row = Map::new();
        row.insert("id".into(), json!(1));
        row.insert("name".into(), json!("alpha"));
        let mut delegate = RowsDelegate::new(fields, vec![row]);
        delegate.primary_keys = vec!["id".into()];
        delegate
    }

    #[test]
    fn parse_null_word_stores_null() {
        assert_eq!(parse_edit_value("NULL", TEXT), Value::Null);
        assert_eq!(parse_edit_value("NULL", INT4), Value::Null);
    }

    #[test]
    fn parse_integers_only_for_numeric_columns() {
        assert_eq!(parse_edit_value(" 42 ", INT4), json!(42));
        assert_eq!(parse_edit_value("42", TEXT), json!("42"));
        // Arbitrary-precision numerics keep their text so no digits are lost.
        assert_eq!(parse_edit_value("1.50", NUMERIC), json!("1.50"));
    }

    #[test]
    fn parse_booleans_for_boolean_columns() {
        assert_eq!(parse_edit_value("T", BOOL), json!(true));
        assert_eq!(parse_edit_value("false", BOOL), json!(false));
        assert_eq!(parse_edit_value("maybe", BOOL), json!("maybe"));
    }

    #[test]
    fn staging_a_changed_cell_creates_one_edit() {
        let mut delegate = sample();
        delegate.stage(0, 1, "beta");
        assert_eq!(delegate.edits.len(), 1);
        let edit = &delegate.edits[0];
        assert_eq!(edit.column, "name");
        assert_eq!(edit.new_value, json!("beta"));
        assert_eq!(edit.pk_values.get("id"), Some(&json!(1)));
    }

    #[test]
    fn staging_the_original_text_drops_the_edit() {
        let mut delegate = sample();
        delegate.stage(0, 1, "beta");
        delegate.stage(0, 1, "alpha");
        assert!(delegate.edits.is_empty());
    }

    #[test]
    fn staging_an_unchanged_cell_creates_nothing() {
        let mut delegate = sample();
        delegate.stage(0, 0, "1");
        delegate.stage(0, 1, "alpha");
        assert!(delegate.edits.is_empty());
    }

    #[test]
    fn staging_null_creates_a_null_edit() {
        let mut delegate = sample();
        delegate.stage(0, 1, "NULL");
        assert_eq!(delegate.edits.len(), 1);
        assert_eq!(delegate.edits[0].new_value, Value::Null);
    }

    #[test]
    fn editing_is_limited_to_tables_with_a_primary_key() {
        let mut delegate = sample();
        assert!(delegate.editable());
        delegate.primary_keys.clear();
        assert!(!delegate.editable());
    }

    #[test]
    fn hidden_columns_stay_hidden_outside_the_grid() {
        let row = serde_json::json!({"email": "an@x.vn"});
        let fields = vec![super::GridField {
            name: "email".into(),
            oid: 25,
        }];
        let mut grid = super::RowsDelegate::new(fields, vec![row.as_object().unwrap().clone()]);
        grid.masked = true;
        assert_eq!(grid.visible_rows()[0]["email"], "a***@x.vn");
        assert_eq!(grid.rows[0]["email"], "an@x.vn");
    }

    fn staged_grid() -> RowsDelegate {
        let mut grid = block();
        grid.primary_keys = vec!["id".into()];
        grid
    }

    #[test]
    fn an_undo_puts_back_the_change_a_cell_had_before() {
        let mut grid = staged_grid();
        grid.stage(0, 1, "x");
        grid.stage(0, 1, "y");
        assert_eq!(grid.edits.len(), 1);
        assert_eq!(grid.edits[0].new_value, json!("y"));
        assert!(grid.undo_last());
        assert_eq!(grid.edits.len(), 1);
        assert_eq!(grid.edits[0].new_value, json!("x"));
        assert!(grid.undo_last());
        assert!(grid.edits.is_empty());
        assert!(!grid.undo_last());
    }

    #[test]
    fn a_revert_of_one_cell_leaves_the_others_staged() {
        let mut grid = staged_grid();
        grid.stage(0, 1, "x");
        grid.stage(1, 1, "z");
        // Typing the stored text back drops the cell's change.
        grid.stage(0, 1, "alpha");
        assert_eq!(grid.edits.len(), 1);
        assert_eq!(grid.edits[0].pk_values["id"], json!(2));
        assert!(grid.undo_last());
        assert_eq!(grid.edits.len(), 2);
    }

    #[test]
    fn a_paste_fills_the_cells_of_each_line_and_tab() {
        let mut grid = staged_grid();
        let staged = grid.paste(0, 1, "a\r\nb\n");
        assert_eq!(staged, 2);
        assert_eq!(grid.edits.len(), 2);
        let staged = grid.paste(0, 0, "7\tseven");
        assert_eq!(staged, 2);
    }

    #[test]
    fn a_paste_past_the_grid_is_cut_short() {
        let mut grid = staged_grid();
        let staged = grid.paste(1, 1, "a\tb\nc\td");
        assert_eq!(staged, 1);
        assert_eq!(grid.edits.len(), 1);
    }

    /// Three people, each with a name and a full name.
    fn people() -> RowsDelegate {
        let fields = vec![
            GridField {
                name: "name".into(),
                oid: TEXT,
            },
            GridField {
                name: "fullname".into(),
                oid: TEXT,
            },
        ];
        let rows = [
            ("Anna", "Anna Lee"),
            ("Bob", "Bob Stone"),
            ("Carl", "Carl Ray"),
        ]
        .into_iter()
        .map(|(name, fullname)| {
            let mut row = Map::new();
            row.insert("name".into(), json!(name));
            row.insert("fullname".into(), json!(fullname));
            row
        })
        .collect();
        RowsDelegate::new(fields, rows)
    }

    fn names(grid: &RowsDelegate) -> Vec<Value> {
        grid.rows.iter().map(|row| row["name"].clone()).collect()
    }

    #[test]
    fn a_column_filter_keeps_the_rows_whose_column_contains_its_text() {
        let mut grid = people();
        grid.set_column_filter("name", "A".into());
        assert_eq!(names(&grid), vec![json!("Anna"), json!("Carl")]);
        grid.set_column_filter("name", String::new());
        assert_eq!(names(&grid).len(), 3);
    }

    #[test]
    fn column_filters_must_all_hold_unless_any_is_chosen() {
        let mut grid = people();
        grid.set_column_filter("name", "a".into());
        grid.set_column_filter("fullname", "stone".into());
        assert!(grid.rows.is_empty());
        grid.set_any_column(true);
        assert_eq!(
            names(&grid),
            vec![json!("Anna"), json!("Bob"), json!("Carl")]
        );
    }

    #[test]
    fn a_null_cell_contains_no_text_for_a_filter() {
        let mut grid = people();
        grid.source[0].insert("name".into(), Value::Null);
        grid.set_column_filter("name", "a".into());
        assert_eq!(names(&grid), vec![json!("Carl")]);
    }

    #[test]
    fn hiding_a_column_takes_its_filter_and_showing_it_brings_it_back() {
        let mut grid = people();
        grid.set_column_filter("fullname", "lee".into());
        grid.toggle_hidden("fullname");
        assert_eq!(grid.fields.len(), 1);
        assert!(grid.column_filters.is_empty());
        assert!(grid.is_hidden("fullname"));
        // A hidden column keeps its values in the rows, for filters and exports.
        assert_eq!(grid.rows[0]["fullname"], json!("Anna Lee"));
        grid.toggle_hidden("fullname");
        assert_eq!(grid.fields.len(), 2);
    }

    #[test]
    fn new_columns_keep_the_hidden_ones_hidden() {
        let mut grid = people();
        grid.toggle_hidden("name");
        grid.set_fields(people().all_fields);
        let shown: Vec<&str> = grid
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        assert_eq!(shown, vec!["fullname"]);
    }

    #[test]
    fn the_sort_follows_its_column_when_another_column_is_hidden() {
        let mut grid = people();
        grid.local_sort = Some((1, true));
        grid.apply_view();
        assert_eq!(
            names(&grid),
            vec![json!("Carl"), json!("Bob"), json!("Anna")]
        );
        grid.toggle_hidden("name");
        assert_eq!(grid.local_sort, Some((0, true)));
    }

    #[test]
    fn a_reset_shows_every_column_and_drops_every_filter() {
        let mut grid = people();
        grid.toggle_hidden("name");
        grid.set_column_filter("fullname", "a".into());
        grid.reset_columns();
        assert_eq!(grid.fields.len(), 2);
        assert!(grid.column_filters.is_empty());
        assert_eq!(grid.rows.len(), 3);
    }

    #[test]
    fn copy_takes_the_rows_and_columns_on_screen() {
        let mut grid = people();
        grid.set_column_filter("name", "a".into());
        grid.toggle_hidden("fullname");
        // Anna and Carl pass the filter, and name is the only column shown.
        grid.pick_start(0, 0);
        grid.pick_over(1, 0, true);
        let text = grid.copy_text(Format::Csv, Driver::Postgres, "\"people\"");
        assert!(text.contains("Anna") && text.contains("Carl"));
        assert!(!text.contains("Bob"));
        assert!(!text.contains("Anna Lee"));
    }

    #[test]
    fn a_hidden_column_is_not_searched_by_the_text_filter() {
        let mut grid = people();
        grid.toggle_hidden("fullname");
        grid.filter = "lee".into();
        grid.apply_view();
        assert!(grid.rows.is_empty());
        grid.toggle_hidden("fullname");
        assert_eq!(grid.rows.len(), 1);
    }

    #[test]
    fn the_last_shown_column_stays_shown() {
        let mut grid = people();
        grid.toggle_hidden("name");
        grid.toggle_hidden("fullname");
        assert_eq!(grid.fields.len(), 1);
        assert!(!grid.is_hidden("fullname"));
    }

    #[test]
    fn a_hidden_sensitive_column_stays_masked_in_a_chart() {
        let row = json!({"email": "an@x.vn", "name": "Anna"});
        let fields = vec![
            GridField {
                name: "email".into(),
                oid: TEXT,
            },
            GridField {
                name: "name".into(),
                oid: TEXT,
            },
        ];
        let mut grid = RowsDelegate::new(fields, vec![row.as_object().unwrap().clone()]);
        grid.masked = true;
        grid.toggle_hidden("email");
        assert_eq!(grid.visible_rows()[0]["email"], "a***@x.vn");
    }
}
