//! Editor completion: serves suggestions from a per-connection schema cache
//! that fills in the background while query tabs are used.

use crate::app::{AppView, run_backend};
use crate::core::service;
use crate::features::query::sql_autocomplete::{CompletionKind, Schema, complete, mentions};
use gpui_kit::component::input::{CompletionProvider, EditorState, Enter, IndentInline};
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

/// Wraps an editor so that Tab takes the highlighted suggestion while its list
/// is open. The list answers only Enter, so Tab is passed on to it as Enter.
/// With no list open, Tab keeps indenting.
pub fn accept_on_tab(editor: Entity<EditorState>, child: impl IntoElement) -> impl IntoElement {
    div()
        .capture_action(move |_: &IndentInline, window, cx| {
            if editor.read(cx).completion_menu_state().open {
                window.dispatch_action(
                    Box::new(Enter {
                        secondary: false,
                        shift: false,
                    }),
                    cx,
                );
                cx.stop_propagation();
            }
        })
        .child(child)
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

#[cfg(test)]
mod tests {
    // Named imports only: a glob import of gpui_kit brings its `test` attribute
    // into scope, and the attribute then expands into itself.
    use super::{SharedSchema, SqlCompletion, accept_on_tab};
    use gpui_kit::component::input::{Editor, EditorState};
    use gpui_kit::{
        AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext,
        Window, px,
    };
    use std::rc::Rc;

    /// Renders one SQL editor the way the query tab does.
    struct Host(Entity<EditorState>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            accept_on_tab(self.0.clone(), Editor::new(&self.0).h(px(190.)))
        }
    }

    /// A focused SQL editor in a window. `users` is its only known table.
    fn sql_editor(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::bind_keys(cx);
        });
        let schema = SharedSchema::default();
        schema.borrow_mut().schema.tables = vec!["users".into()];
        let (host, cx) = cx.add_window_view(move |window, cx| {
            let editor = cx.new(|cx| EditorState::new(window, cx).language("sql"));
            editor.update(cx, |state, _| {
                state.lsp_mut().completion_provider = Some(Rc::new(SqlCompletion(schema)));
            });
            Host(editor)
        });
        cx.update(|window, cx| {
            let editor = host.read(cx).0.clone();
            editor.update(cx, |state, cx| state.focus(window, cx));
        });
        (host, cx)
    }

    fn text(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| host.read(cx).0.read(cx).value().to_string())
    }

    fn list_open(host: &Entity<Host>, cx: &mut VisualTestContext) -> bool {
        cx.update(|_, cx| host.read(cx).0.read(cx).completion_menu_state().open)
    }

    #[gpui_kit::test]
    async fn tab_takes_the_highlighted_suggestion(cx: &mut TestAppContext) {
        let (host, cx) = sql_editor(cx);
        cx.simulate_input("sel");
        cx.run_until_parked();
        assert!(list_open(&host, cx), "typing a word opens its suggestions");

        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert_eq!(text(&host, cx), "select");
        assert!(
            !list_open(&host, cx),
            "the list closes once a suggestion is in"
        );
    }

    #[gpui_kit::test]
    async fn tab_indents_when_no_list_is_open(cx: &mut TestAppContext) {
        let (host, cx) = sql_editor(cx);
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        let typed = text(&host, cx);
        assert!(
            !typed.is_empty() && typed.trim().is_empty(),
            "Tab should indent, not insert a suggestion: {typed:?}"
        );
    }

    #[gpui_kit::test]
    async fn a_space_keeps_enter_for_new_lines_and_ctrl_space_lists_what_follows_from(
        cx: &mut TestAppContext,
    ) {
        let (host, cx) = sql_editor(cx);
        cx.simulate_input("select * from ");
        cx.run_until_parked();
        assert!(
            !list_open(&host, cx),
            "a space must not open a list that Enter would take"
        );

        cx.simulate_keystrokes("ctrl-space");
        cx.run_until_parked();
        assert!(
            list_open(&host, cx),
            "Ctrl+Space lists the tables after from"
        );

        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert_eq!(text(&host, cx), "select * from users");
    }
}
