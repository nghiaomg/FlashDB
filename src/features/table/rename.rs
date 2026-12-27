//! Rename dialogs for tables (explorer) and columns (table tab). As in the Svelte
//! version, a rename runs nothing itself: it records a rename history entry and
//! opens a query tab holding the `ALTER` statement, which the user runs.
//! Port of the rename actions in `SidebarTree.svelte` and `TableTab.svelte`.

use crate::app::{AppView, TabBody};
use crate::core::model::driver::Driver;
use crate::core::model::workspace::{RenameHistoryEntry, RenameKind, now_millis};
use crate::core::sql::quote::{quote_ident, quote_qualified};
use crate::core::storage::prefs;
use crate::i18n;
use gpui_kit::base::IndexPath;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

/// What a rename dialog renames, and on which connection. The connection is
/// fixed when the dialog opens, so switching the active one cannot redirect it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Table {
        connection_id: String,
        schema: String,
        table: String,
    },
    Column {
        connection_id: String,
        schema: String,
        table: String,
    },
}

type Picker = Entity<SelectState<Vec<SharedString>>>;
type PickEvent = SelectEvent<Vec<SharedString>>;

pub struct RenameForm {
    app: WeakEntity<AppView>,
    target: Target,
    /// Column chosen in the picker (column target only).
    column: String,
    columns: Option<Picker>,
    input: Entity<InputState>,
    _pick: Option<Subscription>,
}

impl RenameForm {
    fn new(
        app: WeakEntity<AppView>,
        target: Target,
        columns: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        match target.clone() {
            Target::Table { table, .. } => {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(table));
                Self {
                    app,
                    target,
                    column: String::new(),
                    columns: None,
                    input,
                    _pick: None,
                }
            }
            Target::Column { .. } => {
                let first = columns.first().cloned().unwrap_or_default();
                let items: Vec<SharedString> = columns
                    .iter()
                    .map(|name| SharedString::from(name.clone()))
                    .collect();
                let selected = (!items.is_empty()).then(|| IndexPath::new(0));
                let picker = cx.new(|cx| SelectState::new(items, selected, window, cx));
                // Picking a column makes it the one renamed and prefills the new name with it.
                let pick = cx.subscribe_in(
                    &picker,
                    window,
                    |this: &mut RenameForm, _, event: &PickEvent, window, cx| {
                        let SelectEvent::Confirm(value) = event;
                        let Some(value) = value else {
                            return;
                        };
                        let picked = value.to_string();
                        this.column = picked.clone();
                        let input = this.input.clone();
                        input.update(cx, |state, cx| state.set_value(picked, window, cx));
                        cx.notify();
                    },
                );
                let input = cx.new(|cx| InputState::new(window, cx).default_value(first.clone()));
                Self {
                    app,
                    target,
                    column: first,
                    columns: Some(picker),
                    input,
                    _pick: Some(pick),
                }
            }
        }
    }

    /// Hands the rename to the app when the name is new and not blank; the dialog closes either way.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let new_name = self.input.read(cx).value().trim().to_string();
        let app = self.app.clone();
        match self.target.clone() {
            Target::Table {
                connection_id,
                schema,
                table,
            } => {
                if !new_name.is_empty() && new_name != table {
                    let _ = app.update(cx, |view, cx| {
                        view.rename_table(connection_id, schema, table, new_name, window, cx)
                    });
                }
            }
            Target::Column {
                connection_id,
                schema,
                table,
            } => {
                let column = self.column.clone();
                if !new_name.is_empty() && new_name != column {
                    let _ = app.update(cx, |view, cx| {
                        view.rename_column(
                            connection_id,
                            schema,
                            table,
                            column,
                            new_name,
                            window,
                            cx,
                        )
                    });
                }
            }
        }
        window.close_dialog(cx);
    }
}

impl Render for RenameForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prompt = match &self.target {
            Target::Table { schema, table, .. } => i18n::tv(
                "explorer.renamePrompt",
                &[("table", format!("{schema}.{table}"))],
            ),
            Target::Column { schema, table, .. } => i18n::tv(
                "table.renameColumnPrompt",
                &[
                    ("column", self.column.clone()),
                    ("table", format!("{schema}.{table}")),
                ],
            ),
        };
        let mut body = v_flex().gap_3().child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(prompt),
        );
        if let Some(picker) = &self.columns {
            body = body.child(Select::new(picker).small());
        }
        body.child(Input::new(&self.input).small()).child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("rename-cancel")
                        .ghost()
                        .label(i18n::t("common.cancel"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("rename-confirm")
                        .primary()
                        .label(i18n::t("common.rename"))
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
        )
    }
}

/// `ALTER TABLE` that renames a table, with its comment line.
pub fn rename_table_sql(driver: Driver, schema: &str, table: &str, new_name: &str) -> String {
    let comment = i18n::tv(
        "sqlComments.renameTable",
        &[
            ("from", format!("{schema}.{table}")),
            ("to", new_name.to_string()),
        ],
    );
    let target = quote_qualified(driver, &[schema, table]);
    format!(
        "-- {comment}\nBEGIN;\nALTER TABLE {target} RENAME TO {};\nCOMMIT;",
        quote_ident(driver, new_name)
    )
}

/// `ALTER TABLE` that renames a column, with its comment line.
pub fn rename_column_sql(
    driver: Driver,
    schema: &str,
    table: &str,
    column: &str,
    new_name: &str,
) -> String {
    let comment = i18n::tv(
        "sqlComments.renameColumn",
        &[
            ("column", column.to_string()),
            ("name", new_name.to_string()),
            ("table", format!("{schema}.{table}")),
        ],
    );
    let target = quote_qualified(driver, &[schema, table]);
    format!(
        "-- {comment}\nBEGIN;\nALTER TABLE {target} RENAME COLUMN {} TO {};\nCOMMIT;",
        quote_ident(driver, column),
        quote_ident(driver, new_name)
    )
}

impl AppView {
    /// Opens the rename dialog for a table in the explorer.
    pub fn open_rename_table_dialog(
        &mut self,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The explorer lists the tables of this connection.
        let Some(connection_id) = self.explorer.connection.clone() else {
            return;
        };
        let app = cx.weak_entity();
        let title = i18n::t("explorer.renameTable");
        let target = Target::Table {
            connection_id,
            schema,
            table,
        };
        let form = cx.new(|cx| RenameForm::new(app, target, Vec::new(), window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(420.))
                .child(form.clone())
        });
    }

    /// Opens the rename dialog for a column of the table shown in `tab_id`.
    pub fn open_rename_column_dialog(
        &mut self,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (connection_id, schema, table, columns) = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => (
                view.connection_id.clone(),
                view.schema.clone(),
                view.table.clone(),
                view.columns
                    .iter()
                    .map(|column| column.column_name.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => return,
        };
        if columns.is_empty() {
            return;
        }
        let app = cx.weak_entity();
        let title = i18n::t("table.renameColumn");
        let form = cx.new(|cx| {
            RenameForm::new(
                app,
                Target::Column {
                    connection_id,
                    schema,
                    table,
                },
                columns,
                window,
                cx,
            )
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(460.))
                .child(form.clone())
        });
    }

    /// Records the rename, then opens a query tab with the `ALTER TABLE` to run.
    pub fn rename_table(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let driver = self.table_driver(&connection_id);
        let sql = rename_table_sql(driver, &schema, &table, &new_name);
        let renamed_at = now_millis();
        prefs::push_rename_history(
            &self.backend.store,
            RenameHistoryEntry {
                id: format!("rn-{renamed_at}"),
                kind: RenameKind::Table,
                schema,
                table: new_name.clone(),
                old_name: table,
                new_name,
                renamed_at,
                connection_id: Some(connection_id.clone()),
            },
        );
        self.new_query_tab_on(connection_id, Some(sql), window, cx);
    }

    /// Records the column rename, then opens a query tab with the `ALTER TABLE` to run.
    #[allow(clippy::too_many_arguments)]
    pub fn rename_column(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        column: String,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let driver = self.table_driver(&connection_id);
        let sql = rename_column_sql(driver, &schema, &table, &column, &new_name);
        let renamed_at = now_millis();
        prefs::push_rename_history(
            &self.backend.store,
            RenameHistoryEntry {
                id: format!("rn-{renamed_at}"),
                kind: RenameKind::Column,
                schema,
                table,
                old_name: column,
                new_name,
                renamed_at,
                connection_id: Some(connection_id.clone()),
            },
        );
        self.new_query_tab_on(connection_id, Some(sql), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Driver, rename_column_sql, rename_table_sql};

    #[test]
    fn table_rename_quotes_both_names() {
        let sql = rename_table_sql(Driver::Postgres, "public", "users", "people");
        assert!(
            sql.contains("ALTER TABLE \"public\".\"users\" RENAME TO \"people\";"),
            "{sql}"
        );
        assert!(sql.trim_end().ends_with("COMMIT;"), "{sql}");
    }

    #[test]
    fn column_rename_quotes_the_column_names() {
        let sql = rename_column_sql(Driver::Postgres, "public", "users", "name", "full name");
        assert!(
            sql.contains("RENAME COLUMN \"name\" TO \"full name\";"),
            "{sql}"
        );
    }
}
