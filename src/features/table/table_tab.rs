//! Table tab: paged data preview of one table with a quick filter, header sorting,
//! inline cell editing, row delete, and the add-row and CSV-import dialogs (in
//! their own modules). Port of `TableTab.svelte` / `DataExplorer.svelte`.

use crate::app::explorer::SourceRequest;
use crate::app::{AppView, TabBody, run_backend};
use crate::core::engine::{redis_driver, redis_edit};
use crate::core::export::{FileFormat, rows_to_csv, rows_to_json, rows_to_xlsx};
use crate::core::format::display_text;
use crate::core::grid_filter::shown_only;
use crate::core::model::driver::Driver;
use crate::core::model::query::Field;
use crate::core::model::workspace::{DeleteHistoryEntry, now_millis};
use crate::core::service::{self, ExportRows, PreviewRequest};
use crate::core::snapshot;
use crate::core::sql::pg_objects::{Kind, dependency_report};
use crate::core::sql::quote::{
    quote_ident, quote_qualified, string_literal, supports_ilike, text_cast,
};
use crate::core::sql::sql_builders::{
    ColumnInfo, FieldRef, FilterGroup, FilterRule, JoinConfig, build_delete_sql,
    build_filter_groups_sql, build_joins_clause, build_row_updates,
};
use crate::core::storage::prefs;
use crate::features::table::add_row::columns_from_reply;
use crate::features::table::redis_keys::{self, KeyDialog};
use crate::features::table::seed::insert_script;
use crate::i18n;
use crate::ui;
use crate::ui::grid::{
    RowsDelegate, TableLink, copy_bar, fields_from_reply, primary_key_names, rows_from_reply,
};
use crate::ui::grid_tools::GridTools;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;

pub const PAGE_SIZE: i64 = 100;

pub struct TableTab {
    pub connection_id: String,
    pub schema: String,
    pub table: String,
    pub page: i64,
    pub total: Option<i64>,
    pub loading: bool,
    pub error: Option<SharedString>,
    pub filter: Entity<InputState>,
    pub grid: Entity<TableState<RowsDelegate>>,
    /// Hides columns and filters the loaded rows, on screen only.
    pub grid_tools: Entity<GridTools>,
    /// Filter text the current page was loaded with.
    pub applied_filter: String,
    pub driver: Driver,
    /// Column metadata (SQL tables only), read for the add-row form.
    pub columns: Vec<ColumnInfo>,
    /// Advanced filter groups and how they combine ("AND" or "OR").
    pub filter_groups: Vec<FilterGroup>,
    pub filter_outer: String,
    /// Joins of the advanced filter. While any join is set, inline edits and
    /// row deletes are off, as in the Svelte version.
    pub joins: Vec<JoinConfig>,
    /// Columns of each joined table, keyed by table name, read on load.
    pub joined_columns: HashMap<String, Vec<ColumnInfo>>,
    /// The query behind the page on screen, which an export runs without one.
    pub request: Option<PreviewRequest>,
    /// The type and expiry of the key a Redis table shows, for its header.
    pub key_info: Option<redis_driver::KeyInfo>,
    _filter_events: Subscription,
}

impl TableTab {
    pub fn new(
        id: u64,
        connection_id: String,
        schema: String,
        table: String,
        driver: Driver,
        window: &mut Window,
        cx: &mut Context<AppView>,
    ) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::t("data.filterPlaceholder")));
        let filter_events = cx.subscribe_in(
            &filter,
            window,
            move |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.apply_table_filter(id, cx);
                }
                // The Apply button shows while the text differs from the applied one.
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        let mut delegate = RowsDelegate::new(Vec::new(), Vec::new());
        let app = cx.weak_entity();
        delegate.link = Some(TableLink {
            delete: Rc::new({
                let app = app.clone();
                move |row, window, cx| {
                    let _ = app.update(cx, |view, cx| view.delete_table_row(id, row, window, cx));
                }
            }),
            follow: Rc::new({
                let app = app.clone();
                move |row, col, window, cx| {
                    let _ = app.update(cx, |view, cx| {
                        view.follow_reference(id, row, col, window, cx)
                    });
                }
            }),
            sorted: Rc::new(move |cx| {
                let _ = app.update(cx, |view, cx| view.table_sort_changed(id, cx));
            }),
        });
        let grid = cx.new(|cx| TableState::new(delegate, window, cx));
        let grid_tools = cx.new(|_| GridTools::new(grid.clone()));
        Self {
            connection_id,
            schema,
            table,
            page: 0,
            total: None,
            loading: false,
            error: None,
            filter,
            grid,
            grid_tools,
            applied_filter: String::new(),
            driver,
            columns: Vec::new(),
            filter_groups: Vec::new(),
            filter_outer: "AND".to_string(),
            joins: Vec::new(),
            joined_columns: HashMap::new(),
            request: None,
            key_info: None,
            _filter_events: filter_events,
        }
    }

    pub fn render(&self, id: u64, cx: &mut Context<AppView>) -> impl IntoElement {
        let page_count = match self.total {
            Some(total) => ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1),
            None => 1,
        };
        let has_prev = self.page > 0;
        let has_next = self.page + 1 < page_count;
        let label = match self.total {
            Some(total) => i18n::tv(
                "data.pageInfo",
                &[
                    ("page", (self.page + 1).to_string()),
                    ("pages", page_count.to_string()),
                    ("total", crate::ui::numbers::count_text(total)),
                ],
            ),
            None => String::new(),
        };

        let (pending, editable, has_fields, redis_addable) = {
            let delegate = self.grid.read(cx).delegate();
            let names: Vec<&str> = delegate
                .fields
                .iter()
                .map(|field| field.name.as_str())
                .collect();
            (
                delegate.edits.len(),
                delegate.editable(),
                !delegate.fields.is_empty(),
                self.driver == Driver::Redis
                    && redis_edit::shape_of_columns(&names).is_some_and(|shape| shape.takes_rows()),
            )
        };
        let picked_rows = {
            let delegate = self.grid.read(cx).delegate();
            delegate
                .picked
                .map(|block| {
                    block
                        .rows()
                        .filter(|row| *row < delegate.rows.len())
                        .count()
                })
                .unwrap_or(0)
        };
        let can_add_row = (self.driver.is_sql() && has_fields) || redis_addable;
        let active_rules: usize = self
            .filter_groups
            .iter()
            .map(|group| {
                group
                    .rules
                    .iter()
                    .filter(|rule| !rule.column.is_empty())
                    .count()
            })
            .sum();
        let advanced_label = if active_rules + self.joins.len() > 0 {
            format!(
                "{} ({})",
                i18n::t("data.advancedFilter"),
                active_rules + self.joins.len()
            )
        } else {
            i18n::t("data.advancedFilter")
        };
        let has_joins = !self.joins.is_empty();
        let edit_controls = if pending > 0 {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_nowrap()
                        .child(i18n::tp("data.pending", pending as f64, &[])),
                )
                .child(
                    Button::new(("edit-undo", id))
                        .ghost()
                        .small()
                        .label(i18n::t("data.undoChange"))
                        .on_click(cx.listener(move |this, _, _, cx| this.undo_table_edit(id, cx))),
                )
                .child(
                    Button::new(("edit-revert", id))
                        .ghost()
                        .small()
                        .label(i18n::t("data.revert"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.revert_table_edits(id, cx)),
                        ),
                )
                .child(
                    Button::new(("edit-apply", id))
                        .primary()
                        .small()
                        .label(i18n::t("data.applyChanges"))
                        .disabled(self.loading)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_apply_dialog(id, window, cx)
                        })),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let (has_sensitive, masked) = {
            let delegate = self.grid.read(cx).delegate();
            (delegate.has_sensitive(), delegate.masked)
        };
        let app = cx.entity();
        let export = Button::new(("table-export", id))
            .outline()
            .small()
            .icon(ui::icon(IconName::Download))
            .label(i18n::t("classic.export"))
            .dropdown_menu(move |menu, _, _| {
                menu.item(ui::menu_item(
                    &app,
                    i18n::t("result.exportCsv"),
                    move |this, _, cx| this.export_table(id, true, cx),
                ))
                .item(ui::menu_item(
                    &app,
                    i18n::t("result.exportJson"),
                    move |this, _, cx| this.export_table(id, false, cx),
                ))
                .item(ui::menu_item(
                    &app,
                    i18n::t("result.exportXlsx"),
                    move |this, _, cx| this.export_table_xlsx(id, cx),
                ))
            });
        let app = cx.entity();
        let loading = self.loading;
        let postgres = self.driver == Driver::Postgres;
        let show_create_here = matches!(self.driver, Driver::Postgres | Driver::MySql);
        let (connection, schema, table) = (
            self.connection_id.clone(),
            self.schema.clone(),
            self.table.clone(),
        );
        let more = Button::new(("table-more", id))
            .ghost()
            .small()
            .icon(ui::icon(IconName::Ellipsis))
            .disabled(loading)
            .dropdown_menu(move |menu, _, _| {
                // Rename stays the second entry; Show CREATE follows it.
                let menu = menu
                    .item(ui::menu_item(
                        &app,
                        i18n::t("data.importCsv"),
                        move |this, window, cx| this.open_csv_import(id, window, cx),
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("table.renameColumn"),
                        move |this, window, cx| this.open_rename_column_dialog(id, window, cx),
                    ));
                let menu = if show_create_here {
                    menu.item(ui::menu_item(
                        &app,
                        i18n::t("table.showCreate"),
                        move |this, window, cx| this.show_create(id, window, cx),
                    ))
                } else {
                    menu
                };
                let menu = if postgres {
                    let target = (connection.clone(), schema.clone(), table.clone());
                    let grant_target = target.clone();
                    let impact_target = target.clone();
                    let policy_target = target.clone();
                    let rls_target = target.clone();
                    let partition_target = target.clone();
                    let owner_target = target.clone();
                    let dependency_target = target.clone();
                    let (connection, schema, table) = target.clone();
                    menu.item(ui::menu_item(
                        &app,
                        i18n::t("pg.alterTable"),
                        move |this, window, cx| {
                            let (connection, schema, table) = target.clone();
                            this.open_alter_form(connection, schema, table, window, cx)
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("impact.title"),
                        move |this, window, cx| {
                            let (connection, schema, table) = impact_target.clone();
                            this.open_impact(connection, schema, table, window, cx)
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("pg.privileges"),
                        move |this, window, cx| {
                            let (connection, schema, table) = grant_target.clone();
                            this.open_grant_form(connection, schema, table, window, cx)
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("pgobj.policy"),
                        move |this, window, cx| {
                            let (connection, schema, table) = policy_target.clone();
                            this.open_object_form(
                                connection,
                                Some(Kind::Policy),
                                vec![("schema", schema), ("table", table)],
                                window,
                                cx,
                            )
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("pgobj.rls"),
                        move |this, window, cx| {
                            let (connection, schema, table) = rls_target.clone();
                            this.open_object_form(
                                connection,
                                Some(Kind::RowLevelSecurity),
                                vec![("schema", schema), ("table", table)],
                                window,
                                cx,
                            )
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("pgobj.partition"),
                        move |this, window, cx| {
                            let (connection, schema, table) = partition_target.clone();
                            this.open_object_form(
                                connection,
                                Some(Kind::Partition),
                                vec![("schema", schema), ("parent", table)],
                                window,
                                cx,
                            )
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("pgobj.changeOwner"),
                        move |this, window, cx| {
                            let (connection, schema, table) = owner_target.clone();
                            this.open_object_form(
                                connection,
                                None,
                                vec![
                                    ("action", "owner".to_string()),
                                    ("type", "TABLE".to_string()),
                                    ("schema", schema),
                                    ("name", table),
                                ],
                                window,
                                cx,
                            )
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("pgobj.dependencies"),
                        move |this, window, cx| {
                            let (connection, schema, table) = dependency_target.clone();
                            let relation = quote_qualified(
                                Driver::Postgres,
                                &[schema.as_str(), table.as_str()],
                            );
                            this.new_query_tab_on(
                                connection,
                                Some(dependency_report(&relation)),
                                window,
                                cx,
                            )
                        },
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::t("admin.newIndex"),
                        move |this, window, cx| {
                            this.open_index_form(
                                connection.clone(),
                                schema.clone(),
                                table.clone(),
                                window,
                                cx,
                            )
                        },
                    ))
                } else {
                    menu
                };
                menu.separator()
                    .item(ui::menu_item(
                        &app,
                        i18n::tv("data.seed", &[("count", "10".to_string())]),
                        move |this, window, cx| this.seed_table(id, 10, window, cx),
                    ))
                    .item(ui::menu_item(
                        &app,
                        i18n::tv("data.seed", &[("count", "100".to_string())]),
                        move |this, window, cx| this.seed_table(id, 100, window, cx),
                    ))
            });

        let key_summary = if self.driver == Driver::Redis {
            self.key_info.as_ref().map(redis_keys::summary)
        } else {
            None
        };
        let header = h_flex()
            .gap_2()
            .items_center()
            .flex_wrap()
            .flex_shrink_0()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} /", self.schema)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.table.clone()),
                    ),
            )
            .when_some(key_summary, |row, summary| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_nowrap()
                        .child(summary),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new(("page-prev", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChevronLeft))
                    .disabled(!has_prev || self.loading)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.change_table_page(id, -1, cx)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(
                Button::new(("page-next", id))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChevronRight))
                    .disabled(!has_next || self.loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.change_table_page(id, 1, cx))),
            )
            .when(has_sensitive, |row| {
                row.child(
                    Button::new(("table-mask", id))
                        .ghost()
                        .small()
                        .icon(ui::icon(IconName::EyeOff))
                        .label(i18n::t("data.mask"))
                        .selected(masked)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_mask(id, cx))),
                )
            })
            .child(export);

        // Enter applies the filter, so its button shows only while there is a
        // change to apply.
        let filter_pending = self.filter.read(cx).value().as_ref() != self.applied_filter.as_str();
        let toolbar = h_flex()
            .gap_2()
            .items_center()
            .flex_wrap()
            .flex_shrink_0()
            .child(
                div()
                    .w(px(280.))
                    .flex_shrink_0()
                    .child(Input::new(&self.filter).small().cleanable(true)),
            )
            .when(filter_pending, |row| {
                row.child(
                    Button::new(("filter-apply", id))
                        .outline()
                        .small()
                        .label(i18n::t("data.applyFilter"))
                        .disabled(self.loading)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.apply_table_filter(id, cx)),
                        ),
                )
            })
            .when(editable && picked_rows > 0, |row| {
                row.child(
                    Button::new(("table-delete-picked", id))
                        .danger()
                        .outline()
                        .small()
                        .icon(ui::icon(IconName::Trash))
                        .label(i18n::tv(
                            "data.deleteSelected",
                            &[("count", picked_rows.to_string())],
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_picked_rows(id, window, cx);
                        })),
                )
            })
            .when(self.driver == Driver::MongoDb, |row| {
                let (connection, schema, collection) = (
                    self.connection_id.clone(),
                    self.schema.clone(),
                    self.table.clone(),
                );
                row.child(
                    Button::new(("table-mongo", id))
                        .ghost()
                        .small()
                        .icon(ui::icon(IconName::Blocks))
                        .label(i18n::t("mongo.tools"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_mongo_tools(
                                connection.clone(),
                                schema.clone(),
                                collection.clone(),
                                window,
                                cx,
                            )
                        })),
                )
            })
            .when(self.driver.is_sql(), |row| {
                row.child(
                    Button::new(("table-filter", id))
                        .ghost()
                        .small()
                        .icon(ui::icon(IconName::ListFilter))
                        .label(advanced_label)
                        .disabled(self.loading)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_filter_dialog(id, window, cx)
                        })),
                )
            })
            .when(has_joins, |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(i18n::t("data.joinsCallout")),
                )
            })
            .child(div().flex_1())
            .when(self.driver == Driver::Redis, |row| {
                row.child(
                    Button::new(("redis-ttl", id))
                        .outline()
                        .small()
                        .label(i18n::t("redis.setTtl"))
                        .disabled(loading)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_key_dialog(id, KeyDialog::Ttl, window, cx)
                        })),
                )
                .child(
                    Button::new(("redis-rename", id))
                        .outline()
                        .small()
                        .label(i18n::t("common.rename"))
                        .disabled(loading)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_key_dialog(id, KeyDialog::Rename, window, cx)
                        })),
                )
                .child(
                    Button::new(("redis-delete", id))
                        .outline()
                        .small()
                        .danger()
                        .label(i18n::t("redis.deleteKey"))
                        .disabled(loading)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_key_dialog(id, KeyDialog::Delete, window, cx)
                        })),
                )
            })
            .child(edit_controls)
            .when(can_add_row, |row| {
                row.child(
                    Button::new(("table-add-row", id))
                        .outline()
                        .small()
                        .icon(ui::icon(IconName::Plus))
                        .label(i18n::t("data.addRow"))
                        .disabled(self.loading)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_add_row(id, window, cx)
                        })),
                )
                .child(more)
            });

        let error = self
            .error
            .as_ref()
            .map(|error| div().text_color(cx.theme().danger).child(error.clone()));

        let hint = if self.error.is_some() || !has_fields {
            String::new()
        } else if editable {
            i18n::t("data.nullHint")
        } else {
            i18n::t("data.noPkCallout")
        };

        let target = if self.driver == Driver::MySql {
            quote_ident(self.driver, &self.table)
        } else {
            quote_qualified(self.driver, &[&self.schema, &self.table])
        };

        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .child(header)
            .child(toolbar)
            .children(error)
            .child(self.grid_tools.clone())
            .child(copy_bar(&self.grid, self.driver, target, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        this.table_key(id, event, cx);
                    }))
                    .child(DataTable::new(&self.grid).stripe(true).bordered(true)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(hint),
            )
    }
}

impl AppView {
    /// Opens a script of made-up rows for the table, to be read and run.
    fn seed_table(
        &mut self,
        tab_id: u64,
        rows: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        if view.columns.is_empty() {
            self.set_status(i18n::t("addRow.noColumns"));
            cx.notify();
            return;
        }
        let script = insert_script(
            view.driver,
            &view.schema,
            &view.table,
            &view.columns,
            rows,
            now_millis() as u32,
        );
        let connection = view.connection_id.clone();
        self.new_query_tab_on(connection, Some(script), window, cx);
    }

    /// Hides or shows personal data in a tab's grid.
    /// Shows the `CREATE TABLE` of a table in a dialog, with a copy button.
    pub(crate) fn show_create(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((connection_id, driver, schema, table)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| match &tab.body {
                TabBody::Table(table) => Some((
                    table.connection_id.clone(),
                    table.driver,
                    table.schema.clone(),
                    table.table.clone(),
                )),
                _ => None,
            })
        else {
            return;
        };
        self.show_source(
            SourceRequest {
                connection_id,
                driver,
                kind: "table".to_string(),
                schema,
                table: String::new(),
                name: table,
            },
            window,
            cx,
        );
    }

    pub(crate) fn toggle_mask(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(grid) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| match &tab.body {
                TabBody::Query(query) => Some(query.grid.clone()),
                TabBody::Table(table) => Some(table.grid.clone()),
                TabBody::Diagnostics(_) | TabBody::ErDiagram(_) | TabBody::Debugger(_) => None,
            })
        else {
            return;
        };
        grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.masked = !delegate.masked;
            cx.notify();
        });
        cx.notify();
    }
}

/// Builds `(expr1 ILIKE '%term%' OR expr2 ILIKE …)` over quoted column
/// expressions, or `None` when the term or the list is empty.
pub fn quick_filter_expr(driver: Driver, expressions: &[String], term: &str) -> Option<String> {
    let term = term.trim();
    if term.is_empty() || expressions.is_empty() {
        return None;
    }
    let escaped = term
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = string_literal(driver, &format!("%{escaped}%"));
    let operator = if supports_ilike(driver) {
        "ILIKE"
    } else {
        "LIKE"
    };
    let parts: Vec<String> = expressions
        .iter()
        .map(|expression| format!("{} {operator} {pattern}", text_cast(driver, expression)))
        .collect();
    Some(format!("({})", parts.join(" OR ")))
}

impl AppView {
    /// Loads the current page (and the total row count) of a table tab.
    ///
    /// For SQL tables it first reads the key and column metadata, because the
    /// quick filter, the advanced filter and the joins all need column names.
    /// With joins active, columns are qualified as `table.column`, the select
    /// list names every joined column, and inline edits are switched off.
    pub fn load_table(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let (
            connection_id,
            schema,
            table,
            page,
            filter_text,
            quick_columns,
            sort,
            groups,
            outer,
            joins,
        ) = {
            let Some(TabBody::Table(view)) = self
                .tabs
                .iter_mut()
                .find(|tab| tab.id == tab_id)
                .map(|tab| &mut tab.body)
            else {
                return;
            };
            view.loading = true;
            let columns: Vec<String> = view
                .grid
                .read(cx)
                .delegate()
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect();
            let filter_text = view.filter.read(cx).value().to_string();
            let sort = view.grid.read(cx).delegate().sort.clone();
            (
                view.connection_id.clone(),
                view.schema.clone(),
                view.table.clone(),
                view.page,
                filter_text,
                columns,
                sort,
                view.filter_groups.clone(),
                view.filter_outer.clone(),
                view.joins.clone(),
            )
        };
        let driver = self.table_driver(&connection_id);
        let is_sql = driver.is_sql();
        let is_redis = driver == Driver::Redis;
        let joins: Vec<JoinConfig> = joins
            .into_iter()
            .filter(|join| !join.table.is_empty() && !join.target_column.is_empty())
            .collect();
        let applied_filter = filter_text.clone();
        let status_schema = schema.clone();
        let status_table = table.clone();
        let target = connection_id.clone();
        cx.notify();
        if is_redis {
            self.load_key_info(tab_id, cx);
        }

        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let keys = if is_sql || is_redis {
                    service::schema_primary_keys(&backend, &target, &schema, &table).await
                } else {
                    Value::Null
                };
                let main_columns = if is_sql {
                    service::schema_columns(&backend, &target, &schema, &table).await
                } else {
                    Value::Null
                };
                let main_info = columns_from_reply(&main_columns);
                let mut joined: Vec<(String, Vec<ColumnInfo>)> = Vec::new();
                if is_sql {
                    for join in &joins {
                        let reply =
                            service::schema_columns(&backend, &target, &join.schema, &join.table)
                                .await;
                        joined.push((join.table.clone(), columns_from_reply(&reply)));
                    }
                }
                let joins_active = is_sql && !joins.is_empty();

                // Quick filter: plain names, or `table.column` once joins exist.
                let quick_expressions: Vec<String> = if !is_sql {
                    quick_columns
                        .iter()
                        .map(|name| quote_ident(driver, name))
                        .collect()
                } else {
                    main_info
                        .iter()
                        .map(|column| {
                            if joins_active {
                                quote_qualified(
                                    driver,
                                    &[table.as_str(), column.column_name.as_str()],
                                )
                            } else {
                                quote_ident(driver, &column.column_name)
                            }
                        })
                        .collect()
                };
                let mut where_parts: Vec<String> = Vec::new();
                if let Some(quick) = quick_filter_expr(driver, &quick_expressions, &filter_text) {
                    where_parts.push(quick);
                }

                // Advanced filter: rule columns match the names the dialog offers.
                if is_sql && !groups.is_empty() {
                    let mut all_columns: Vec<ColumnInfo> = main_info
                        .iter()
                        .map(|column| {
                            let mut column = column.clone();
                            if joins_active {
                                column.column_name = format!("{table}.{}", column.column_name);
                            }
                            column
                        })
                        .collect();
                    for (name, columns) in &joined {
                        all_columns.extend(columns.iter().map(|column| ColumnInfo {
                            column_name: format!("{name}.{}", column.column_name),
                            ..column.clone()
                        }));
                    }
                    let advanced =
                        build_filter_groups_sql(driver, &groups, &outer, &all_columns, None);
                    if let Some(sql) = advanced {
                        where_parts.push(format!("({sql})"));
                    }
                }
                let where_clause = (!where_parts.is_empty()).then(|| where_parts.join(" AND "));
                let join_clause =
                    joins_active.then(|| build_joins_clause(driver, &joins, &schema, &table));

                let select_fields = joins_active.then(|| {
                    let mut fields: Vec<String> = main_info
                        .iter()
                        .map(|column| format!("{table}.{}", column.column_name))
                        .collect();
                    for (name, columns) in &joined {
                        fields.extend(
                            columns
                                .iter()
                                .map(|column| format!("{name}.{}", column.column_name)),
                        );
                    }
                    fields
                });

                let request = PreviewRequest {
                    schema: schema.clone(),
                    table: table.clone(),
                    limit: Some(PAGE_SIZE),
                    offset: Some(page * PAGE_SIZE),
                    where_clause: where_clause.clone(),
                    order_by: sort.as_ref().map(|sort| sort.column.clone()),
                    order_dir: sort.as_ref().map(|sort| {
                        if sort.descending {
                            "DESC".to_string()
                        } else {
                            "ASC".to_string()
                        }
                    }),
                    select_fields,
                    join_clause: join_clause.clone(),
                    // `ctid` stands in for a missing key when editing; ordering
                    // by it would sort the whole table for every page.
                    tie_breakers: primary_key_names(&keys)
                        .into_iter()
                        .filter(|key| key != "ctid")
                        .map(|key| match joins_active {
                            true => format!("{table}.{key}"),
                            false => key,
                        })
                        .collect(),
                };
                let preview = service::schema_preview(&backend, &target, &request).await;
                let count = service::schema_count(
                    &backend,
                    &target,
                    &schema,
                    &table,
                    where_clause.as_deref(),
                    join_clause.as_deref(),
                )
                .await;
                let references = match joins_active {
                    true => Vec::new(),
                    false => {
                        snapshot::foreign_keys(&backend, &target, driver, &schema, &table).await
                    }
                };
                (
                    preview,
                    count,
                    keys,
                    main_columns,
                    joined,
                    references,
                    request,
                )
            },
            move |this, (preview, count, keys, columns, joined, references, request), cx| {
                let joins_active = !joined.is_empty();
                let ok = preview["ok"].as_bool() == Some(true);
                let total = count["total"].as_i64();
                let error = if ok {
                    None
                } else {
                    Some(SharedString::from(Self::reply_error(&preview)))
                };
                if let Some(TabBody::Table(view)) = this
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == tab_id)
                    .map(|tab| &mut tab.body)
                {
                    view.loading = false;
                    view.error = error.clone();
                    view.applied_filter = applied_filter.clone();
                    view.total = total;
                    view.columns = columns_from_reply(&columns);
                    view.joined_columns = joined.into_iter().collect();
                    view.request = ok.then_some(request);
                    if ok {
                        let fields = fields_from_reply(&preview);
                        let rows = rows_from_reply(&preview);
                        view.grid.update(cx, |grid, cx| {
                            let delegate = grid.delegate_mut();
                            delegate.set_fields(fields);
                            delegate.load_rows(rows);
                            delegate.references = references
                                .into_iter()
                                .map(|key| (key.column.clone(), key))
                                .collect();
                            delegate.redis = is_redis;
                            delegate.primary_keys = if joins_active {
                                Vec::new()
                            } else {
                                primary_key_names(&keys)
                            };
                            grid.refresh(cx);
                        });
                    }
                }
                match error {
                    Some(message) => this.set_status(message),
                    None => this.set_status(format!(
                        "{status_schema}.{status_table} · {}",
                        total.unwrap_or(0)
                    )),
                }
                cx.notify();
            },
        );
    }

    /// Paging and filtering would drop staged edits, so they wait until the
    /// user applies or reverts them. Returns true when the request must wait.
    pub(crate) fn block_on_pending_edits(&mut self, tab_id: u64, cx: &mut Context<Self>) -> bool {
        let pending = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => view.grid.read(cx).delegate().edits.len(),
            _ => 0,
        };
        if pending > 0 {
            self.set_status(i18n::t("data.applyFirst"));
            cx.notify();
        }
        pending > 0
    }

    /// Opens the row a foreign-key cell points to, in the referenced table
    /// filtered down to it.
    pub fn follow_reference(
        &mut self,
        tab_id: u64,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| {
                let TabBody::Table(view) = &tab.body else {
                    return None;
                };
                let delegate = view.grid.read(cx).delegate();
                let name = &delegate.fields.get(column)?.name;
                let key = delegate.references.get(name)?.clone();
                let value = delegate.rows.get(row)?.get(name)?;
                (!value.is_null()).then(|| (view.connection_id.clone(), key, display_text(value)))
            });
        let Some((connection_id, key, value)) = found else {
            return;
        };
        let existing = self.tabs.iter().find_map(|tab| match &tab.body {
            TabBody::Table(view)
                if view.connection_id == connection_id
                    && view.schema == key.ref_schema
                    && view.table == key.ref_table =>
            {
                Some(tab.id)
            }
            _ => None,
        });
        let target = match existing {
            Some(id) if self.block_on_pending_edits(id, cx) => return,
            Some(id) => {
                self.active_tab = Some(id);
                id
            }
            None => {
                self.add_table_tab(
                    connection_id,
                    key.ref_schema.clone(),
                    key.ref_table.clone(),
                    window,
                    cx,
                );
                let Some(id) = self.active_tab else {
                    return;
                };
                id
            }
        };
        if let Some(TabBody::Table(view)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == target)
            .map(|tab| &mut tab.body)
        {
            view.page = 0;
            view.filter_groups = vec![FilterGroup {
                id: "reference".to_string(),
                conjunction: "AND".to_string(),
                rules: vec![FilterRule {
                    id: "reference".to_string(),
                    column: key.ref_column,
                    operator: "=".to_string(),
                    value,
                }],
            }];
            view.filter_outer = "AND".to_string();
            view.filter
                .update(cx, |filter, cx| filter.set_value("", window, cx));
        }
        self.load_table(target, cx);
        cx.notify();
    }

    pub fn apply_table_filter(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if self.block_on_pending_edits(tab_id, cx) {
            return;
        }
        if let Some(TabBody::Table(view)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            view.page = 0;
        }
        self.load_table(tab_id, cx);
    }

    pub fn change_table_page(&mut self, tab_id: u64, delta: i64, cx: &mut Context<Self>) {
        if self.block_on_pending_edits(tab_id, cx) {
            return;
        }
        let moved = match self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            Some(TabBody::Table(view)) if view.page + delta >= 0 => {
                view.page += delta;
                true
            }
            _ => false,
        };
        if moved {
            self.load_table(tab_id, cx);
        }
    }

    /// Writes every row the tab's filter, sort and joins select. `false` where
    /// there is no SQL to run, and the rows on screen are all there is to save.
    fn export_whole_table(
        &mut self,
        tab_id: u64,
        format: FileFormat,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return false;
        };
        let Some(request) = view.request.clone().filter(|_| view.driver.is_sql()) else {
            return false;
        };
        let (connection, table) = (view.connection_id.clone(), view.table.clone());
        // The file holds the rows and columns the grid shows now: its column
        // filters, its text filter and its hidden columns all apply.
        let shown = view.grid.read(cx).delegate().view();
        let target = connection.clone();
        // The export counts the rows the request selects, for its progress bar.
        let counted = request.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::schema_export_sql(&backend, &target, &request).await },
            move |this, reply, cx| match reply["sql"].as_str() {
                Some(sql) => {
                    let rows = ExportRows::table(sql, counted).with_view(shown);
                    this.export_all(connection, rows, &table, format, cx);
                }
                None => {
                    this.set_status(Self::reply_error(&reply));
                    cx.notify();
                }
            },
        );
        true
    }

    fn export_table(&mut self, tab_id: u64, csv: bool, cx: &mut Context<Self>) {
        let format = match csv {
            true => FileFormat::Csv,
            false => FileFormat::Json,
        };
        if self.export_whole_table(tab_id, format, cx) {
            return;
        }
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let table = view.table.clone();
        let (content, file) = {
            let delegate = view.grid.read(cx).delegate();
            let names: Vec<String> = delegate
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect();
            if csv {
                (rows_to_csv(&delegate.rows, &names), format!("{table}.csv"))
            } else {
                (
                    rows_to_json(&shown_only(&delegate.rows, &names)),
                    format!("{table}.json"),
                )
            }
        };
        self.save_text_file(&file, content, cx);
    }

    fn export_table_xlsx(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if self.export_whole_table(tab_id, FileFormat::Xlsx, cx) {
            return;
        }
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let file = format!("{}.xlsx", view.table);
        let delegate = view.grid.read(cx).delegate();
        let names: Vec<String> = delegate.fields.iter().map(|f| f.name.clone()).collect();
        match rows_to_xlsx(&delegate.rows, &names) {
            Ok(bytes) => self.save_file(&file, bytes, cx),
            Err(error) => {
                self.set_status(error);
                cx.notify();
            }
        }
    }

    /// Drops every staged change on the tab's grid.
    pub fn revert_table_edits(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            view.grid.update(cx, |grid, cx| {
                grid.delegate_mut().clear_edits();
                grid.refresh(cx);
            });
        }
        cx.notify();
    }

    /// Reloads the first page after a header click changed the sort. Staged
    /// edits are keyed by primary key, so they survive the reload.
    pub fn table_sort_changed(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        else {
            return;
        };
        view.page = 0;
        self.load_table(tab_id, cx);
    }

    /// Builds the DELETE for one row and opens it in a new query tab, where the
    /// user runs it.
    pub fn delete_table_row(
        &mut self,
        tab_id: u64,
        row_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_table_rows(tab_id, vec![row_ix], window, cx);
    }

    /// Builds the DELETEs for several rows in one transaction and opens them in
    /// a new query tab, where the user runs them. Each deleted row is kept in
    /// the delete history so it can be restored later.
    pub fn delete_table_rows(
        &mut self,
        tab_id: u64,
        row_ixs: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let (rows, primary_keys, fields) = {
            let delegate = view.grid.read(cx).delegate();
            let rows: Vec<serde_json::Map<String, Value>> = row_ixs
                .iter()
                .filter_map(|ix| delegate.rows.get(*ix).cloned())
                .collect();
            (rows, delegate.primary_keys.clone(), delegate.fields.clone())
        };
        if rows.is_empty() {
            return;
        }
        let schema = view.schema.clone();
        let table = view.table.clone();
        let connection_id = view.connection_id.clone();
        let driver = view.driver;
        let key_ttl = view.key_info.as_ref().map(|info| info.ttl_ms);

        let field_refs: Vec<FieldRef<'_>> = fields
            .iter()
            .map(|field| FieldRef {
                name: &field.name,
                data_type_id: field.oid as i32,
            })
            .collect();
        let commands = rows
            .iter()
            .map(|row| build_delete_sql(driver, &schema, &table, row, &primary_keys, &field_refs))
            .collect::<Result<Vec<String>, String>>();
        let commands = match commands {
            Ok(commands) => commands,
            Err(error) => {
                self.set_status(error);
                cx.notify();
                return;
            }
        };
        let sql = if driver == Driver::Redis {
            // The console runs these commands; the first line selects the key's database.
            match redis_driver::parse_schema(&schema) {
                Ok(db) => redis_edit::statement(db, &commands),
                Err(error) => {
                    self.set_status(error);
                    cx.notify();
                    return;
                }
            }
        } else {
            let deletes: String = commands
                .iter()
                .map(|command| format!("{command};\n"))
                .collect();
            let comment = i18n::tv(
                "sqlComments.deleteRow",
                &[("table", format!("{schema}.{table}"))],
            );
            format!("-- {comment}\nBEGIN;\n{deletes}COMMIT;")
        };

        let deleted_at = now_millis();
        // A SQL row is always recorded, and rolls back with an INSERT. A Redis row is
        // recorded only when `restore_commands` can put it back: its rollback runs them.
        let restores: Vec<Option<Vec<String>>> = if driver == Driver::Redis {
            let primary = primary_keys.first().map(String::as_str).unwrap_or_default();
            rows.iter()
                .map(|row| {
                    redis_edit::restore_commands(&table, primary, row, key_ttl)
                        .ok()
                        .flatten()
                })
                .collect()
        } else {
            rows.iter().map(|_| Some(Vec::new())).collect()
        };
        let entries: Vec<DeleteHistoryEntry> = rows
            .into_iter()
            .zip(restores)
            .enumerate()
            .filter_map(|(ix, (row, restore))| {
                Some(DeleteHistoryEntry {
                    id: format!("del-{deleted_at}-{tab_id}-{ix}"),
                    schema: schema.clone(),
                    table: table.clone(),
                    row,
                    primary_keys: primary_keys.clone(),
                    fields: fields
                        .iter()
                        .map(|field| Field {
                            name: field.name.clone(),
                            data_type_id: field.oid as i32,
                        })
                        .collect(),
                    deleted_at,
                    connection_id: connection_id.clone(),
                    sql_used: sql.clone(),
                    restore: restore?,
                })
            })
            .collect();
        for entry in entries {
            prefs::push_delete_history(&self.backend.store, entry);
        }
        self.new_query_tab_on(connection_id, Some(sql), window, cx);
    }

    /// Deletes the rows under the picked cells.
    pub(crate) fn delete_picked_rows(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows: Vec<usize> = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => view
                .grid
                .read(cx)
                .delegate()
                .picked
                .map(|block| block.rows().collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        self.delete_table_rows(tab_id, rows, window, cx);
    }

    /// Undoes the last change to a cell of a table tab.
    pub fn undo_table_edit(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        if let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            view.grid.update(cx, |grid, cx| {
                grid.delegate_mut().undo_last();
                grid.refresh(cx);
            });
        }
        cx.notify();
    }

    /// Ctrl/Cmd+Z undoes the last change to a cell. Ctrl/Cmd+V pastes the
    /// clipboard, as a spreadsheet copies it, from the picked cell. Both wait
    /// while a cell editor is open, so the editor keeps its own keys.
    pub(crate) fn table_key(&mut self, tab_id: u64, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        if !(modifiers.platform || modifiers.control) || modifiers.shift || modifiers.alt {
            return;
        }
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            return;
        };
        let grid = view.grid.clone();
        let (editable, editing) = {
            let delegate = grid.read(cx).delegate();
            (delegate.editable(), delegate.is_editing())
        };
        if !editable || editing {
            return;
        }
        match event.keystroke.key.as_str() {
            "z" => {
                grid.update(cx, |grid, cx| {
                    grid.delegate_mut().undo_last();
                    grid.refresh(cx);
                });
                cx.stop_propagation();
                cx.notify();
            }
            "v" => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    return;
                };
                let Some((row, col)) = grid.read(cx).delegate().picked.map(|block| block.from)
                else {
                    self.set_status(i18n::t("data.pasteNeedsCell"));
                    cx.notify();
                    return;
                };
                let staged = grid.update(cx, |grid, cx| {
                    let staged = grid.delegate_mut().paste(row, col, &text);
                    grid.refresh(cx);
                    staged
                });
                self.set_status(i18n::tv("data.pasted", &[("count", staged.to_string())]));
                cx.stop_propagation();
                cx.notify();
            }
            _ => {}
        }
    }

    /// Shows the SQL that applying the staged changes runs, and runs it on confirmation.
    pub fn open_apply_dialog(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let statements = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => {
                let delegate = view.grid.read(cx).delegate();
                build_row_updates(
                    self.table_driver(&view.connection_id),
                    &view.schema,
                    &view.table,
                    &delegate.edits,
                    &delegate.primary_keys,
                )
            }
            _ => Ok(Vec::new()),
        };
        let statements = match statements {
            Ok(statements) => statements,
            Err(error) => {
                self.set_status(error);
                cx.notify();
                return;
            }
        };
        if statements.is_empty() {
            self.set_status(i18n::t("data.editDisabled"));
            cx.notify();
            return;
        }
        let app = cx.weak_entity();
        let title = i18n::t("data.applyChanges");
        let preview_label = i18n::t("data.sqlPreview");
        let cancel_label = i18n::t("common.cancel");
        let confirm_label = i18n::t("common.saveChanges");
        window.open_dialog(cx, move |dialog, _, cx| {
            let lines: Vec<_> = statements
                .iter()
                .map(|sql| div().font_family(ui::MONO).text_sm().child(sql.clone()))
                .collect();
            let confirm_app = app.clone();
            let confirm_statements = statements.clone();
            dialog.title(title.clone()).width(px(720.)).child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(preview_label.clone()),
                    )
                    .child(
                        div()
                            .id("apply-sql")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_1().children(lines)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("apply-cancel")
                                    .ghost()
                                    .label(cancel_label.clone())
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("apply-confirm")
                                    .primary()
                                    .label(confirm_label.clone())
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let statements = confirm_statements.clone();
                                        confirm_app
                                            .update(cx, |this, cx| {
                                                this.run_table_edits(tab_id, statements, cx)
                                            })
                                            .ok();
                                    }),
                            ),
                    ),
            )
        });
    }

    /// Writes the staged changes in one transaction, then reloads the page.
    /// On failure the staged changes are kept so the user can correct them.
    pub fn run_table_edits(
        &mut self,
        tab_id: u64,
        statements: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let connection_id = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => view.connection_id.clone(),
            _ => return,
        };
        if let Some(TabBody::Table(view)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            view.loading = true;
        }
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::query_transaction(&backend, &connection_id, &statements).await
            },
            move |this, reply, cx| {
                if reply["ok"].as_bool() == Some(true) {
                    if let Some(TabBody::Table(view)) = this
                        .tabs
                        .iter()
                        .find(|tab| tab.id == tab_id)
                        .map(|tab| &tab.body)
                    {
                        view.grid.update(cx, |grid, cx| {
                            grid.delegate_mut().clear_edits();
                            grid.refresh(cx);
                        });
                    }
                    this.load_table(tab_id, cx);
                } else {
                    let message = Self::reply_error(&reply);
                    this.set_status(format!("{}: {message}", i18n::t("data.transactionFailed")));
                    if let Some(TabBody::Table(view)) = this
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.id == tab_id)
                        .map(|tab| &mut tab.body)
                    {
                        view.loading = false;
                    }
                    cx.notify();
                }
            },
        );
    }
}
