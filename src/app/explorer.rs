//! Schema explorer state and loading: schemas of the active connection, and
//! their tables loaded on first expand. Port of `SidebarTree.svelte` data flow.

use crate::app::{AppView, run_backend};
use crate::core::service;
use gpui_kit::*;
use serde_json::Value;

#[derive(Default)]
pub struct Explorer {
    pub connection: Option<String>,
    pub schemas: Option<Vec<SchemaNode>>,
}

pub struct SchemaNode {
    pub name: String,
    pub expanded: bool,
    /// `None` until the schema is first expanded.
    pub tables: Option<Vec<String>>,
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
                                tables: None,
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

    /// Expands or collapses a schema, loading its tables on the first expand.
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
        if !node.expanded || node.tables.is_some() {
            cx.notify();
            return;
        }
        let target = connection_id.clone();
        let target_schema = schema.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::schema_tables(&backend, &target, &target_schema).await
            },
            move |this, reply, cx| {
                if this.explorer.connection.as_deref() != Some(connection_id.as_str()) {
                    return;
                }
                let tables = table_names(&reply["rows"]);
                if let Some(node) = this
                    .explorer
                    .schemas
                    .as_mut()
                    .and_then(|nodes| nodes.iter_mut().find(|node| node.name == schema))
                {
                    node.tables = Some(tables);
                }
                if reply["ok"].as_bool() != Some(true) {
                    this.set_status(Self::reply_error(&reply));
                }
                cx.notify();
            },
        );
    }
}

fn names(rows: &Value) -> Vec<String> {
    rows.as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn table_names(rows: &Value) -> Vec<String> {
    rows.as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["table_name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}
