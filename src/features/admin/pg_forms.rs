//! PostgreSQL forms: change a table, grant privileges and create a role.
//! Table and grant scripts open in a query tab to be read first. A new role
//! runs straight away, so its password is never shown or kept.

use crate::app::{AppView, run_backend};
use crate::core::service::{self, Backend};
use crate::features::admin::pg_admin::{
    Change, ColumnSpec, ON_DELETE, PRIVILEGES, alter_table, create_role, grant,
};
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    AddColumn,
    DropColumn,
    ChangeType,
    SetNotNull,
    DropNotNull,
    SetDefault,
    DropDefault,
    AddForeignKey,
    DropConstraint,
}

const OPERATIONS: [(Operation, &str); 9] = [
    (Operation::AddColumn, "pg.addColumn"),
    (Operation::DropColumn, "pg.dropColumn"),
    (Operation::ChangeType, "pg.changeType"),
    (Operation::SetNotNull, "pg.setNotNull"),
    (Operation::DropNotNull, "pg.dropNotNull"),
    (Operation::SetDefault, "pg.setDefault"),
    (Operation::DropDefault, "pg.dropDefault"),
    (Operation::AddForeignKey, "pg.addForeignKey"),
    (Operation::DropConstraint, "pg.dropConstraint"),
];

fn line(hint: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let hint = hint.to_string();
    cx.new(|cx| InputState::new(window, cx).placeholder(hint))
}

/// The values of one column of a query, for the lists the forms offer.
fn load<T: 'static>(
    backend: Arc<Backend>,
    connection: String,
    sql: String,
    apply: impl FnOnce(&mut T, Vec<String>) + 'static,
    cx: &mut Context<T>,
) {
    run_backend(
        cx,
        backend,
        move |backend| async move { service::query_run(&backend, &connection, &sql).await },
        move |this: &mut T, reply, cx| {
            let values = reply["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["name"].as_str().map(str::to_string))
                .collect();
            apply(this, values);
            cx.notify();
        },
    );
}

fn error_line(text: Option<String>, cx: &App) -> Option<Div> {
    text.map(|text| div().text_sm().text_color(cx.theme().danger).child(text))
}

struct AlterForm {
    app: WeakEntity<AppView>,
    connection_id: String,
    schema: String,
    table: String,
    columns: Vec<String>,
    constraints: Vec<String>,
    operation: usize,
    /// The column or constraint the operation is about.
    target: String,
    name: Entity<InputState>,
    value: Entity<InputState>,
    on_delete: &'static str,
    not_null: bool,
    changes: Vec<Change>,
    error: Option<String>,
}

impl AlterForm {
    fn operation(&self) -> Operation {
        OPERATIONS[self.operation].0
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        let value = self.value.read(cx).value().to_string();
        let target = self.target.clone();
        let change = match self.operation() {
            Operation::AddColumn => Change::AddColumn(ColumnSpec {
                name,
                data_type: value,
                not_null: self.not_null,
                ..ColumnSpec::default()
            }),
            Operation::DropColumn => Change::DropColumn(target),
            Operation::ChangeType => Change::ChangeType(target, value),
            Operation::SetNotNull => Change::SetNotNull(target),
            Operation::DropNotNull => Change::DropNotNull(target),
            Operation::SetDefault => Change::SetDefault(target, value),
            Operation::DropDefault => Change::DropDefault(target),
            Operation::AddForeignKey => Change::AddForeignKey {
                column: target,
                references: value,
                on_delete: self.on_delete,
            },
            Operation::DropConstraint => Change::DropConstraint(target),
        };
        if change.clause().is_none() {
            self.error = Some(i18n::t("pg.incomplete"));
        } else {
            self.changes.push(change);
            self.error = None;
            for input in [&self.name, &self.value] {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        cx.notify();
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(script) = alter_table(&self.schema, &self.table, &self.changes) else {
            return;
        };
        let connection = self.connection_id.clone();
        window.close_dialog(cx);
        let _ = self.app.update(cx, |app, cx| {
            app.new_query_tab_on(connection, Some(script), window, cx);
        });
    }
}

impl Render for AlterForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let operation = self.operation();
        let entity = cx.entity();
        let operations = OPERATIONS.iter().map(|(_, key)| i18n::t(key)).collect();
        let kind = ui::chooser(
            "alter-operation",
            i18n::t(OPERATIONS[self.operation].1),
            operations,
            &entity,
            |this: &mut Self, index, _| {
                this.operation = index;
                this.target.clear();
                this.error = None;
            },
        );
        let targets = if operation == Operation::DropConstraint {
            self.constraints.clone()
        } else {
            self.columns.clone()
        };
        let choices = targets.clone();
        let target = (operation != Operation::AddColumn).then(|| {
            let label = if self.target.is_empty() {
                i18n::t(if operation == Operation::DropConstraint {
                    "pg.constraint"
                } else {
                    "mongo.field"
                })
            } else {
                self.target.clone()
            };
            ui::chooser(
                "alter-target",
                label,
                targets,
                &entity,
                move |this: &mut Self, index, _| this.target = choices[index].clone(),
            )
        });
        let value = matches!(
            operation,
            Operation::AddColumn
                | Operation::ChangeType
                | Operation::SetDefault
                | Operation::AddForeignKey
        );
        let on_delete = (operation == Operation::AddForeignKey).then(|| {
            ui::chooser(
                "alter-on-delete",
                if self.on_delete.is_empty() {
                    "ON DELETE".to_string()
                } else {
                    self.on_delete.to_string()
                },
                ON_DELETE
                    .map(|a| if a.is_empty() { "—" } else { a }.to_string())
                    .to_vec(),
                &entity,
                |this: &mut Self, index, _| this.on_delete = ON_DELETE[index],
            )
        });
        let fields = h_flex()
            .gap_2()
            .items_center()
            .child(kind)
            .children(target)
            .children(
                (operation == Operation::AddColumn)
                    .then(|| div().flex_1().child(Input::new(&self.name).small())),
            )
            .children(value.then(|| div().flex_1().child(Input::new(&self.value).small())))
            .children(on_delete)
            .children((operation == Operation::AddColumn).then(|| {
                Checkbox::new("alter-not-null")
                    .label("NOT NULL")
                    .checked(self.not_null)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.not_null = *on;
                        cx.notify();
                    }))
            }))
            // Without a text field, push the button to the right.
            .children((!value).then(|| div().flex_1()))
            .child(
                Button::new("alter-add")
                    .outline()
                    .small()
                    .icon(ui::icon(IconName::Plus))
                    .label(i18n::t("pg.addChange"))
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            );
        let changes: Vec<Div> = self
            .changes
            .iter()
            .enumerate()
            .map(|(index, change)| {
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .items_center()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(ui::MONO)
                            .text_xs()
                            .child(change.clause().unwrap_or_default()),
                    )
                    .child(
                        Button::new(("alter-remove", index))
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.changes.remove(index);
                                cx.notify();
                            })),
                    )
            })
            .collect();
        v_flex()
            .gap_3()
            .child(fields)
            .children(error_line(self.error.clone(), cx))
            .child(
                v_flex()
                    .id("alter-changes")
                    .h(px(220.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(changes),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("alter-write")
                        .primary()
                        .small()
                        .label(i18n::t("admin.writeScript"))
                        .disabled(self.changes.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.write(window, cx))),
                ),
            )
    }
}

struct GrantForm {
    app: WeakEntity<AppView>,
    connection_id: String,
    schema: String,
    table: String,
    whole_schema: bool,
    revoke: bool,
    roles: Vec<String>,
    role: String,
    privileges: [bool; 4],
}

impl GrantForm {
    fn script(&self) -> Option<String> {
        let privileges: Vec<&str> = PRIVILEGES
            .iter()
            .zip(self.privileges)
            .filter_map(|(name, on)| on.then_some(*name))
            .collect();
        let table = if self.whole_schema { "" } else { &self.table };
        grant(&self.role, &self.schema, table, &privileges, self.revoke)
    }
}

impl Render for GrantForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let roles = self.roles.clone();
        let choices = roles.clone();
        let script = self.script();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(ui::chooser(
                        "grant-mode",
                        if self.revoke { "REVOKE" } else { "GRANT" }.to_string(),
                        vec!["GRANT".to_string(), "REVOKE".to_string()],
                        &entity,
                        |this: &mut Self, index, _| this.revoke = index == 1,
                    ))
                    .child(ui::chooser(
                        "grant-scope",
                        if self.whole_schema {
                            i18n::tv("pg.allTables", &[("schema", self.schema.clone())])
                        } else {
                            format!("{}.{}", self.schema, self.table)
                        },
                        vec![
                            format!("{}.{}", self.schema, self.table),
                            i18n::tv("pg.allTables", &[("schema", self.schema.clone())]),
                        ],
                        &entity,
                        |this: &mut Self, index, _| this.whole_schema = index == 1,
                    ))
                    .child(ui::chooser(
                        "grant-role",
                        if self.role.is_empty() {
                            i18n::t("pg.role")
                        } else {
                            self.role.clone()
                        },
                        roles,
                        &entity,
                        move |this: &mut Self, index, _| this.role = choices[index].clone(),
                    )),
            )
            .child(
                h_flex()
                    .gap_4()
                    .children(PRIVILEGES.iter().enumerate().map(|(index, name)| {
                        Checkbox::new(("grant-privilege", index))
                            .label(*name)
                            .checked(self.privileges[index])
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.privileges[index] = *on;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .min_h(px(40.))
                    .p_2()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .font_family(ui::MONO)
                    .text_xs()
                    .child(script.clone().unwrap_or_default()),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("grant-write")
                        .primary()
                        .small()
                        .label(i18n::t("admin.writeScript"))
                        .disabled(script.is_none())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Some(script) = this.script() else {
                                return;
                            };
                            let connection = this.connection_id.clone();
                            window.close_dialog(cx);
                            let _ = this.app.update(cx, |app, cx| {
                                app.new_query_tab_on(connection, Some(script), window, cx);
                            });
                        })),
                ),
            )
    }
}

struct RoleForm {
    app: WeakEntity<AppView>,
    /// The diagnostics tab whose role list shows the new role.
    tab: u64,
    backend: Arc<Backend>,
    connection_id: String,
    name: Entity<InputState>,
    password: Entity<InputState>,
    /// LOGIN, CREATEDB, CREATEROLE.
    options: [bool; 3],
    busy: bool,
    done: Option<String>,
    error: Option<String>,
}

impl RoleForm {
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        let password = self.password.read(cx).value().to_string();
        let [login, create_db, roles] = self.options;
        let Some(sql) = create_role(&name, &password, login, create_db, roles) else {
            self.error = Some(i18n::t("pg.incomplete"));
            cx.notify();
            return;
        };
        self.password
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.busy = true;
        self.error = None;
        self.done = None;
        cx.notify();
        let connection = self.connection_id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_run_logged(&backend, &connection, &sql).await },
            move |this: &mut Self, reply: Value, cx| {
                this.busy = false;
                if reply["ok"].as_bool() == Some(true) {
                    this.done = Some(i18n::tv("pg.roleCreated", &[("name", name)]));
                    let tab = this.tab;
                    let _ = this.app.update(cx, |app, cx| app.load_diagnostics(tab, cx));
                } else {
                    let mut message = AppView::reply_error(&reply);
                    // A server message must not echo the password back.
                    if !password.is_empty() {
                        message = message.replace(&password, "•••");
                    }
                    this.error = Some(message);
                }
                cx.notify();
            },
        );
    }
}

impl Render for RoleForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let options = ["LOGIN", "CREATEDB", "CREATEROLE"];
        v_flex()
            .gap_3()
            .child(Input::new(&self.name).small())
            .child(Input::new(&self.password).small())
            .child(
                h_flex()
                    .gap_4()
                    .children(options.iter().enumerate().map(|(index, label)| {
                        Checkbox::new(("role-option", index))
                            .label(*label)
                            .checked(self.options[index])
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                this.options[index] = *on;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("pg.passwordNote")),
            )
            .children(error_line(self.error.clone(), cx))
            .children(
                self.done
                    .clone()
                    .map(|text| div().text_sm().text_color(cx.theme().success).child(text)),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("role-create")
                        .primary()
                        .small()
                        .label(i18n::t("pg.createRole"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                ),
            )
    }
}

impl AppView {
    pub(crate) fn open_alter_form(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let title = format!("{} · {schema}.{table}", i18n::t("pg.alterTable"));
        let literal = |text: &str| text.replace('\'', "''");
        let (s, t) = (literal(&schema), literal(&table));
        let columns = format!(
            "SELECT column_name AS name FROM information_schema.columns \
             WHERE table_schema = '{s}' AND table_name = '{t}' ORDER BY ordinal_position"
        );
        let constraints = format!(
            "SELECT conname AS name FROM pg_constraint c \
             JOIN pg_class r ON r.oid = c.conrelid JOIN pg_namespace n ON n.oid = r.relnamespace \
             WHERE n.nspname = '{s}' AND r.relname = '{t}' ORDER BY 1"
        );
        let form = cx.new(|cx| {
            let connection = connection_id.clone();
            load(
                backend.clone(),
                connection.clone(),
                columns,
                |form: &mut AlterForm, values| form.columns = values,
                cx,
            );
            load(
                backend,
                connection,
                constraints,
                |form: &mut AlterForm, values| form.constraints = values,
                cx,
            );
            AlterForm {
                app,
                connection_id,
                schema,
                table,
                columns: Vec::new(),
                constraints: Vec::new(),
                operation: 0,
                target: String::new(),
                name: line(&i18n::t("admin.columnName"), window, cx),
                value: line(&i18n::t("pg.valueHint"), window, cx),
                on_delete: "",
                not_null: false,
                changes: Vec::new(),
                error: None,
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(820.))
                .child(form.clone())
        });
    }

    pub(crate) fn open_grant_form(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| {
            load(
                backend,
                connection_id.clone(),
                "SELECT rolname AS name FROM pg_roles WHERE rolname !~ '^pg_' \
                 UNION ALL SELECT 'PUBLIC' ORDER BY 1"
                    .to_string(),
                |form: &mut GrantForm, values| form.roles = values,
                cx,
            );
            GrantForm {
                app,
                connection_id,
                schema,
                table,
                whole_schema: false,
                revoke: false,
                roles: Vec::new(),
                role: String::new(),
                privileges: [true, false, false, false],
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("pg.privileges"))
                .width(px(640.))
                .child(form.clone())
        });
    }

    pub(crate) fn open_role_form(
        &mut self,
        connection_id: String,
        tab: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| RoleForm {
            app,
            tab,
            backend,
            connection_id,
            name: line(&i18n::t("pg.roleName"), window, cx),
            password: {
                let hint = i18n::t("pg.password");
                cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(true))
            },
            options: [true, false, false],
            busy: false,
            done: None,
            error: None,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("pg.createRole"))
                .width(px(480.))
                .child(form.clone())
        });
    }
}
