//! Query tab: SQL editor, run/explain, result grid or plan, export and history.
//! Port of `QueryTab.svelte`, `ResultView.svelte` and `QueryPlanVisualizer.svelte`.

use crate::app::{AppView, TabBody, run_backend};
use crate::core::export::{FileFormat, rows_to_csv, rows_to_json, rows_to_xlsx};
use crate::core::grid_filter::shown_only;
use crate::core::model::driver::Driver;
use crate::core::model::workspace::{QueryHistoryEntry, now_millis};
use crate::core::service;
use crate::core::storage::prefs;
use crate::features::connections::connection_fix::copy_button;
use crate::features::query::chart_view::{ChartChoice, ChartTarget, render_chart};
use crate::features::query::completion;
use crate::features::query::fix::{Fix, FixState, fix_button, render_fix};
use crate::features::query::history::HistoryPanel;
use crate::features::query::plan_view::render_plan;
use crate::features::query::result_stats::{ColumnStats, column_stats, to_markdown};
use crate::features::query::sql_format::format_sql;
use crate::i18n;
use crate::ui;
use crate::ui::grid::{
    GridField, RowsDelegate, copy_bar as grid_copy_bar, fields_from_reply, rows_from_reply,
};
use crate::ui::grid_tools::GridTools;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};

/// The rows of one statement, kept while another's are on screen.
pub struct ResultSet {
    pub fields: Vec<GridField>,
    pub rows: Vec<Map<String, Value>>,
    pub message: SharedString,
    pub statement: String,
    /// Whether the database has rows past those loaded.
    pub more: bool,
    /// The key columns the rows were ordered by so that pages do not overlap.
    pub ordered_by: Option<SharedString>,
}

impl ResultSet {
    fn from_reply(reply: &Value) -> ResultSet {
        let row_count = reply["rowCount"].as_u64().unwrap_or(0);
        let elapsed = reply["elapsedMs"].as_u64().unwrap_or(0);
        let command = reply["command"].as_str().unwrap_or("");
        let more = reply["more"].as_bool() == Some(true);
        let count = match more {
            true => format!("{row_count}+"),
            false => row_count.to_string(),
        };
        let message = match command {
            "" => format!("{count} · {elapsed} ms"),
            _ => format!("{command} · {count} · {elapsed} ms"),
        };
        ResultSet {
            fields: fields_from_reply(reply),
            rows: rows_from_reply(reply),
            message: message.into(),
            statement: reply["statement"].as_str().unwrap_or("").to_string(),
            more,
            ordered_by: reply["orderedBy"].as_array().map(|columns| {
                let names: Vec<&str> = columns.iter().filter_map(Value::as_str).collect();
                names.join(", ").into()
            }),
        }
    }
}

pub struct QueryTab {
    pub connection_id: String,
    pub driver: Driver,
    pub history: HistoryPanel,
    pub editor: Entity<EditorState>,
    pub grid: Entity<TableState<RowsDelegate>>,
    /// Hides columns and filters the result's rows, on screen only.
    pub grid_tools: Entity<GridTools>,
    pub plan: Option<Value>,
    pub message: SharedString,
    pub error: Option<SharedString>,
    pub running: bool,
    pub show_stats: bool,
    /// The chart shown in place of the table, if any.
    pub chart: Option<ChartChoice>,
    /// One per statement of the last run; the grid holds the `shown` one.
    pub results: Vec<ResultSet>,
    pub shown: usize,
    /// The offer to fix the last run, when it failed, and what came of it.
    pub fix: Option<Fix>,
    /// Loads column names as the script starts naming tables.
    pub _editor_changes: Option<Subscription>,
    /// Filters the rows of the result grid.
    pub result_filter: Entity<InputState>,
    pub _result_filter: Option<Subscription>,
}

/// The highlighting of a query editor. MongoDB's shell reads as JavaScript;
/// gpui has no Redis grammar, and Bash colours its quoted arguments and
/// comments the way Redis commands read.
pub fn editor_language(driver: Driver) -> &'static str {
    match driver {
        Driver::MongoDb => "javascript",
        Driver::Redis => "bash",
        Driver::Postgres | Driver::MySql | Driver::DuckDb | Driver::Sqlite | Driver::ClickHouse => {
            "sql"
        }
    }
}

impl QueryTab {
    pub fn new(
        connection_id: String,
        driver: Driver,
        sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<AppView>,
    ) -> Self {
        let initial = sql.unwrap_or_else(|| i18n::t("tabs.starterSql"));
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(editor_language(driver))
                .default_value(initial)
        });
        let grid =
            cx.new(|cx| TableState::new(RowsDelegate::new(Vec::new(), Vec::new()), window, cx));
        let grid_tools = cx.new(|_| GridTools::new(grid.clone()));
        let result_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::t("query.filterResults")));
        let filter_events = cx.subscribe(&result_filter, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter_results(&input, cx);
            }
        });
        Self {
            connection_id,
            driver,
            history: HistoryPanel::new(window, cx),
            editor,
            grid,
            grid_tools,
            plan: None,
            message: SharedString::default(),
            error: None,
            running: false,
            show_stats: false,
            chart: None,
            fix: None,
            results: Vec::new(),
            shown: 0,
            _editor_changes: None,
            result_filter,
            _result_filter: Some(filter_events),
        }
    }

    /// Shows result `index` in the grid and returns its summary line.
    fn show_result(&mut self, index: usize, cx: &mut Context<AppView>) -> String {
        let Some(result) = self.results.get(index) else {
            return String::new();
        };
        let (fields, rows) = (result.fields.clone(), result.rows.clone());
        self.shown = index;
        self.message = result.message.clone();
        // A new result starts with every column shown and no filter.
        self.grid_tools.update(cx, |tools, cx| tools.reset(cx));
        self.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.set_fields(fields);
            delegate.load_rows(rows);
            grid.refresh(cx);
        });
        self.message.to_string()
    }

    pub fn editor_text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    /// The selected text, or else the statement the cursor is in. A script of
    /// a kind without statements to pick (MongoDB, Redis) runs whole.
    pub fn statement_to_run(&self, cx: &App) -> String {
        let editor = self.editor.read(cx);
        let text = editor.value().to_string();
        let range = editor.selected_range();
        if !range.is_empty() {
            return text.get(range).unwrap_or_default().to_string();
        }
        if !self.driver.is_sql() {
            return text;
        }
        crate::core::sql::split::statement_at(self.driver, &text, range.start).unwrap_or(text)
    }

    pub fn render(
        &self,
        id: u64,
        in_transaction: bool,
        read_only: bool,
        model: &str,
        cx: &mut Context<AppView>,
    ) -> impl IntoElement {
        let running = self.running;
        let is_sql = self.driver.is_sql();
        let has_rows = self.plan.is_none() && !self.grid.read(cx).delegate().fields.is_empty();
        let (has_sensitive, masked) = {
            let delegate = self.grid.read(cx).delegate();
            (delegate.has_sensitive(), delegate.masked)
        };
        let app = cx.entity();
        let export = Button::new(("export", id))
            .outline()
            .small()
            .icon(ui::icon(IconName::Download))
            .label(i18n::t("classic.export"))
            .disabled(!has_rows)
            .dropdown_menu(move |menu, _, _| {
                menu.item(ui::menu_item(
                    &app,
                    i18n::t("result.exportCsv"),
                    move |this, _, cx| this.export_tab(id, true, cx),
                ))
                .item(ui::menu_item(
                    &app,
                    i18n::t("result.exportJson"),
                    move |this, _, cx| this.export_tab(id, false, cx),
                ))
                .item(ui::menu_item(
                    &app,
                    i18n::t("result.exportXlsx"),
                    move |this, _, cx| this.export_tab_xlsx(id, cx),
                ))
                .separator()
                .item(ui::menu_item(
                    &app,
                    i18n::t("result.copyTsv"),
                    move |this, _, cx| this.copy_tab_tsv(id, cx),
                ))
                .item(ui::menu_item(
                    &app,
                    i18n::t("result.copyMarkdown"),
                    move |this, _, cx| this.copy_tab_markdown(id, cx),
                ))
            });
        // The shortcut is the run button's tooltip, so the bar has no hint text.
        let shortcut = if cfg!(target_os = "macos") {
            "Cmd + Enter"
        } else {
            "Ctrl + Enter"
        };
        // Editor actions on the left, and what the query does with its text.
        let toolbar = h_flex()
            .gap_2()
            .items_center()
            // Narrow windows cannot fit every button on one line.
            .flex_wrap()
            .flex_shrink_0()
            .child(
                Button::new(("run", id))
                    .primary()
                    .small()
                    .icon(ui::icon(IconName::Play))
                    .label(i18n::t("query.run"))
                    .tooltip(shortcut)
                    .loading(running)
                    .disabled(running)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let sql = this.tab_sql(id, cx);
                        this.request_run(id, sql, false, window, cx);
                    })),
            )
            .when(running, |toolbar| {
                toolbar.child(
                    Button::new(("cancel", id))
                        .outline()
                        .small()
                        .label(i18n::t("common.cancel"))
                        .on_click(cx.listener(move |this, _, _, cx| this.cancel_query(id, cx))),
                )
            })
            .child(
                Button::new(("explain", id))
                    .ghost()
                    .small()
                    .label(i18n::t("query.explain"))
                    .disabled(running)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let sql = this.tab_sql(id, cx);
                        this.request_run(id, sql, true, window, cx);
                    })),
            )
            .child(
                Button::new(("format", id))
                    .ghost()
                    .small()
                    .label(i18n::t("query.format"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.format_tab_sql(id, window, cx);
                    })),
            )
            // A read-only connection gives every statement its own transaction.
            .children((is_sql && !in_transaction && !read_only).then(|| {
                Button::new(("begin", id))
                    .ghost()
                    .small()
                    .label(i18n::t("transaction.begin"))
                    .disabled(running)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_query(id, "BEGIN".to_string(), false, cx);
                    }))
            }))
            .child(ui::divider(cx))
            .child(
                Button::new(("open-sql", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Folder))
                    .tooltip(i18n::t("query.openSql"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_sql_file(window, cx);
                    })),
            )
            .child(
                Button::new(("save-sql", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Save))
                    .tooltip(i18n::t("query.saveSql"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let sql = this.tab_sql(id, cx);
                        this.save_text_file("query.sql", sql, cx);
                    })),
            )
            .child(div().flex_1())
            .children(is_sql.then(|| {
                Button::new(("multi-env", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Server))
                    .label(i18n::t("multiEnv.button"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_multi_env(id, window, cx)),
                    )
            }))
            .child(
                Button::new(("history-toggle", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Clock))
                    .label(i18n::t("query.history"))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_history(id, cx))),
            );

        // What a result offers. These act on its rows, so they sit by the status line.
        let result_actions = h_flex()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .child(
                Button::new(("stats", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChartColumn))
                    .label(i18n::t("result.stats"))
                    .disabled(!has_rows)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_stats(id, cx))),
            )
            .child(
                Button::new(("chart", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChartPie))
                    .label(i18n::t("chart.title"))
                    .selected(self.chart.is_some())
                    .disabled(!has_rows)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_chart(id, cx))),
            )
            .when(has_sensitive, |row| {
                row.child(
                    Button::new(("mask", id))
                        .ghost()
                        .small()
                        .icon(ui::icon(IconName::EyeOff))
                        .label(i18n::t("data.mask"))
                        .selected(masked)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_mask(id, cx))),
                )
            })
            .child(export);

        let offered = self
            .fix
            .as_ref()
            .is_some_and(|fix| matches!(fix.state, FixState::Offered));
        let fix = self
            .fix
            .as_ref()
            .and_then(|fix| render_fix(id, self.driver, fix, model, cx));
        let status = match &self.error {
            Some(error) => h_flex()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                )
                .child(copy_button(("query-error-copy", id), error.to_string()))
                .when(offered, |row| row.child(fix_button(id, cx))),
            None => div()
                .text_color(cx.theme().muted_foreground)
                .child(self.message.clone()),
        };

        // The status on the left, what the result offers on the right.
        let status_row = h_flex()
            .w_full()
            .gap_3()
            .items_center()
            .justify_between()
            .child(div().flex_1().min_w_0().child(status))
            .child(result_actions);

        let stats = (self.show_stats && self.plan.is_none()).then(|| {
            let delegate = self.grid.read(cx).delegate();
            let lines: Vec<String> = delegate
                .fields
                .iter()
                .map(|field| stats_line(&field.name, &column_stats(&delegate.rows, &field.name)))
                .collect();
            v_flex()
                .id("stats-scroll")
                .max_h(px(140.))
                .overflow_y_scroll()
                .text_xs()
                .font_family(ui::MONO)
                .text_color(cx.theme().muted_foreground)
                .children(lines.into_iter().map(|line| div().child(line)))
        });

        // Before a run, and after a script without columns, say so instead of
        // drawing an empty table.
        let result = match &self.plan {
            Some(plan) => render_plan(plan, cx).into_any_element(),
            None if !has_rows => {
                let text = if self.message.is_empty() {
                    i18n::t("classic.runHint")
                } else {
                    self.message.to_string()
                };
                ui::placeholder(text, cx)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_lg()
                    .into_any_element()
            }
            None => match self.chart {
                Some(choice) => {
                    let delegate = self.grid.read(cx).delegate();
                    let columns: Vec<String> =
                        delegate.fields.iter().map(|f| f.name.clone()).collect();
                    let rows = delegate.visible_rows();
                    render_chart(ChartTarget::Tab(id), choice, &columns, &rows, cx)
                        .into_any_element()
                }
                None => v_flex()
                    .size_full()
                    .child(
                        h_flex().px_2().py_1().child(
                            div()
                                .w(px(260.))
                                .child(Input::new(&self.result_filter).small()),
                        ),
                    )
                    .child(self.grid_tools.clone())
                    .child(grid_copy_bar(
                        &self.grid,
                        self.driver,
                        "table_name".into(),
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(DataTable::new(&self.grid).stripe(true).bordered(true)),
                    )
                    .into_any_element(),
            },
        };

        let transaction = in_transaction.then(|| {
            let end = |label: &'static str, statement: &'static str| {
                Button::new((label, id))
                    .small()
                    .label(i18n::t(label))
                    .disabled(running)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_query(id, statement.to_string(), false, cx);
                    }))
            };
            let commit = end("transaction.commit", "COMMIT").primary();
            let rollback = end("transaction.rollback", "ROLLBACK").outline();
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .text_sm()
                .child(div().flex_1().child(i18n::t("transaction.open")))
                .child(commit)
                .child(rollback)
        });

        let strip = (self.results.len() > 1 && self.plan.is_none()).then(|| {
            h_flex()
                .gap_1()
                .flex_wrap()
                .flex_shrink_0()
                .children((0..self.results.len()).map(|index| {
                    let label = i18n::tv("result.set", &[("n", (index + 1).to_string())]);
                    let button = Button::new(("result-set", index)).xsmall().label(label);
                    let button = match index == self.shown {
                        true => button.primary(),
                        false => button.ghost(),
                    };
                    button.on_click(
                        cx.listener(move |this, _, _, cx| this.select_result(id, index, cx)),
                    )
                }))
        });
        let more = self
            .results
            .get(self.shown)
            .filter(|result| (result.more || result.ordered_by.is_some()) && self.plan.is_none())
            .map(|result| {
                let mut notes = Vec::new();
                if result.more {
                    notes.push(i18n::tv(
                        "result.partial",
                        &[("count", result.rows.len().to_string())],
                    ));
                }
                if let Some(key) = &result.ordered_by {
                    notes.push(i18n::tv("result.orderedBy", &[("key", key.to_string())]));
                }
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(notes.join(" ")),
                    )
                    .when(result.more, |row| {
                        row.child(
                            Button::new(("load-more", id))
                                .xsmall()
                                .outline()
                                .label(i18n::t("result.loadMore"))
                                .disabled(running)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.load_more(id, cx)),
                                ),
                        )
                    })
            });

        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .child(completion::accept_on_tab(
                self.editor.clone(),
                Editor::new(&self.editor).h(px(190.)),
            ))
            .child(toolbar)
            .children(transaction)
            .child(status_row)
            .children(fix)
            .children(stats)
            .children(strip)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap_2()
                    .child(div().flex_1().min_w_0().min_h_0().child(result))
                    .when(self.history.open, |row| {
                        row.child(
                            div()
                                .w(px(420.))
                                .flex_shrink_0()
                                .min_h_0()
                                .child(self.history.render(id, is_sql, cx)),
                        )
                    }),
            )
            .children(more)
    }
}

impl AppView {
    pub fn format_tab_sql(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TabBody::Query(query)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let formatted = format_sql(&query.editor_text(cx));
        let editor = query.editor.clone();
        editor.update(cx, |editor, cx| editor.set_value(formatted, window, cx));
    }

    fn set_tab_running(&mut self, tab_id: u64, running: bool) {
        if let Some(TabBody::Query(query)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            query.running = running;
        }
    }

    /// Runs the SQL of a query tab, or its EXPLAIN plan when `explain` is set.
    pub fn run_query(&mut self, tab_id: u64, sql: String, explain: bool, cx: &mut Context<Self>) {
        let Some(connection_id) = self.tab_connection(tab_id) else {
            return;
        };
        if sql.trim().is_empty() {
            return;
        }
        if let Some(query) = self.query_tab_mut(tab_id) {
            query.chart = None;
            query.fix = None;
        }
        self.set_tab_running(tab_id, true);
        self.set_status(i18n::t("query.running"));
        cx.notify();

        let session = self.session_for_tab(tab_id, &connection_id);
        let target = session.clone();
        let statement = sql.clone();
        let run_key = run_key(tab_id);
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                if let Some(refused) =
                    service::backup::before_run(&backend, &run_key, &target, &statement).await
                {
                    return refused;
                }
                match explain {
                    true => {
                        service::run_cancellable(&backend, &run_key, &target, &statement, true)
                            .await
                    }
                    false => {
                        service::script_cancellable(&backend, &run_key, &target, &statement).await
                    }
                }
            },
            move |this, reply, cx| this.apply_query_reply(tab_id, session, sql, explain, reply, cx),
        );
    }

    /// Opens a .sql file in a new query tab on the active connection.
    pub fn open_sql_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection_id) = self.active_connection.clone() else {
            self.set_status(i18n::t("messages.noActiveConnection"));
            cx.notify();
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                match std::fs::read_to_string(&path) {
                    Ok(sql) => this.new_query_tab_on(connection_id, Some(sql), window, cx),
                    Err(error) => {
                        this.set_status(i18n::tv(
                            "query.openFailed",
                            &[("error", error.to_string())],
                        ));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Shows only the rows of the result grid that contain the filter text.
    fn filter_results(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let text = input.read(cx).value().to_string();
        for tab in &self.tabs {
            if let TabBody::Query(query) = &tab.body
                && query.result_filter == *input
            {
                query.grid.update(cx, |grid, cx| {
                    grid.delegate_mut().set_filter(text.clone());
                    grid.refresh(cx);
                });
            }
        }
        cx.notify();
    }

    /// The session a tab's statements run on: its own for PostgreSQL and
    /// MySQL, so that tabs do not wait for, or join the transaction of, one
    /// another. Other drivers share the connection's session.
    pub fn session_for_tab(&self, tab_id: u64, connection_id: &str) -> String {
        let driver = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| match &tab.body {
                TabBody::Query(query) => Some(query.driver),
                _ => None,
            });
        match driver {
            Some(Driver::Postgres | Driver::MySql) => service::tab_session(connection_id, tab_id),
            _ => connection_id.to_string(),
        }
    }

    /// Stops waiting for the query of a tab; its reply then arrives as "Query canceled".
    pub fn cancel_query(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let key = run_key(tab_id);
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_cancel(&backend, &key).await },
            |_, _, _| {},
        );
    }

    fn apply_query_reply(
        &mut self,
        tab_id: u64,
        session: String,
        sql: String,
        explain: bool,
        reply: Value,
        cx: &mut Context<Self>,
    ) {
        // The history belongs to the connection, whichever session ran it.
        let connection_id = service::connection_of(&session).to_string();
        match reply["inTransaction"].as_bool() {
            Some(true) => self.transactions.insert(session.clone()),
            Some(false) => self.transactions.remove(&session),
            // A canceled run says nothing about the state.
            None => false,
        };
        let ok = reply["ok"].as_bool() == Some(true);
        let error = (!ok).then(|| Self::reply_error(&reply));
        let mut summary = String::new();

        if let Some(TabBody::Query(query)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            query.running = false;
            // A new outcome: what was asked about the last one is moot.
            let transaction = matches!(sql.as_str(), "BEGIN" | "COMMIT" | "ROLLBACK");
            query.fix = (!ok && query.driver.is_sql() && !transaction)
                .then(|| Fix::offered(&sql, reply["error"].as_str().unwrap_or("")))
                .flatten();
            if ok && explain {
                query.plan = Some(reply["plan"].clone());
                query.error = None;
                query.message = SharedString::from("EXPLAIN");
                summary = "EXPLAIN".to_string();
            } else if ok && matches!(sql.as_str(), "BEGIN" | "COMMIT" | "ROLLBACK") {
                // Ending or starting a transaction leaves the rows on screen.
                query.error = None;
                query.message = sql.clone().into();
                summary = sql.clone();
            } else if ok {
                let results: Vec<ResultSet> = reply["results"]
                    .as_array()
                    .map(|items| items.iter().map(ResultSet::from_reply).collect())
                    .unwrap_or_default();
                // The last that has rows to show, as a script's answer.
                let shown = results
                    .iter()
                    .rposition(|result| !result.fields.is_empty())
                    .unwrap_or(results.len().saturating_sub(1));
                query.plan = None;
                query.error = None;
                query.results = results;
                summary = query.show_result(shown, cx);
            } else {
                query.error = error.clone().map(SharedString::from);
            }
        }

        // Failed runs are kept too: they are what one comes back to fix.
        // The transaction buttons' statements are not worth keeping.
        if !explain && !matches!(sql.as_str(), "BEGIN" | "COMMIT" | "ROLLBACK") {
            let ts = now_millis();
            prefs::push_query_history(
                &self.backend.store,
                QueryHistoryEntry {
                    id: format!("{ts}-{tab_id}"),
                    sql,
                    ts,
                    connection_id,
                    pinned: false,
                    failed: !ok,
                    duration_ms: reply["elapsedMs"].as_u64(),
                },
            );
        }
        match error {
            Some(message) => self.set_status(message),
            None => self.set_status(summary),
        }
        cx.notify();
    }

    /// Puts another statement's result on screen.
    pub fn select_result(&mut self, tab_id: u64, index: usize, cx: &mut Context<Self>) {
        if let Some(query) = self.query_tab_mut(tab_id) {
            query.chart = None;
            let summary = query.show_result(index, cx);
            self.set_status(summary);
            cx.notify();
        }
    }

    /// Appends the next page of the result on screen.
    pub fn load_more(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(query) = self.query_tab_mut(tab_id) else {
            return;
        };
        let index = query.shown;
        let Some(result) = query.results.get(index).filter(|result| result.more) else {
            return;
        };
        let (statement, offset) = (result.statement.clone(), result.rows.len());
        let connection = query.connection_id.clone();
        query.running = true;
        cx.notify();
        let sent = statement.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::query_page(&backend, &connection, &sent, offset).await
            },
            move |this, reply, cx| {
                let error =
                    (reply["ok"].as_bool() != Some(true)).then(|| Self::reply_error(&reply));
                let Some(query) = this.query_tab_mut(tab_id) else {
                    return;
                };
                query.running = false;
                // The script may have been run again meanwhile.
                let result = query
                    .results
                    .get_mut(index)
                    .filter(|result| result.statement == statement && result.rows.len() == offset);
                if let Some(result) = result {
                    match error {
                        Some(error) => query.error = Some(error.into()),
                        None => {
                            result.rows.extend(rows_from_reply(&reply));
                            result.more = reply["more"].as_bool() == Some(true);
                            let plus = if result.more { "+" } else { "" };
                            result.message = format!("{}{plus}", result.rows.len()).into();
                            if query.shown == index {
                                query.show_result(index, cx);
                            }
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// Writes every row of the result on screen, running its statement again,
    /// when the grid holds only the first of them.
    fn export_whole_result(
        &mut self,
        tab_id: u64,
        format: FileFormat,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(query) = self.query_tab_mut(tab_id) else {
            return false;
        };
        let Some(result) = query
            .results
            .get(query.shown)
            .filter(|result| result.more && query.plan.is_none())
        else {
            return false;
        };
        let (connection, statement) = (query.connection_id.clone(), result.statement.clone());
        // The file holds the rows and columns the grid shows now.
        let shown = query.grid.read(cx).delegate().view();
        // The file follows the grid's masking, as a copy does.
        let masked = query.grid.read(cx).delegate().masked;
        let rows = service::ExportRows::query(statement)
            .with_view(shown)
            .with_masking(masked);
        self.export_all(connection, rows, "query-result", format, cx);
        true
    }

    pub(crate) fn export_tab(&mut self, tab_id: u64, csv: bool, cx: &mut Context<Self>) {
        let format = match csv {
            true => FileFormat::Csv,
            false => FileFormat::Json,
        };
        if self.export_whole_result(tab_id, format, cx) {
            return;
        }
        let Some(TabBody::Query(query)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let (content, file) = {
            let delegate = query.grid.read(cx).delegate();
            let names: Vec<String> = delegate
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect();
            // The rows as the grid shows them, masked when masking is on.
            let rows = delegate.visible_rows();
            if csv {
                (rows_to_csv(&rows, &names), "query-result.csv")
            } else {
                (
                    rows_to_json(&shown_only(&rows, &names)),
                    "query-result.json",
                )
            }
        };
        self.save_text_file(file, content, cx);
    }

    fn export_tab_xlsx(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if self.export_whole_result(tab_id, FileFormat::Xlsx, cx) {
            return;
        }
        let Some(grid) = self.query_tab_mut(tab_id).map(|query| query.grid.clone()) else {
            return;
        };
        let delegate = grid.read(cx).delegate();
        let names: Vec<String> = delegate.fields.iter().map(|f| f.name.clone()).collect();
        let rows = delegate.visible_rows();
        match rows_to_xlsx(&rows, &names) {
            Ok(bytes) => self.save_file("query-result.xlsx", bytes, cx),
            Err(error) => {
                self.set_status(error);
                cx.notify();
            }
        }
    }

    fn copy_tab_tsv(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(TabBody::Query(query)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let text = {
            let delegate = query.grid.read(cx).delegate();
            let names: Vec<String> = delegate
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect();
            let mut lines = vec![names.join("\t")];
            for row in &delegate.rows {
                let cells: Vec<String> = names
                    .iter()
                    .map(|name| {
                        crate::core::format::display_text(row.get(name).unwrap_or(&Value::Null))
                    })
                    .collect();
                lines.push(cells.join("\t"));
            }
            lines.join("\n")
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status(i18n::t("result.copied"));
        cx.notify();
    }

    pub(crate) fn query_tab_mut(&mut self, tab_id: u64) -> Option<&mut QueryTab> {
        self.tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| match &mut tab.body {
                TabBody::Query(query) => Some(query),
                _ => None,
            })
    }

    fn toggle_stats(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(query) = self.query_tab_mut(tab_id) {
            query.show_stats = !query.show_stats;
            cx.notify();
        }
    }

    fn copy_tab_markdown(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(grid) = self.query_tab_mut(tab_id).map(|query| query.grid.clone()) else {
            return;
        };
        let delegate = grid.read(cx).delegate();
        let columns: Vec<String> = delegate.fields.iter().map(|f| f.name.clone()).collect();
        let text = to_markdown(&columns, &delegate.rows, 100);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status(i18n::t("result.copied"));
        cx.notify();
    }
}

fn run_key(tab_id: u64) -> String {
    format!("tab-{tab_id}")
}

fn stats_line(name: &str, stats: &ColumnStats) -> String {
    let counts = format!("{name}: n {} · nulls {}", stats.total, stats.nulls);
    match stats.numeric {
        Some((min, max, sum, avg)) => {
            format!("{counts} · min {min} · max {max} · avg {avg} · sum {sum}")
        }
        None => counts,
    }
}
