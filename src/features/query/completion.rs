//! Editor completion: serves suggestions from a per-connection schema cache
//! that fills in the background while query tabs are used.

use crate::app::{AppView, run_backend};
use crate::core::service;
use crate::features::query::sql_autocomplete::{CompletionKind, Schema, complete, mentions};
use gpui_kit::component::input::CompletionProvider;
use gpui_kit::component::{Rope, RopeExt as _};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    TextEdit,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

#[derive(Default)]
pub struct SchemaCache {
    pub schema: Schema,
    /// Which schema each table was found in, for loading its columns.
    pub locations: Vec<(String, String)>,
    requested_columns: HashSet<String>,
}

pub type SharedSchema = Rc<RefCell<SchemaCache>>;

pub struct SqlCompletion(pub SharedSchema);

impl CompletionProvider for SqlCompletion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<gpui_kit::Result<CompletionResponse>> {
        let sql = text.to_string();
        let found = complete(&sql, offset, &self.0.borrow().schema);
        let range = lsp_types::Range::new(
            text.offset_to_position(found.start),
            text.offset_to_position(offset),
        );
        let items = found
            .items
            .into_iter()
            .map(|item| CompletionItem {
                label: item.label,
                kind: Some(match item.kind {
                    CompletionKind::Keyword => CompletionItemKind::KEYWORD,
                    CompletionKind::Table => CompletionItemKind::CLASS,
                    CompletionKind::Column => CompletionItemKind::FIELD,
                }),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                    range,
                    new_text: item.insert,
                })),
                ..CompletionItem::default()
            })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
    }
}

impl AppView {
    /// The connection's cache, starting to load its table names on first use.
    pub(crate) fn schema_cache(
        &mut self,
        connection_id: &str,
        cx: &mut Context<Self>,
    ) -> SharedSchema {
        if let Some(cache) = self.schemas.get(connection_id) {
            return cache.clone();
        }
        let cache = SharedSchema::default();
        self.schemas
            .insert(connection_id.to_string(), cache.clone());
        self.load_table_names(connection_id, cache.clone(), cx);
        cache
    }

    /// Forgets a connection's names and reads them again. Open editors share
    /// the cache, so it is emptied in place.
    pub(crate) fn reload_schema_cache(&mut self, connection_id: &str, cx: &mut Context<Self>) {
        if let Some(cache) = self.schemas.get(connection_id).cloned() {
            *cache.borrow_mut() = SchemaCache::default();
            self.load_table_names(connection_id, cache, cx);
        }
    }

    fn load_table_names(&self, connection_id: &str, filled: SharedSchema, cx: &mut Context<Self>) {
        let target = connection_id.to_string();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let mut tables = Vec::new();
                let schemas = service::schema_schemas(&backend, &target).await;
                for schema in schemas["rows"].as_array().into_iter().flatten() {
                    let Some(schema) = schema.as_str() else {
                        continue;
                    };
                    let reply = service::schema_tables(&backend, &target, schema).await;
                    for row in reply["rows"].as_array().into_iter().flatten() {
                        if let Some(table) = row["table_name"].as_str() {
                            tables.push((schema.to_string(), table.to_string()));
                        }
                    }
                }
                tables
            },
            move |_, tables: Vec<(String, String)>, cx| {
                let mut cache = filled.borrow_mut();
                cache.schema.tables = tables.iter().map(|(_, table)| table.clone()).collect();
                cache.locations = tables;
                // The home page lists these tables.
                cx.notify();
            },
        );
    }

    /// Loads the columns of the tables a script names, once each.
    pub(crate) fn load_mentioned_columns(
        &mut self,
        connection_id: &str,
        sql: &str,
        cx: &mut Context<Self>,
    ) {
        let cache = self.schema_cache(connection_id, cx);
        let wanted: Vec<(String, String)> = {
            let mut cache = cache.borrow_mut();
            let names = mentions(sql).tables;
            let wanted: Vec<(String, String)> = cache
                .locations
                .iter()
                .filter(|(_, table)| names.iter().any(|name| name.eq_ignore_ascii_case(table)))
                .filter(|(_, table)| {
                    !cache
                        .requested_columns
                        .contains(&table.to_ascii_lowercase())
                })
                .cloned()
                .collect();
            for (_, table) in &wanted {
                cache.requested_columns.insert(table.to_ascii_lowercase());
            }
            wanted
        };
        for (schema, table) in wanted {
            let target = connection_id.to_string();
            let filled = cache.clone();
            let key = table.to_ascii_lowercase();
            run_backend(
                cx,
                self.backend.clone(),
                move |backend| async move {
                    service::schema_columns(&backend, &target, &schema, &table).await
                },
                move |_, reply: Value, _| {
                    let columns = reply["rows"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|row| row["column_name"].as_str().map(str::to_string))
                        .collect();
                    filled.borrow_mut().schema.columns.insert(key, columns);
                },
            );
        }
    }
}
