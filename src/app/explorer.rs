//! Schema explorer state and loading. A schema's tables, views, functions and
//! triggers load on its first expand; a table's columns and indexes load when
//! its chevron opens. Port of `SidebarTree.svelte` data flow.

use crate::app::{AppView, backend_runtime, run_backend};
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::i18n;
use gpui_kit::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct Explorer {
    pub connection: Option<String>,
    pub schemas: Option<Vec<SchemaNode>>,
}

pub struct SchemaNode {
    pub name: String,
    pub expanded: bool,
    /// `None` until the schema is first expanded.
    pub objects: Option<SchemaObjects>,
}

/// What a schema holds, loaded together on its first expand.
pub struct SchemaObjects {
    pub tables: Vec<TableNode>,
    pub routines: Vec<RoutineNode>,
    pub triggers: Vec<TriggerNode>,
}

pub struct TableNode {
    pub name: String,
    /// Views are listed among the tables, drawn with an eye.
    pub view: bool,
    pub expanded: bool,
    /// Columns and indexes, loaded the first time the table is expanded.
    pub detail: Option<TableDetail>,
}

pub struct TableDetail {
    /// `(column, data type)` in table order.
    pub columns: Vec<(String, String)>,
    pub indexes: Vec<String>,
}

pub struct RoutineNode {
    pub name: String,
    /// `function` or `procedure`.
    pub kind: String,
}

pub struct TriggerNode {
    /// The table the trigger is on.
    pub table: String,
    pub name: String,
}

/// The object whose definition the explorer shows.
pub struct SourceRequest {
    pub connection_id: String,
    pub driver: Driver,
    /// `table`, `view`, `function`, `procedure` or `trigger`.
    pub kind: String,
    pub schema: String,
    /// The table of a trigger; empty otherwise.
    pub table: String,
    pub name: String,
}

impl AppView {
    /// Reads the schema list of the connection being browsed again.
    pub fn refresh_explorer(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_connection.clone() else {
            return;
        };
        if self.connected.contains(&id) {
            self.load_schemas(id, cx);
        }
    }

    pub fn load_schemas(&mut self, connection_id: String, cx: &mut Context<Self>) {
        self.explorer = Explorer {
            connection: Some(connection_id.clone()),
            schemas: None,
        };
        let target = connection_id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::schema_schemas(&backend, &target).await },
            move |this, reply, cx| {
                if this.explorer.connection.as_deref() != Some(connection_id.as_str()) {
                    return;
                }
                if reply["ok"].as_bool() == Some(true) {
                    this.explorer.schemas = Some(
                        names(&reply["rows"])
                            .into_iter()
                            .map(|name| SchemaNode {
                                name,
                                expanded: false,
                                objects: None,
                            })
                            .collect(),
                    );
                } else {
                    this.set_status(Self::reply_error(&reply));
                }
                cx.notify();
            },
        );
    }

    /// Expands or collapses a schema, loading its objects on the first expand.
    pub fn toggle_schema(&mut self, schema: String, cx: &mut Context<Self>) {
        let Some(connection_id) = self.explorer.connection.clone() else {
            return;
        };
        let Some(nodes) = self.explorer.schemas.as_mut() else {
            return;
        };
        let Some(node) = nodes.iter_mut().find(|node| node.name == schema) else {
            return;
        };
        node.expanded = !node.expanded;
        if !node.expanded || node.objects.is_some() {
            cx.notify();
            return;
        }
        let target = connection_id.clone();
        let target_schema = schema.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let tables = service::schema_tables(&backend, &target, &target_schema).await;
                let routines = service::schema_routines(&backend, &target, &target_schema).await;
                let triggers = service::schema_triggers(&backend, &target, &target_schema).await;
                json!({ "tables": tables, "routines": routines, "triggers": triggers })
            },
            move |this, reply, cx| {
                if this.explorer.connection.as_deref() != Some(connection_id.as_str()) {
                    return;
                }
                for part in ["tables", "routines", "triggers"] {
                    if reply[part]["ok"].as_bool() != Some(true) {
                        this.set_status(Self::reply_error(&reply[part]));
                    }
                }
                let objects = SchemaObjects {
                    tables: table_nodes(&reply["tables"]["rows"]),
                    routines: routine_nodes(&reply["routines"]["rows"]),
                    triggers: trigger_nodes(&reply["triggers"]["rows"]),
                };
                if let Some(node) = this
                    .explorer
                    .schemas
                    .as_mut()
                    .and_then(|nodes| nodes.iter_mut().find(|node| node.name == schema))
                {
                    node.objects = Some(objects);
                }
                cx.notify();
            },
        );
    }

    /// Expands or collapses a table, loading its columns and indexes on the
    /// first expand.
    pub fn toggle_table_node(&mut self, schema: String, table: String, cx: &mut Context<Self>) {
        let Some(connection_id) = self.explorer.connection.clone() else {
            return;
        };
        let Some(node) = table_node_mut(&mut self.explorer, &schema, &table) else {
            return;
        };
        node.expanded = !node.expanded;
        if !node.expanded || node.detail.is_some() {
            cx.notify();
            return;
        }
        let target = connection_id.clone();
        let (target_schema, target_table) = (schema.clone(), table.clone());
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let columns =
                    service::schema_columns(&backend, &target, &target_schema, &target_table).await;
                let indexes =
                    service::schema_indexes(&backend, &target, &target_schema, &target_table).await;
                json!({ "columns": columns, "indexes": indexes })
            },
            move |this, reply, cx| {
                if this.explorer.connection.as_deref() != Some(connection_id.as_str()) {
                    return;
                }
                for part in ["columns", "indexes"] {
                    if reply[part]["ok"].as_bool() != Some(true) {
                        this.set_status(Self::reply_error(&reply[part]));
                    }
                }
                if let Some(node) = table_node_mut(&mut this.explorer, &schema, &table) {
                    node.detail = Some(TableDetail {
                        columns: column_pairs(&reply["columns"]["rows"]),
                        indexes: index_names(&reply["indexes"]["rows"]),
                    });
                }
                cx.notify();
            },
        );
    }

    /// Shows the definition of an object of the connection being browsed.
    pub fn open_source(
        &mut self,
        schema: &str,
        table: &str,
        name: &str,
        kind: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection_id) = self.explorer.connection.clone() else {
            return;
        };
        let driver = self.table_driver(&connection_id);
        self.show_source(
            SourceRequest {
                connection_id,
                driver,
                kind: kind.to_string(),
                schema: schema.to_string(),
                table: table.to_string(),
                name: name.to_string(),
            },
            window,
            cx,
        );
    }

    /// Shows the definition of an object in a dialog, with a copy button.
    pub fn show_source(
        &mut self,
        request: SourceRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if request.kind == "table" {
            i18n::t("table.createTitle").to_string()
        } else {
            request.name.clone()
        };
        let backend = self.backend.clone();
        cx.spawn_in(window, async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { backend_runtime().block_on(source_reply(&backend, &request)) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match reply["sql"].as_str() {
                Some(sql) => {
                    crate::ui::cell_view::open(title, &Value::String(sql.to_string()), window, cx)
                }
                None => {
                    this.set_status(Self::reply_error(&reply));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// The reply that carries an object's definition as `sql`, or an error.
async fn source_reply(backend: &Backend, request: &SourceRequest) -> Value {
    if request.kind == "table" {
        return match crate::features::transfer::backup::table_create(
            backend,
            &request.connection_id,
            request.driver,
            &request.schema,
            &request.name,
        )
        .await
        {
            Ok(sql) => json!({ "ok": true, "sql": sql }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
    }
    service::schema_source(
        backend,
        &request.connection_id,
        &request.kind,
        &request.schema,
        &request.table,
        &request.name,
    )
    .await
}

fn table_node_mut<'a>(
    explorer: &'a mut Explorer,
    schema: &str,
    table: &str,
) -> Option<&'a mut TableNode> {
    explorer
        .schemas
        .as_mut()?
        .iter_mut()
        .find(|node| node.name == schema)?
        .objects
        .as_mut()?
        .tables
        .iter_mut()
        .find(|node| node.name == table)
}

fn names(rows: &Value) -> Vec<String> {
    items(rows)
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn text(item: &Value, key: &str) -> String {
    item[key].as_str().unwrap_or_default().to_string()
}

fn table_nodes(rows: &Value) -> Vec<TableNode> {
    items(rows)
        .iter()
        .filter_map(|item| {
            Some(TableNode {
                name: item["table_name"].as_str()?.to_string(),
                view: item["table_type"].as_str() == Some("VIEW"),
                expanded: false,
                detail: None,
            })
        })
        .collect()
}

fn routine_nodes(rows: &Value) -> Vec<RoutineNode> {
    items(rows)
        .iter()
        .filter_map(|item| {
            Some(RoutineNode {
                name: item["name"].as_str()?.to_string(),
                kind: item["kind"].as_str()?.to_string(),
            })
        })
        .collect()
}

fn trigger_nodes(rows: &Value) -> Vec<TriggerNode> {
    items(rows)
        .iter()
        .filter_map(|item| {
            Some(TriggerNode {
                table: item["table_name"].as_str()?.to_string(),
                name: item["name"].as_str()?.to_string(),
            })
        })
        .collect()
}

fn column_pairs(rows: &Value) -> Vec<(String, String)> {
    items(rows)
        .iter()
        .map(|item| (text(item, "column_name"), text(item, "data_type")))
        .collect()
}

fn index_names(rows: &Value) -> Vec<String> {
    items(rows)
        .iter()
        .map(|item| text(item, "indexname"))
        .collect()
}
