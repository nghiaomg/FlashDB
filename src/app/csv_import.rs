//! CSV import: reads a file, maps its columns onto the table, builds one INSERT
//! per row and runs them in transactions of the chosen size. Port of
//! `CsvImportDialog.svelte`.

use super::{AppView, TabBody, run_backend};
use crate::backend::db::Driver;
use crate::backend::service::{self, Backend};
use crate::domain::dialect;
use crate::domain::sql_builders::{ColumnInfo, format_column_value, is_auto_uuid_column};
use crate::i18n;
use gpui_kit::base::{Disableable as _, IndexPath};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;

/// Batch sizes offered in the dialog (statements per transaction).
pub const BATCH_SIZES: [usize; 5] = [10, 50, 100, 250, 500];

/// Parsed CSV: the header line and the data rows, cells trimmed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CsvData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Parses CSV text the way the Svelte importer did: blank lines are skipped,
/// `""` inside quotes is a quote, and commas inside quotes do not split cells.
/// Quoted fields spanning lines are not supported.
pub fn parse_csv(text: &str) -> CsvData {
    let mut records = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.trim().is_empty())
        .map(parse_record);
    let headers = records.next().unwrap_or_default();
    CsvData {
        headers,
        rows: records.collect(),
    }
}

fn parse_record(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                cells.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    cells.push(current.trim().to_string());
    cells
}

/// Maps each CSV header to the table column with the same name (ignoring case),
/// or to `None` when there is no such column.
pub fn initial_mapping(headers: &[String], columns: &[ColumnInfo]) -> Vec<Option<String>> {
    headers
        .iter()
        .map(|header| {
            columns
                .iter()
                .find(|column| column.column_name.to_lowercase() == header.to_lowercase())
                .map(|column| column.column_name.clone())
        })
        .collect()
}

/// One INSERT per data row. `mapping[i]` is the table column that CSV column `i`
/// feeds. An auto-generated UUID key that is not mapped gets a generated value.
pub fn build_statements(
    driver: Driver,
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    data: &CsvData,
    mapping: &[Option<String>],
) -> Vec<String> {
    // (CSV index supplying the value, or `None` for a generated UUID; the column).
    // A table column mapped twice takes its value from the first CSV column, as before.
    let mut insert: Vec<(Option<usize>, &ColumnInfo)> = Vec::new();
    for target in mapping.iter().flatten() {
        if let Some(column) = columns.iter().find(|column| &column.column_name == target) {
            let first = mapping
                .iter()
                .position(|mapped| mapped.as_deref() == Some(target.as_str()));
            insert.push((first, column));
        }
    }
    if insert.is_empty() {
        return Vec::new();
    }
    if let Some(auto) = columns.iter().find(|column| is_auto_uuid_column(column)) {
        let auto_mapped = insert
            .iter()
            .any(|(_, column)| column.column_name == auto.column_name);
        if !auto_mapped {
            insert.push((None, auto));
        }
    }

    let names = insert
        .iter()
        .map(|(_, column)| dialect::quote_ident(driver, &column.column_name))
        .collect::<Vec<_>>()
        .join(", ");
    let target = dialect::quote_qualified(driver, schema, table);
    data.rows
        .iter()
        .map(|row| {
            let values = insert
                .iter()
                .map(|(source, column)| match source {
                    None => dialect::uuid_expr(driver).to_string(),
                    Some(ix) => {
                        let raw = row.get(*ix).map(String::as_str).unwrap_or("");
                        format_column_value(driver, raw, column)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("INSERT INTO {target} ({names}) VALUES ({values});")
        })
        .collect()
}

/// Outcome of a whole import: rows written and one error per failed batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportSummary {
    pub inserted: u64,
    /// Batch number (1-based) and the raw backend reply of the failed batch.
    pub errors: Vec<(usize, Value)>,
}

/// Runs the statements in transactions of `batch_size`. A failed batch is
/// rolled back by the backend and the import continues with the next one.
pub async fn run_import(
    backend: &Backend,
    connection_id: &str,
    statements: &[String],
    batch_size: usize,
) -> ImportSummary {
    let mut summary = ImportSummary::default();
    for (index, batch) in statements.chunks(batch_size.max(1)).enumerate() {
        let reply = service::query_transaction(backend, connection_id, batch).await;
        if reply["ok"].as_bool() == Some(true) {
            let counted = reply["affectedCounts"].as_array().map(|counts| {
                counts
                    .iter()
                    .map(|count| count.as_u64().unwrap_or(0))
                    .sum::<u64>()
            });
            summary.inserted += counted.unwrap_or(batch.len() as u64);
        } else {
            summary.errors.push((index + 1, reply));
        }
    }
    summary
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Upload,
    Map,
    Importing,
    Done,
}

/// The dialog body. It holds the file, the column mapping and the result.
pub struct CsvImportForm {
    app: WeakEntity<AppView>,
    window: AnyWindowHandle,
    tab_id: u64,
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    schema: String,
    table: String,
    columns: Vec<ColumnInfo>,
    step: Step,
    file_name: String,
    data: CsvData,
    /// Table column each CSV column feeds; `None` skips it.
    mapping: Vec<Option<String>>,
    /// One picker per CSV column, built on first render of the mapping step.
    selects: Vec<Entity<SelectState<Vec<SharedString>>>>,
    _select_events: Vec<Subscription>,
    batch_size: usize,
    error: Option<SharedString>,
    /// Rows written and the formatted messages of failed batches.
    result: Option<(u64, Vec<SharedString>)>,
}

impl CsvImportForm {
    fn new(
        app: WeakEntity<AppView>,
        tab_id: u64,
        backend: Arc<Backend>,
        target: super::add_row::AddRowTarget,
        window: &mut Window,
    ) -> Self {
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
            step: Step::Upload,
            file_name: String::new(),
            data: CsvData::default(),
            mapping: Vec::new(),
            selects: Vec::new(),
            _select_events: Vec::new(),
            batch_size: 100,
            error: None,
            result: None,
        }
    }

    fn load_text(&mut self, name: String, text: &str, cx: &mut Context<Self>) {
        let data = parse_csv(text);
        if data.headers.is_empty() {
            self.error = Some(i18n::t("csvImport.emptyCsv").into());
            cx.notify();
            return;
        }
        self.mapping = initial_mapping(&data.headers, &self.columns);
        self.data = data;
        self.file_name = name;
        self.selects.clear();
        self._select_events.clear();
        self.error = None;
        self.step = Step::Map;
        cx.notify();
    }

    /// Opens the system file picker and loads the chosen CSV file.
    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let is_csv = name.to_lowercase().ends_with(".csv");
            let text = std::fs::read_to_string(&path);
            let _ = this.update(cx, |form, cx| {
                if !is_csv {
                    form.error = Some(i18n::t("csvImport.dropCsv").into());
                    cx.notify();
                    return;
                }
                match text {
                    Ok(text) => form.load_text(name, &text, cx),
                    Err(error) => {
                        form.error = Some(error.to_string().into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Builds one picker per CSV column. Pickers need a window, so they are
    /// created during render rather than when the file is read.
    fn ensure_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selects.len() == self.data.headers.len() {
            return;
        }
        let skip = i18n::t("common.skip");
        let mut items: Vec<SharedString> = vec![skip.clone().into()];
        items.extend(
            self.columns
                .iter()
                .map(|column| SharedString::from(column.column_name.clone())),
        );
        for ix in 0..self.data.headers.len() {
            let selected = match &self.mapping[ix] {
                Some(name) => self
                    .columns
                    .iter()
                    .position(|column| &column.column_name == name)
                    .map(|position| position + 1)
                    .unwrap_or(0),
                None => 0,
            };
            let state = cx.new(|cx| {
                SelectState::new(items.clone(), Some(IndexPath::new(selected)), window, cx)
            });
            let skip_label: SharedString = skip.clone().into();
            let event = cx.subscribe_in(
                &state,
                window,
                move |this: &mut Self,
                      _,
                      event: &SelectEvent<Vec<SharedString>>,
                      _,
                      cx: &mut Context<Self>| {
                    let SelectEvent::Confirm(value) = event;
                    this.mapping[ix] = match value {
                        Some(value) if *value != skip_label => Some(value.to_string()),
                        _ => None,
                    };
                    cx.notify();
                },
            );
            self.selects.push(state);
            self._select_events.push(event);
        }
    }

    /// Runs the import in the background and shows the result when it ends.
    fn start_import(&mut self, cx: &mut Context<Self>) {
        let statements = build_statements(
            self.driver,
            &self.schema,
            &self.table,
            &self.columns,
            &self.data,
            &self.mapping,
        );
        if statements.is_empty() {
            self.error = Some(i18n::t("csvImport.mapAtLeastOne").into());
            cx.notify();
            return;
        }
        self.error = None;
        self.step = Step::Importing;
        cx.notify();

        let backend = self.backend.clone();
        let connection_id = self.connection_id.clone();
        let batch_size = self.batch_size;
        let app = self.app.clone();
        let tab_id = self.tab_id;
        run_backend(
            cx,
            backend,
            move |backend| async move {
                run_import(&backend, &connection_id, &statements, batch_size).await
            },
            move |this, summary: ImportSummary, cx| {
                let errors: Vec<SharedString> = summary
                    .errors
                    .iter()
                    .map(|(batch, reply)| {
                        SharedString::from(i18n::tv(
                            "csvImport.batchError",
                            &[
                                ("batch", batch.to_string()),
                                ("error", AppView::reply_error(reply)),
                            ],
                        ))
                    })
                    .collect();
                this.result = Some((summary.inserted, errors));
                this.step = Step::Done;
                if summary.inserted > 0 {
                    let _ = app.update(cx, |view, cx| view.load_table(tab_id, cx));
                }
                cx.notify();
            },
        );
    }

    fn statement_count(&self) -> usize {
        build_statements(
            self.driver,
            &self.schema,
            &self.table,
            &self.columns,
            &self.data,
            &self.mapping,
        )
        .len()
    }

    fn render_upload(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .id("csv-dropzone")
            .items_center()
            .gap_3()
            .py_8()
            .border_1()
            .border_dashed()
            .rounded_md()
            .cursor_pointer()
            .child(div().text_color(muted).child(i18n::t("csvImport.dropHere")))
            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx)))
    }

    fn render_mapping(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let preview: Vec<_> = self.data.rows.iter().take(5).collect();
        let preview_count = preview.len();
        let header_row = h_flex()
            .gap_2()
            .children(self.data.headers.iter().map(|header| {
                div()
                    .w(px(140.))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .font_weight(FontWeight::MEDIUM)
                    .child(header.clone())
            }));
        let preview_rows = preview.into_iter().map(|row| {
            h_flex()
                .gap_2()
                .children((0..self.data.headers.len()).map(|ix| {
                    div()
                        .w(px(140.))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(row.get(ix).cloned().unwrap_or_default())
                }))
        });

        let mapping_rows = self.data.headers.iter().enumerate().map(|(ix, header)| {
            let type_text = match &self.mapping[ix] {
                Some(name) => self
                    .columns
                    .iter()
                    .find(|column| &column.column_name == name)
                    .map(|column| column.data_type.clone())
                    .unwrap_or_default(),
                None => String::new(),
            };
            let picker = match self.selects.get(ix) {
                Some(select) => Select::new(select).small().into_any_element(),
                None => div().into_any_element(),
            };
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .w(px(200.))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .font_family("monospace")
                        .child(header.clone()),
                )
                .child(div().w(px(220.)).flex_shrink_0().child(picker))
                .child(div().text_xs().text_color(muted).child(type_text))
        });

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().font_family("monospace").child(self.file_name.clone()))
                    .child(div().text_xs().text_color(muted).child(i18n::tp(
                        "csvImport.rowsDetected",
                        self.data.rows.len() as f64,
                        &[],
                    )))
                    .child(div().flex_1())
                    .child(
                        Button::new("csv-change-file")
                            .ghost()
                            .xsmall()
                            .label(i18n::t("csvImport.changeFile"))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
                    ),
            )
            .child(
                div()
                    .id("csv-mapping")
                    .max_h(px(240.))
                    .overflow_y_scrollbar()
                    .child(v_flex().gap_2().children(mapping_rows.collect::<Vec<_>>())),
            )
            .when(!self.data.rows.is_empty(), |el| {
                el.child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().text_color(muted).child(i18n::tp(
                            "csvImport.previewTitle",
                            preview_count as f64,
                            &[],
                        )))
                        .child(
                            div()
                                .id("csv-preview")
                                .overflow_x_scrollbar()
                                .child(v_flex().gap_1().child(header_row).children(preview_rows)),
                        ),
                )
            })
            .child(self.render_batch_controls(cx))
    }

    fn render_batch_controls(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let size = self.batch_size;
        let statements = self.statement_count();
        h_flex()
            .gap_3()
            .items_center()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(i18n::t("csvImport.batchSize")),
            )
            .child(
                Button::new("csv-batch-size")
                    .outline()
                    .small()
                    .label(i18n::tv(
                        "csvImport.rowsPerTransaction",
                        &[("count", size.to_string())],
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let next = BATCH_SIZES
                            .iter()
                            .position(|size| *size == this.batch_size)
                            .map(|ix| BATCH_SIZES[(ix + 1) % BATCH_SIZES.len()])
                            .unwrap_or(BATCH_SIZES[0]);
                        this.batch_size = next;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(div().text_sm().text_color(muted).child(i18n::tp(
                "csvImport.statementsWillRun",
                statements as f64,
                &[],
            )))
    }

    fn render_result(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let (inserted, errors) = self.result.clone().unwrap_or_default();
        let ok = errors.is_empty();
        let summary = if ok {
            i18n::tp("csvImport.successInserted", inserted as f64, &[])
        } else {
            i18n::tv(
                "csvImport.partialInserted",
                &[
                    ("rows", i18n::tp("common.rows", inserted as f64, &[])),
                    ("failed", errors.len().to_string()),
                ],
            )
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(if ok { muted } else { danger })
                    .child(summary),
            )
            .when(!errors.is_empty(), |el| {
                el.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(danger)
                                .child(i18n::t("csvImport.errors")),
                        )
                        .children(
                            errors
                                .into_iter()
                                .map(|message| div().text_xs().text_color(danger).child(message)),
                        ),
                )
            })
    }
}

impl Render for CsvImportForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.step == Step::Map {
            self.ensure_selects(window, cx);
        }
        let danger = cx.theme().danger;
        let body = match self.step {
            Step::Upload => self.render_upload(cx).into_any_element(),
            Step::Map => self.render_mapping(cx).into_any_element(),
            Step::Importing => h_flex()
                .py_8()
                .justify_center()
                .gap_2()
                .child(i18n::t("csvImport.importing"))
                .into_any_element(),
            Step::Done => self.render_result(cx).into_any_element(),
        };

        let importing = self.step == Step::Importing;
        let footer = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("csv-cancel")
                    .ghost()
                    .label(if self.step == Step::Done {
                        i18n::t("common.close")
                    } else {
                        i18n::t("common.cancel")
                    })
                    .disabled(importing)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .when(self.step == Step::Map, |row| {
                let count = self.statement_count();
                row.child(
                    Button::new("csv-import")
                        .primary()
                        .label(i18n::tp("csvImport.importButton", count as f64, &[]))
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.start_import(cx))),
                )
            });

        v_flex()
            .gap_3()
            .w_full()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("csvImport.description")),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(div().text_sm().text_color(danger).child(error))
            })
            .child(body)
            .child(footer)
    }
}

impl AppView {
    /// Opens the CSV import dialog for a SQL table tab. Staged cell edits block
    /// it, because the reload after the import would drop them.
    pub fn open_csv_import(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.block_on_pending_edits(tab_id, cx) {
            return;
        }
        let target = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => super::add_row::AddRowTarget {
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
        let title = i18n::tv(
            "csvImport.title",
            &[("table", format!("{}.{}", target.schema, target.table))],
        );
        let form = cx.new(|_| CsvImportForm::new(app, tab_id, backend, target, window));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(760.))
                .child(form.clone())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{CsvData, build_statements, initial_mapping, parse_csv};
    use crate::backend::db::Driver;
    use crate::domain::dialect;
    use crate::domain::sql_builders::ColumnInfo;

    fn column(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            column_name: name.to_string(),
            data_type: data_type.to_string(),
            is_nullable: "YES".to_string(),
            ..ColumnInfo::default()
        }
    }

    #[test]
    fn parse_reads_headers_and_rows_with_quotes_and_crlf() {
        let text = "name,note\r\n\"Ana, B\",\"say \"\"hi\"\"\"\r\n\r\n  Bo  ,plain\r\n";
        let data = parse_csv(text);
        assert_eq!(data.headers, vec!["name", "note"]);
        assert_eq!(
            data.rows,
            vec![
                vec!["Ana, B".to_string(), "say \"hi\"".to_string()],
                vec!["Bo".to_string(), "plain".to_string()],
            ]
        );
    }

    #[test]
    fn parse_of_blank_text_has_no_headers() {
        assert_eq!(parse_csv("\n  \n"), CsvData::default());
    }

    #[test]
    fn headers_map_to_columns_ignoring_case() {
        let columns = vec![column("Name", "text"), column("age", "integer")];
        let headers = vec!["NAME".to_string(), "Age".to_string(), "extra".to_string()];
        assert_eq!(
            initial_mapping(&headers, &columns),
            vec![Some("Name".to_string()), Some("age".to_string()), None]
        );
    }

    #[test]
    fn statements_insert_mapped_columns_with_typed_values() {
        let columns = vec![column("name", "text"), column("age", "integer")];
        let data = CsvData {
            headers: vec!["name".to_string(), "age".to_string()],
            rows: vec![
                vec!["Ana".to_string(), "7".to_string()],
                vec!["Bo".to_string(), String::new()],
            ],
        };
        let mapping = vec![Some("name".to_string()), Some("age".to_string())];
        let statements = build_statements(
            Driver::Postgres,
            "public",
            "users",
            &columns,
            &data,
            &mapping,
        );
        assert_eq!(statements.len(), 2);
        assert_eq!(
            statements[0],
            r#"INSERT INTO "public"."users" ("name", "age") VALUES ('Ana', 7);"#
        );
        assert_eq!(
            statements[1],
            r#"INSERT INTO "public"."users" ("name", "age") VALUES ('Bo', NULL);"#
        );
    }

    #[test]
    fn unmapped_csv_columns_are_skipped() {
        let columns = vec![column("name", "text"), column("age", "integer")];
        let data = CsvData {
            headers: vec!["name".to_string(), "ignored".to_string()],
            rows: vec![vec!["Ana".to_string(), "x".to_string()]],
        };
        let mapping = vec![Some("name".to_string()), None];
        let statements = build_statements(
            Driver::Postgres,
            "public",
            "users",
            &columns,
            &data,
            &mapping,
        );
        assert_eq!(
            statements,
            vec![r#"INSERT INTO "public"."users" ("name") VALUES ('Ana');"#.to_string()]
        );
    }

    #[test]
    fn no_mapped_columns_means_no_statements() {
        let columns = vec![column("name", "text")];
        let data = CsvData {
            headers: vec!["name".to_string()],
            rows: vec![vec!["Ana".to_string()]],
        };
        let mapping = vec![None];
        assert!(
            build_statements(
                Driver::Postgres,
                "public",
                "users",
                &columns,
                &data,
                &mapping
            )
            .is_empty()
        );
    }

    #[test]
    fn unmapped_uuid_key_gets_a_generated_value() {
        let mut id = column("id", "character varying");
        id.is_nullable = "NO".to_string();
        id.character_maximum_length = Some(36);
        let columns = vec![id, column("name", "text")];
        let data = CsvData {
            headers: vec!["name".to_string()],
            rows: vec![vec!["Ana".to_string()]],
        };
        let mapping = vec![Some("name".to_string())];
        let statements = build_statements(
            Driver::Postgres,
            "public",
            "users",
            &columns,
            &data,
            &mapping,
        );
        let expected = format!(
            r#"INSERT INTO "public"."users" ("name", "id") VALUES ('Ana', {});"#,
            dialect::uuid_expr(Driver::Postgres)
        );
        assert_eq!(statements, vec![expected]);
    }
}
