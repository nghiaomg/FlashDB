//! Add-row dialog: builds one INSERT from a form, raw JSON or hand-written SQL,
//! runs it and reloads the table. Port of `AddRowDialog.svelte`.

use crate::app::{AppView, run_backend};
use crate::core::engine::{redis_driver, redis_edit};
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::core::sql::sql_builders::{ColumnInfo, build_insert_sql, is_bool_type, is_number_type};
use crate::i18n;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// Which input the dialog is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Form,
    Json,
    Sql,
}

/// Everything the dialog needs to know about the table it inserts into.
pub struct AddRowTarget {
    pub connection_id: String,
    pub driver: Driver,
    pub schema: String,
    pub table: String,
    pub columns: Vec<ColumnInfo>,
}

/// A column has a default when the database supplies one or it is a serial.
pub fn has_default(column: &ColumnInfo) -> bool {
    column.column_default.is_some() || column.data_type.to_ascii_lowercase().contains("serial")
}

/// Hint shown in an empty form field.
pub fn placeholder_for(column: &ColumnInfo) -> String {
    match &column.column_default {
        Some(value) if !value.is_empty() => {
            i18n::tv("addRow.defaultPlaceholder", &[("value", value.clone())])
        }
        _ if column.is_nullable.eq_ignore_ascii_case("YES") => i18n::t("addRow.nullPlaceholder"),
        _ => i18n::t("addRow.noDefault"),
    }
}

/// Next value of a boolean field: true, false, NULL, then true again.
pub fn next_bool(current: &str) -> String {
    match current {
        "true" => "false",
        "false" => "NULL",
        _ => "true",
    }
    .to_string()
}

/// Column metadata from a `schema_columns` reply. Numbers and strings are both
/// accepted because drivers differ in how they return information_schema values.
pub fn columns_from_reply(reply: &Value) -> Vec<ColumnInfo> {
    reply["rows"]
        .as_array()
        .map(|rows| rows.iter().filter_map(column_from_row).collect())
        .unwrap_or_default()
}

fn column_from_row(row: &Value) -> Option<ColumnInfo> {
    let column_name = text_of(&row["column_name"])?;
    let character_maximum_length = match &row["character_maximum_length"] {
        Value::Null => None,
        value => text_of(value).and_then(|text| text.parse().ok()),
    };
    Some(ColumnInfo {
        column_name,
        data_type: text_of(&row["data_type"]).unwrap_or_default(),
        is_nullable: text_of(&row["is_nullable"]).unwrap_or_default(),
        column_default: text_of(&row["column_default"]),
        character_maximum_length,
        ordinal_position: match &row["ordinal_position"] {
            Value::Null => 0,
            value => text_of(value)
                .and_then(|text| text.parse().ok())
                .unwrap_or(0),
        },
    })
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// The JSON mode's starting text: one key per column that has no default,
/// with a type-appropriate placeholder value.
pub fn json_template(columns: &[ColumnInfo]) -> String {
    let mut record = Map::new();
    for column in columns.iter().filter(|column| !has_default(column)) {
        let value = if is_bool_type(&column.data_type) {
            Value::Bool(true)
        } else if is_number_type(&column.data_type) {
            Value::Null
        } else {
            Value::String(String::new())
        };
        record.insert(column.column_name.clone(), value);
    }
    serde_json::to_string_pretty(&Value::Object(record)).unwrap_or_else(|_| "{}".to_string())
}

/// Text of a JSON value as it goes into a form field. Objects and arrays keep
/// their compact JSON form; null becomes an empty field.
fn json_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

type InsertValues = (HashMap<String, String>, HashMap<String, bool>);

/// Parses the JSON mode. Only columns whose key is present are inserted.
pub fn json_values(text: &str, columns: &[ColumnInfo]) -> Result<InsertValues, String> {
    let parsed: Value = serde_json::from_str(text)
        .map_err(|error| format!("{} {error}", i18n::t("addRow.invalidJson")))?;
    let Value::Object(record) = parsed else {
        return Err(i18n::t("addRow.jsonMustBeObject"));
    };
    let mut data = HashMap::new();
    let mut enabled = HashMap::new();
    for column in columns {
        let name = column.column_name.clone();
        match record.get(&name) {
            Some(value) => {
                data.insert(name.clone(), json_text(value));
                enabled.insert(name, true);
            }
            None => {
                enabled.insert(name, false);
            }
        }
    }
    Ok((data, enabled))
}

fn mode_tab(
    key: &'static str,
    label: String,
    target: Mode,
    active: bool,
    cx: &mut Context<AddRowForm>,
) -> Button {
    let button = Button::new(key).small().label(label);
    let button = if active {
        button.primary()
    } else {
        button.ghost()
    };
    button.on_click(cx.listener(move |this, _, _, cx| {
        this.mode = target;
        this.error = None;
        cx.notify();
    }))
}

/// The dialog body. It holds the field state and runs the insert itself, so
/// the form can stay open and show a database error.
pub struct AddRowForm {
    app: WeakEntity<AppView>,
    window: AnyWindowHandle,
    tab_id: u64,
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    schema: String,
    table: String,
    columns: Vec<ColumnInfo>,
    mode: Mode,
    enabled: Vec<bool>,
    /// Current value of each boolean column; unused for other columns.
    bool_values: Vec<String>,
    /// One input per column; boolean columns leave theirs empty.
    inputs: Vec<Entity<InputState>>,
    json: Entity<EditorState>,
    sql: Entity<EditorState>,
    error: Option<SharedString>,
    loading: bool,
}

impl AddRowForm {
    pub fn new(
        app: WeakEntity<AppView>,
        tab_id: u64,
        backend: Arc<Backend>,
        target: AddRowTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let enabled = target
            .columns
            .iter()
            .map(|column| !has_default(column))
            .collect();
        let bool_values = target
            .columns
            .iter()
            .map(|column| {
                if is_bool_type(&column.data_type) {
                    "true".to_string()
                } else {
                    String::new()
                }
            })
            .collect();
        let inputs = target
            .columns
            .iter()
            .map(|column| {
                let placeholder = placeholder_for(column);
                cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
            })
            .collect();
        let json_text = json_template(&target.columns);
        let json = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .default_value(json_text)
        });
        let sql = cx.new(|cx| EditorState::new(window, cx).language("sql"));
        Self {
            app,
            window: window.window_handle(),
            tab_id,
            backend,
            connection_id: target.connection_id,
            driver: target.driver,
            schema: target.schema,
            table: target.table,
            columns: target.columns,
            mode: Mode::Form,
            enabled,
            bool_values,
            inputs,
            json,
            sql,
            error: None,
            loading: false,
        }
    }

    /// The statement for the active mode, or the reason it cannot be built.
    fn statement(&self, cx: &App) -> Result<String, String> {
        let sql = match self.mode {
            Mode::Form => {
                let mut data = HashMap::new();
                let mut enabled = HashMap::new();
                for (ix, column) in self.columns.iter().enumerate() {
                    let name = column.column_name.clone();
                    let value = if is_bool_type(&column.data_type) {
                        self.bool_values[ix].clone()
                    } else {
                        self.inputs[ix].read(cx).value().to_string()
                    };
                    data.insert(name.clone(), value);
                    enabled.insert(name, self.enabled[ix]);
                }
                self.insert_statement(&data, &enabled)?
            }
            Mode::Json => {
                let text = self.json.read(cx).value().to_string();
                let (data, enabled) = json_values(&text, &self.columns)
                    .map_err(|_| i18n::t("addRow.cannotInsertInvalidJson"))?;
                self.insert_statement(&data, &enabled)?
            }
            Mode::Sql => self.sql.read(cx).value().to_string(),
        };
        let trimmed = sql.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            return Err(i18n::t("addRow.cannotInsertEmpty"));
        }
        Ok(sql)
    }

    /// The INSERT for the form's values. For Redis it is the commands that add
    /// the row, and only the enabled columns take part.
    fn insert_statement(
        &self,
        data: &HashMap<String, String>,
        enabled: &HashMap<String, bool>,
    ) -> Result<String, String> {
        if self.driver != Driver::Redis {
            return Ok(build_insert_sql(
                self.driver,
                &self.schema,
                &self.table,
                &self.columns,
                data,
                enabled,
            ));
        }
        let values: HashMap<String, String> = data
            .iter()
            .filter(|(name, _)| enabled.get(*name).copied().unwrap_or(true))
            .map(|(name, text)| (name.clone(), text.clone()))
            .collect();
        let names: Vec<String> = self
            .columns
            .iter()
            .map(|column| column.column_name.clone())
            .collect();
        let db = redis_driver::parse_schema(&self.schema)?;
        let command = redis_edit::insert_command(&self.table, &names, &values)?;
        Ok(redis_edit::statement(db, &[command]))
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let sql = match self.statement(cx) {
            Ok(sql) => sql,
            Err(message) => {
                self.error = Some(message.into());
                cx.notify();
                return;
            }
        };
        self.error = None;
        self.loading = true;
        cx.notify();
        let backend = self.backend.clone();
        let connection_id = self.connection_id.clone();
        let window = self.window;
        let app = self.app.clone();
        let tab_id = self.tab_id;
        run_backend(
            cx,
            backend,
            move |backend| async move {
                service::query_run_logged(&backend, &connection_id, &sql).await
            },
            move |this, reply, cx| {
                this.loading = false;
                if reply["ok"].as_bool() == Some(true) {
                    let _ = cx.update_window(window, |_, window, cx| window.close_dialog(cx));
                    let _ = app.update(cx, |view, cx| view.load_table(tab_id, cx));
                } else {
                    this.error = Some(AppView::reply_error(&reply).into());
                    cx.notify();
                }
            },
        );
    }

    fn render_fields(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let rows: Vec<AnyElement> = self
            .columns
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                let enabled = self.enabled[ix];
                let toggle = Checkbox::new(("add-row-enable", ix))
                    .checked(enabled)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.enabled[ix] = *checked;
                        cx.notify();
                    }));
                let label = h_flex()
                    .w(px(240.))
                    .flex_shrink_0()
                    .gap_2()
                    .items_center()
                    .child(toggle)
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(column.column_name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(column.data_type.clone()),
                            ),
                    );
                let field = if is_bool_type(&column.data_type) {
                    Button::new(("add-row-bool", ix))
                        .outline()
                        .small()
                        .label(self.bool_values[ix].clone())
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bool_values[ix] = next_bool(&this.bool_values[ix]);
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    Input::new(&self.inputs[ix])
                        .small()
                        .disabled(!enabled)
                        .into_any_element()
                };
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(label)
                    .child(div().flex_1().min_w_0().child(field))
                    .into_any_element()
            })
            .collect();
        div()
            .id("add-row-fields")
            .max_h(px(380.))
            .overflow_y_scrollbar()
            .child(v_flex().gap_2().children(rows))
    }
}

impl Render for AddRowForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let mode = self.mode;
        let description = i18n::tv(
            "addRow.description",
            &[("table", format!("{}.{}", self.schema, self.table))],
        );

        let tabs = h_flex()
            .gap_1()
            .child(mode_tab(
                "add-row-mode-form",
                i18n::t("addRow.formFields"),
                Mode::Form,
                mode == Mode::Form,
                cx,
            ))
            .child(mode_tab(
                "add-row-mode-json",
                i18n::t("addRow.rawJson"),
                Mode::Json,
                mode == Mode::Json,
                cx,
            ))
            .child(mode_tab(
                "add-row-mode-sql",
                i18n::t("addRow.sqlStatement"),
                Mode::Sql,
                mode == Mode::Sql,
                cx,
            ));

        let body = match mode {
            Mode::Form => self.render_fields(cx).into_any_element(),
            Mode::Json => {
                let json_error =
                    json_values(self.json.read(cx).value().as_ref(), &self.columns).err();
                v_flex()
                    .gap_1()
                    .child(Editor::new(&self.json).h(px(240.)))
                    .when_some(json_error, |el, message| {
                        el.child(div().text_xs().text_color(danger).child(message))
                    })
                    .into_any_element()
            }
            Mode::Sql => v_flex()
                .gap_1()
                .child(Editor::new(&self.sql).h(px(240.)))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(i18n::t("addRow.sqlHint")),
                )
                .into_any_element(),
        };

        let footer = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("add-row-cancel")
                    .ghost()
                    .label(i18n::t("common.cancel"))
                    .disabled(self.loading)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("add-row-save")
                    .primary()
                    .label(i18n::t("addRow.saveRow"))
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            );

        v_flex()
            .gap_3()
            .w_full()
            .child(div().text_sm().text_color(muted).child(description))
            .when_some(self.error.clone(), |el, error| {
                el.child(div().text_sm().text_color(danger).child(error))
            })
            .child(tabs)
            .child(body)
            .child(footer)
    }
}

impl AppView {
    /// Opens the add-row dialog for a SQL table tab. Staged cell edits block it,
    /// because reloading the table after the insert would drop them.
    pub fn open_add_row(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.block_on_pending_edits(tab_id, cx) {
            return;
        }
        let target = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(crate::app::TabBody::Table(view)) => AddRowTarget {
                connection_id: view.connection_id.clone(),
                driver: view.driver,
                schema: view.schema.clone(),
                table: view.table.clone(),
                columns: view.columns.clone(),
            },
            _ => return,
        };
        if target.columns.is_empty() {
            self.set_status(i18n::t("addRow.noColumns"));
            cx.notify();
            return;
        }
        let backend = self.backend.clone();
        let app = cx.weak_entity();
        let form = cx.new(|cx| AddRowForm::new(app, tab_id, backend, target, window, cx));
        let title = i18n::t("addRow.title");
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(650.))
                .child(form.clone())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ColumnInfo, columns_from_reply, has_default, json_template, json_values, next_bool,
    };
    use serde_json::json;

    fn column(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            column_name: name.to_string(),
            data_type: data_type.to_string(),
            is_nullable: "NO".to_string(),
            ..ColumnInfo::default()
        }
    }

    #[test]
    fn columns_without_defaults_are_enabled_by_default() {
        let plain = column("name", "text");
        let mut with_default = column("created", "timestamp");
        with_default.column_default = Some("now()".to_string());
        let serial = column("id", "serial");
        assert!(!has_default(&plain));
        assert!(has_default(&with_default));
        assert!(has_default(&serial));
    }

    #[test]
    fn json_template_skips_columns_with_defaults_and_types_the_rest() {
        let mut defaulted = column("created", "timestamp");
        defaulted.column_default = Some("now()".to_string());
        let columns = vec![
            column("name", "text"),
            column("active", "boolean"),
            column("score", "integer"),
            defaulted,
        ];
        let template: serde_json::Value =
            serde_json::from_str(&json_template(&columns)).expect("template is valid JSON");
        assert_eq!(
            template,
            json!({ "name": "", "active": true, "score": null })
        );
    }

    #[test]
    fn json_values_insert_only_keys_that_are_present() {
        let columns = vec![column("name", "text"), column("score", "integer")];
        let (data, enabled) =
            json_values(r#"{"name": "Ana", "score": 7}"#, &columns).expect("object parses");
        assert_eq!(data.get("name").map(String::as_str), Some("Ana"));
        assert_eq!(data.get("score").map(String::as_str), Some("7"));
        assert_eq!(enabled.get("name"), Some(&true));

        let (data, enabled) = json_values(r#"{"name": "Ana"}"#, &columns).expect("object parses");
        assert_eq!(data.get("score"), None);
        assert_eq!(enabled.get("score"), Some(&false));
    }

    #[test]
    fn json_values_turn_null_into_empty_and_objects_into_compact_json() {
        let columns = vec![column("meta", "jsonb"), column("note", "text")];
        let (data, _) =
            json_values(r#"{"meta": {"a": 1}, "note": null}"#, &columns).expect("object parses");
        assert_eq!(data.get("meta").map(String::as_str), Some(r#"{"a":1}"#));
        assert_eq!(data.get("note").map(String::as_str), Some(""));
    }

    #[test]
    fn json_values_reject_non_objects_and_bad_text() {
        let columns = vec![column("name", "text")];
        assert!(json_values("[1, 2]", &columns).is_err());
        assert!(json_values("42", &columns).is_err());
        assert!(json_values("{not json", &columns).is_err());
    }

    #[test]
    fn boolean_field_cycles_through_true_false_and_null() {
        assert_eq!(next_bool("true"), "false");
        assert_eq!(next_bool("false"), "NULL");
        assert_eq!(next_bool("NULL"), "true");
    }

    #[test]
    fn columns_are_read_from_string_or_number_fields() {
        let reply = json!({
            "ok": true,
            "rows": [
                {
                    "column_name": "id",
                    "data_type": "integer",
                    "is_nullable": "NO",
                    "column_default": null,
                    "character_maximum_length": null,
                    "ordinal_position": 1
                },
                {
                    "column_name": "title",
                    "data_type": "character varying",
                    "is_nullable": "YES",
                    "column_default": "'untitled'",
                    "character_maximum_length": "120",
                    "ordinal_position": "2"
                },
                { "data_type": "text" }
            ]
        });
        let columns = columns_from_reply(&reply);
        assert_eq!(columns.len(), 2, "a row without a name is skipped");
        assert_eq!(columns[0].column_default, None);
        assert_eq!(columns[0].ordinal_position, 1);
        assert_eq!(columns[1].column_default.as_deref(), Some("'untitled'"));
        assert_eq!(columns[1].character_maximum_length, Some(120));
        assert_eq!(columns[1].ordinal_position, 2);
    }
}
