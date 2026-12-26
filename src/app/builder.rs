//! Point-and-click `SELECT` builder. The script opens in a query tab; nothing
//! runs from here.

use super::{AppView, run_backend, ui};
use crate::backend::db::Driver;
use crate::backend::service::{self, Backend};
use crate::domain::query_builder::{
    AGGREGATES, Column, Filter, JOIN_KINDS, Join, OPERATORS, Pick, Spec, Table,
};
use crate::i18n;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;

struct FilterRow {
    key: u64,
    column: Column,
    operator: &'static str,
    value: Entity<InputState>,
    _events: Subscription,
}

pub struct QueryBuilder {
    app: WeakEntity<AppView>,
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    /// Every table of the connection, as (schema, name).
    available: Vec<(String, String)>,
    columns: HashMap<(String, String), Vec<String>>,
    spec: Spec,
    filters: Vec<FilterRow>,
    limit: Entity<InputState>,
    next_key: u64,
    _limit_events: Subscription,
}

/// A button whose menu picks one of `options`.
fn chooser(
    id: impl Into<ElementId>,
    label: String,
    options: Vec<String>,
    this: &Entity<QueryBuilder>,
    pick: impl Fn(&mut QueryBuilder, usize, &mut Context<QueryBuilder>) + 'static,
) -> impl IntoElement {
    let this = this.clone();
    let pick = std::rc::Rc::new(pick);
    Button::new(id)
        .outline()
        .small()
        .label(label)
        .dropdown_menu(move |menu, _, _| {
            options.iter().enumerate().fold(
                menu.scrollable(true).max_h(px(320.)),
                |menu, (index, option)| {
                    let (this, pick) = (this.clone(), pick.clone());
                    menu.item(
                        PopupMenuItem::new(option.clone()).on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                pick(this, index, cx);
                                cx.notify();
                            });
                        }),
                    )
                },
            )
        })
}

fn heading(text: String, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// Every table of the connection, as (schema, name).
async fn all_tables(backend: &Backend, connection_id: &str) -> Vec<(String, String)> {
    let mut tables = Vec::new();
    let schemas = service::schema_schemas(backend, connection_id).await;
    for schema in schemas["rows"].as_array().into_iter().flatten() {
        let Some(schema) = schema.as_str() else {
            continue;
        };
        let reply = service::schema_tables(backend, connection_id, schema).await;
        for row in reply["rows"].as_array().into_iter().flatten() {
            if let Some(table) = row["table_name"].as_str() {
                tables.push((schema.to_string(), table.to_string()));
            }
        }
    }
    tables
}

impl QueryBuilder {
    fn table_columns(&self, index: usize) -> &[String] {
        let table = &self.spec.tables[index];
        self.columns
            .get(&(table.schema.clone(), table.name.clone()))
            .map_or(&[], Vec::as_slice)
    }

    /// The columns of the first `tables` tables, with their menu labels.
    fn choices(&self, tables: usize) -> (Vec<String>, Vec<Column>) {
        let mut labels = Vec::new();
        let mut columns = Vec::new();
        for table in 0..tables {
            for name in self.table_columns(table) {
                labels.push(self.label(&Column {
                    table,
                    name: name.clone(),
                }));
                columns.push(Column {
                    table,
                    name: name.clone(),
                });
            }
        }
        (labels, columns)
    }

    fn label(&self, column: &Column) -> String {
        format!("{}.{}", self.spec.alias(column.table), column.name)
    }

    /// Makes `index` of `available` the `FROM` table, or joins it.
    fn add_table(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((schema, name)) = self.available.get(index).cloned() else {
            return;
        };
        if !self.spec.tables.is_empty() {
            self.spec.joins.push(Join {
                kind: JOIN_KINDS[0],
                left: None,
                right: None,
            });
        }
        self.spec.tables.push(Table {
            schema: schema.clone(),
            name: name.clone(),
        });
        let key = (schema, name);
        if self.columns.contains_key(&key) {
            return;
        }
        let target = self.connection_id.clone();
        let wanted = key.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::schema_columns(&backend, &target, &wanted.0, &wanted.1).await
            },
            move |this, reply, cx| {
                let names = reply["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| row["column_name"].as_str().map(str::to_string))
                    .collect();
                this.columns.insert(key, names);
                cx.notify();
            },
        );
    }

    /// Starts over with another `FROM` table.
    fn restart(&mut self, index: usize, cx: &mut Context<Self>) {
        self.spec = Spec::default();
        self.filters.clear();
        self.add_table(index, cx);
    }

    fn add_filter(&mut self, column: Column, window: &mut Window, cx: &mut Context<Self>) {
        self.next_key += 1;
        let value = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe(&value, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.filters.push(FilterRow {
            key: self.next_key,
            column,
            operator: OPERATORS[0],
            value,
            _events: events,
        });
        cx.notify();
    }

    /// The statement as the form stands.
    fn script(&self, cx: &App) -> Option<String> {
        let mut spec = self.spec.clone();
        spec.filters = self
            .filters
            .iter()
            .map(|row| Filter {
                column: row.column.clone(),
                operator: row.operator,
                value: row.value.read(cx).value().to_string(),
            })
            .collect();
        spec.limit = self.limit.read(cx).value().trim().parse().ok();
        spec.compile(self.driver)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(script) = self.script(cx) else {
            return;
        };
        let connection = self.connection_id.clone();
        window.close_dialog(cx);
        let _ = self.app.update(cx, |app, cx| {
            app.new_query_tab_on(connection, Some(script), window, cx);
        });
    }

    fn render_joins(&self, this: &Entity<Self>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.spec
            .joins
            .iter()
            .enumerate()
            .map(|(index, join)| {
                let table = index + 1;
                let (left_labels, lefts) = self.choices(table);
                let rights = self.table_columns(table).to_vec();
                let right_labels = rights
                    .iter()
                    .map(|name| format!("{}.{name}", self.spec.alias(table)))
                    .collect();
                let left = join
                    .left
                    .as_ref()
                    .map_or_else(|| i18n::t("builder.column"), |c| self.label(c));
                let right = join.right.as_ref().map_or_else(
                    || i18n::t("builder.column"),
                    |name| format!("{}.{name}", self.spec.alias(table)),
                );
                let kind = join.kind;
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new(("builder-kind", index))
                            .outline()
                            .small()
                            .label(format!("{kind} JOIN"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let at = JOIN_KINDS.iter().position(|k| *k == kind).unwrap_or(0);
                                this.spec.joins[index].kind = JOIN_KINDS[(at + 1) % 4];
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(130.)).child(self.spec.alias(table)))
                    .child("ON")
                    .child(chooser(
                        ("builder-left", index),
                        left,
                        left_labels,
                        this,
                        move |this, at, _| this.spec.joins[index].left = lefts.get(at).cloned(),
                    ))
                    .child("=")
                    .child(chooser(
                        ("builder-right", index),
                        right,
                        right_labels,
                        this,
                        move |this, at, _| this.spec.joins[index].right = rights.get(at).cloned(),
                    ))
                    .child(div().flex_1())
                    .child(
                        Button::new(("builder-unjoin", index))
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.spec.remove_table(table);
                                this.filters.retain(|row| row.column.table != table);
                                for row in &mut this.filters {
                                    if row.column.table > table {
                                        row.column.table -= 1;
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// A checkbox per column; a chosen one also offers an aggregate.
    fn render_picks(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        (0..self.spec.tables.len())
            .map(|table| {
                let boxes = self
                    .table_columns(table)
                    .iter()
                    .enumerate()
                    .map(|(at, name)| {
                        let column = Column {
                            table,
                            name: name.clone(),
                        };
                        let chosen = self.spec.picks.iter().find(|p| p.column == column);
                        let aggregate = chosen.map(|p| p.aggregate);
                        let key = table * 1000 + at;
                        let toggled = column.clone();
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(
                                Checkbox::new(("builder-pick", key))
                                    .label(name.clone())
                                    .checked(aggregate.is_some())
                                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                        if *on {
                                            this.spec.picks.push(Pick {
                                                column: toggled.clone(),
                                                aggregate: "",
                                            });
                                        } else {
                                            this.spec.picks.retain(|p| p.column != toggled);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .children(aggregate.map(|aggregate| {
                                Button::new(("builder-aggregate", key))
                                    .ghost()
                                    .xsmall()
                                    .label(if aggregate.is_empty() {
                                        "ƒ"
                                    } else {
                                        aggregate
                                    })
                                    .tooltip(i18n::t("builder.aggregate"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let pick =
                                            this.spec.picks.iter_mut().find(|p| p.column == column);
                                        if let Some(pick) = pick {
                                            let at = AGGREGATES
                                                .iter()
                                                .position(|a| *a == pick.aggregate)
                                                .unwrap_or(0);
                                            pick.aggregate =
                                                AGGREGATES[(at + 1) % AGGREGATES.len()];
                                        }
                                        cx.notify();
                                    }))
                            }))
                    });
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.spec.alias(table)),
                    )
                    .child(h_flex().flex_wrap().gap_x_3().gap_y_1().children(boxes))
                    .into_any_element()
            })
            .collect()
    }

    fn render_filters(&self, this: &Entity<Self>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.filters
            .iter()
            .map(|row| {
                let (key, operator) = (row.key, row.operator);
                let (labels, columns) = self.choices(self.spec.tables.len());
                let takes_value = !operator.starts_with("IS");
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(chooser(
                        ("builder-filter-column", key),
                        self.label(&row.column),
                        labels,
                        this,
                        move |this, at, _| {
                            let row = this.filters.iter_mut().find(|row| row.key == key);
                            if let (Some(row), Some(column)) = (row, columns.get(at)) {
                                row.column = column.clone();
                            }
                        },
                    ))
                    .child(chooser(
                        ("builder-operator", key),
                        operator.to_string(),
                        OPERATORS.iter().map(|o| o.to_string()).collect(),
                        this,
                        move |this, at, _| {
                            if let Some(row) = this.filters.iter_mut().find(|row| row.key == key) {
                                row.operator = OPERATORS[at];
                            }
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .children(takes_value.then(|| Input::new(&row.value).small())),
                    )
                    .child(
                        Button::new(("builder-filter-remove", key))
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filters.retain(|row| row.key != key);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for QueryBuilder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let names: Vec<String> = self
            .available
            .iter()
            .map(|(schema, table)| format!("{schema}.{table}"))
            .collect();
        let from = self.spec.tables.first().map_or_else(
            || i18n::t("builder.chooseTable"),
            |t| format!("{}.{}", t.schema, t.name),
        );
        let started = !self.spec.tables.is_empty();
        let script = self.script(cx);
        let order = self.spec.order.clone();
        let (order_labels, order_columns) = self.choices(self.spec.tables.len());
        let first_column = order_columns.first().cloned();

        let mut body = v_flex()
            .id("builder-body")
            .max_h(px(400.))
            .overflow_y_scroll()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child("FROM")
                    .child(chooser(
                        "builder-from",
                        from,
                        names.clone(),
                        &this,
                        |this, at, cx| this.restart(at, cx),
                    ))
                    .children(started.then(|| {
                        chooser(
                            "builder-join",
                            format!("+ {}", i18n::t("builder.join")),
                            names,
                            &this,
                            |this, at, cx| this.add_table(at, cx),
                        )
                    })),
            )
            .children(self.render_joins(&this, cx));
        if started {
            body = body
                .child(heading(i18n::t("builder.columns"), cx))
                .children(self.render_picks(cx))
                .child(heading(i18n::t("builder.filters"), cx))
                .children(self.render_filters(&this, cx))
                .child(
                    h_flex().child(
                        Button::new("builder-add-filter")
                            .outline()
                            .small()
                            .icon(ui::icon(IconName::Plus))
                            .label(i18n::t("builder.addFilter"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(column) = first_column.clone() {
                                    this.add_filter(column, window, cx);
                                }
                            })),
                    ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child("ORDER BY")
                        .child(chooser(
                            "builder-order",
                            order
                                .as_ref()
                                .map_or_else(|| "—".to_string(), |(c, _)| self.label(c)),
                            std::iter::once("—".to_string())
                                .chain(order_labels)
                                .collect(),
                            &this,
                            move |this, at, _| {
                                let descending = this.spec.order.as_ref().is_some_and(|o| o.1);
                                this.spec.order = at
                                    .checked_sub(1)
                                    .and_then(|at| order_columns.get(at))
                                    .map(|column| (column.clone(), descending));
                            },
                        ))
                        .children(order.map(|(_, descending)| {
                            Button::new("builder-direction")
                                .ghost()
                                .small()
                                .label(if descending { "DESC" } else { "ASC" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(order) = &mut this.spec.order {
                                        order.1 = !order.1;
                                    }
                                    cx.notify();
                                }))
                        }))
                        .child("LIMIT")
                        .child(div().w(px(90.)).child(Input::new(&self.limit).small())),
                );
        }

        v_flex()
            .gap_3()
            .child(body)
            .child(
                div()
                    .id("builder-sql")
                    .h(px(120.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .font_family("monospace")
                    .text_xs()
                    .child(match &script {
                        Some(sql) => sql.clone(),
                        None => i18n::t("builder.incomplete"),
                    }),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("builder-write")
                        .primary()
                        .label(i18n::t("admin.writeScript"))
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
            )
    }
}

impl AppView {
    /// Opens the builder for the active SQL connection.
    pub fn open_query_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection_id) = self.active_connection.clone() else {
            return;
        };
        let Some(driver) = self
            .profiles
            .iter()
            .find(|profile| profile.config.id == connection_id)
            .map(|profile| profile.config.driver)
            .filter(|driver| driver.is_sql())
        else {
            return;
        };
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| {
            let limit = cx.new(|cx| InputState::new(window, cx).default_value("100"));
            let events = cx.subscribe(&limit, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            let (target, source) = (connection_id.clone(), backend.clone());
            run_backend(
                cx,
                source,
                move |backend| async move { all_tables(&backend, &target).await },
                |this: &mut QueryBuilder, tables, cx| {
                    this.available = tables;
                    cx.notify();
                },
            );
            QueryBuilder {
                app,
                backend,
                connection_id,
                driver,
                available: Vec::new(),
                columns: HashMap::new(),
                spec: Spec::default(),
                filters: Vec::new(),
                limit,
                next_key: 0,
                _limit_events: events,
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("builder.title"))
                .width(px(820.))
                .child(form.clone())
        });
    }
}
