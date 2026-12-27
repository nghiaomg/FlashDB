//! Data grid: a [`TableDelegate`] over result rows, used by the query result
//! view and the table preview. Port of `ResultView.svelte` / `DataExplorer.svelte`
//! grid rendering. Tables with a primary key also get inline cell editing:
//! double-click a cell, type, and press Enter (or click away) to stage the
//! change. Staged changes are written only when the user applies them.

use super::AppView;
use super::ui;
use crate::backend::snapshot::ForeignKey;
use crate::domain::format::display_text;
use crate::domain::masking;
use crate::domain::pg_types;
use crate::domain::sql_builders::PendingCellEdit;
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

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

/// Ties a table tab's grid back to its tab, so header clicks and the row
/// delete button can reach the app. Result grids have no link and stay read-only.
#[derive(Clone)]
pub struct TableLink {
    pub app: WeakEntity<AppView>,
    pub tab_id: u64,
}

/// Server-side sort of a table tab, set by clicking a column header.
#[derive(Clone, Debug, PartialEq)]
pub struct SortOrder {
    pub column: String,
    pub descending: bool,
}

#[derive(Default)]
pub struct RowsDelegate {
    pub fields: Vec<GridField>,
    pub rows: Vec<Map<String, Value>>,
    /// Primary-key columns. Inline editing is enabled only when this is non-empty.
    pub primary_keys: Vec<String>,
    /// Staged cell changes, at most one per cell.
    pub edits: Vec<PendingCellEdit>,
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
    editing: Option<CellEditor>,
}

impl RowsDelegate {
    pub fn new(fields: Vec<GridField>, rows: Vec<Map<String, Value>>) -> Self {
        Self {
            fields,
            rows,
            ..Self::default()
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

    /// Whether any column is one that masking would hide.
    pub fn has_sensitive(&self) -> bool {
        self.fields
            .iter()
            .any(|field| masking::category(&field.name).is_some())
    }

    /// The rows as they may be shown: a chart must not reveal what the grid hides.
    pub fn visible_rows(&self) -> Vec<Map<String, Value>> {
        let mut rows = self.rows.clone();
        for col in 0..self.fields.len() {
            let Some(category) = self.hidden_as(col) else {
                continue;
            };
            let name = &self.fields[col].name;
            for value in rows.iter_mut().filter_map(|row| row.get_mut(name)) {
                if !value.is_null() {
                    *value = Value::String(masking::mask(value, category));
                }
            }
        }
        rows
    }

    fn hidden_as(&self, col: usize) -> Option<masking::Category> {
        if !self.masked {
            return None;
        }
        masking::category(&self.fields.get(col)?.name)
    }

    /// Drops every staged change and closes any open cell editor.
    pub fn clear_edits(&mut self) {
        self.edits.clear();
        self.editing = None;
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

    fn is_numeric(&self, col: usize) -> bool {
        self.fields
            .get(col)
            .map(|field| pg_types::is_numeric(field.oid))
            .unwrap_or(false)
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
        let stored = self.stored_value(row, col);
        self.edits
            .retain(|edit| !(edit.column == field.name && edit.pk_values == pk_values));
        // Compare on the displayed text: a stored number or object is shown,
        // and typed back, in its display form.
        if text == edit_text(&stored) {
            return;
        }
        self.edits.push(PendingCellEdit {
            pk_values,
            column: field.name,
            new_value: parse_edit_value(text, field.oid),
            data_type_id: field.oid as i32,
        });
    }
}

/// The delete button in a row's trailing cell. It asks the table tab to build
/// the DELETE statement for that row.
fn row_action_button(link: Option<TableLink>, row_ix: usize) -> impl IntoElement {
    h_flex().size_full().justify_center().child(
        Button::new(("row-delete", row_ix))
            .ghost()
            .xsmall()
            .icon(super::ui::icon(gpui_kit::assets::IconName::Trash))
            .tooltip(i18n::t("data.deleteRow"))
            .on_click(move |_, window, cx| {
                if let Some(link) = &link {
                    let tab_id = link.tab_id;
                    let _ = link.app.update(cx, |view, cx| {
                        view.delete_table_row(tab_id, row_ix, window, cx)
                    });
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
    if pg_types::is_numeric(oid) {
        if let Ok(integer) = trimmed.parse::<i64>() {
            return Value::from(integer);
        }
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
    if !delegate.editable() || delegate.is_primary_key(col) || delegate.rows.get(row).is_none() {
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
        let column = if self.link.is_some() {
            column.sortable()
        } else {
            column
        };
        if pg_types::is_numeric(field.oid) {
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
            return row_action_button(self.link.clone(), row_ix).into_any_element();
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
        let cell = cell
            .id(SharedString::from(format!("cell-{row_ix}-{col_ix}")))
            .on_click(cx.listener(move |table, event: &ClickEvent, window, cx| {
                if event.click_count() < 2 {
                    return;
                }
                if editable && !event.modifiers().shift {
                    begin_edit(table, row_ix, col_ix, window, cx);
                } else {
                    super::cell_view::open(column.clone(), &value, window, cx);
                }
            }));
        let Some(link) = follow else {
            return cell.into_any_element();
        };
        let button = Button::new(SharedString::from(format!("follow-{row_ix}-{col_ix}")))
            .ghost()
            .xsmall()
            .icon(super::ui::icon(gpui_kit::assets::IconName::ArrowRight))
            .tooltip(i18n::t("data.openReference"))
            .on_click(move |_, window, cx| {
                let tab_id = link.tab_id;
                let _ = link.app.update(cx, |view, cx| {
                    view.follow_reference(tab_id, row_ix, col_ix, window, cx)
                });
            });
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
        let (Some(link), Some(field)) = (self.link.clone(), self.fields.get(col_ix)) else {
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
        let tab_id = link.tab_id;
        // Deferred: the reload reads this grid, which is still being updated here.
        cx.defer(move |cx| {
            let _ = link
                .app
                .update(cx, |view, cx| view.table_sort_changed(tab_id, cx));
        });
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
    use super::{GridField, RowsDelegate, parse_edit_value};
    use serde_json::{Map, Value, json};

    const INT4: u32 = 23;
    const TEXT: u32 = 25;
    const BOOL: u32 = 16;
    const NUMERIC: u32 = 1700;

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
}
