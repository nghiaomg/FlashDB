//! Forms that write `CREATE TABLE` and `CREATE INDEX` for PostgreSQL. The
//! script opens in a query tab; nothing runs from here.

use crate::app::AppView;
use crate::features::admin::pg_admin::{ColumnSpec, ON_DELETE, create_index, create_table};
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

struct ColumnRow {
    key: u64,
    name: Entity<InputState>,
    data_type: Entity<InputState>,
    default: Entity<InputState>,
    references: Entity<InputState>,
    on_delete: &'static str,
    not_null: bool,
    primary_key: bool,
    unique: bool,
}

#[derive(Clone, Copy)]
enum Flag {
    NotNull,
    PrimaryKey,
    Unique,
}

pub struct TableDesigner {
    app: WeakEntity<AppView>,
    connection_id: String,
    schema: Entity<InputState>,
    table: Entity<InputState>,
    columns: Vec<ColumnRow>,
    next_key: u64,
    invalid: bool,
}

fn input(value: &str, hint: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let (value, hint) = (value.to_string(), hint.to_string());
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(hint)
            .default_value(value)
    })
}

impl TableDesigner {
    fn new(
        app: WeakEntity<AppView>,
        connection_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut designer = Self {
            app,
            connection_id,
            schema: input("public", "schema", window, cx),
            table: input("", &i18n::t("admin.tableName"), window, cx),
            columns: Vec::new(),
            next_key: 0,
            invalid: false,
        };
        designer.add_column("id", "bigserial", true, window, cx);
        designer.add_column("", "text", false, window, cx);
        designer
    }

    fn add_column(
        &mut self,
        name: &str,
        data_type: &str,
        primary_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.next_key += 1;
        self.columns.push(ColumnRow {
            key: self.next_key,
            name: input(name, &i18n::t("admin.columnName"), window, cx),
            data_type: input(data_type, &i18n::t("admin.columnType"), window, cx),
            default: input("", "DEFAULT", window, cx),
            references: input("", "REFERENCES table(id)", window, cx),
            on_delete: "",
            not_null: false,
            primary_key,
            unique: false,
        });
        cx.notify();
    }

    fn script(&self, cx: &App) -> Option<String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let columns: Vec<ColumnSpec> = self
            .columns
            .iter()
            .map(|row| ColumnSpec {
                name: text(&row.name),
                data_type: text(&row.data_type),
                default: text(&row.default),
                references: text(&row.references),
                on_delete: row.on_delete,
                not_null: row.not_null,
                primary_key: row.primary_key,
                unique: row.unique,
            })
            .collect();
        create_table(&text(&self.schema), &text(&self.table), &columns)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(script) = self.script(cx) else {
            self.invalid = true;
            cx.notify();
            return;
        };
        let connection = self.connection_id.clone();
        window.close_dialog(cx);
        let _ = self.app.update(cx, |app, cx| {
            app.new_query_tab_on(connection, Some(script), window, cx);
        });
    }

    fn flag(&self, key: u64, flag: Flag, on: bool, cx: &mut Context<Self>) -> Checkbox {
        let (id, label) = match flag {
            Flag::NotNull => ("designer-not-null", "NOT NULL"),
            Flag::PrimaryKey => ("designer-key", "PK"),
            Flag::Unique => ("designer-unique", "UNIQUE"),
        };
        Checkbox::new((id, key))
            .label(label)
            .checked(on)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                if let Some(row) = this.columns.iter_mut().find(|row| row.key == key) {
                    match flag {
                        Flag::NotNull => row.not_null = *checked,
                        Flag::PrimaryKey => row.primary_key = *checked,
                        Flag::Unique => row.unique = *checked,
                    }
                    cx.notify();
                }
            }))
    }
}

impl Render for TableDesigner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let rows: Vec<Div> = self
            .columns
            .iter()
            .map(|row| {
                (
                    row.key,
                    row.name.clone(),
                    row.data_type.clone(),
                    row.default.clone(),
                    row.references.clone(),
                    row.on_delete,
                    row.not_null,
                    row.primary_key,
                    row.unique,
                )
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(
                |(
                    key,
                    name,
                    data_type,
                    default,
                    references,
                    on_delete,
                    not_null,
                    primary_key,
                    unique,
                )| {
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&name).small()))
                        .child(div().w(px(140.)).child(Input::new(&data_type).small()))
                        .child(div().w(px(110.)).child(Input::new(&default).small()))
                        .child(div().w(px(190.)).child(Input::new(&references).small()))
                        .child(
                            div().w(px(110.)).child(ui::chooser(
                                ("designer-on-delete", key),
                                if on_delete.is_empty() {
                                    "ON DELETE".to_string()
                                } else {
                                    on_delete.to_string()
                                },
                                ON_DELETE
                                    .map(|a| if a.is_empty() { "—" } else { a }.to_string())
                                    .to_vec(),
                                &entity,
                                move |this: &mut Self, index, _| {
                                    if let Some(row) =
                                        this.columns.iter_mut().find(|r| r.key == key)
                                    {
                                        row.on_delete = ON_DELETE[index];
                                    }
                                },
                            )),
                        )
                        .child(self.flag(key, Flag::NotNull, not_null, cx))
                        .child(self.flag(key, Flag::PrimaryKey, primary_key, cx))
                        .child(self.flag(key, Flag::Unique, unique, cx))
                        .child(
                            Button::new(("designer-remove", key))
                                .ghost()
                                .small()
                                .icon(ui::icon(IconName::Trash))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.columns.retain(|row| row.key != key);
                                    cx.notify();
                                })),
                        )
                },
            )
            .collect();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(180.)).child(Input::new(&self.schema).small()))
                    .child(div().flex_1().child(Input::new(&self.table).small())),
            )
            .child(
                v_flex()
                    .id("designer-columns")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            )
            .children(self.invalid.then(|| {
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(i18n::t("admin.tableIncomplete"))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("designer-add")
                            .outline()
                            .small()
                            .icon(ui::icon(IconName::Plus))
                            .label(i18n::t("admin.addColumn"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_column("", "text", false, window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("designer-create")
                            .primary()
                            .small()
                            .label(i18n::t("admin.writeScript"))
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    ),
            )
    }
}

pub struct IndexForm {
    app: WeakEntity<AppView>,
    connection_id: String,
    schema: String,
    table: String,
    columns: Entity<InputState>,
    unique: bool,
}

impl Render for IndexForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(Input::new(&self.columns).small())
            .child(
                Checkbox::new("index-unique")
                    .label("UNIQUE")
                    .checked(self.unique)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.unique = *checked;
                        cx.notify();
                    })),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("index-create")
                        .primary()
                        .small()
                        .label(i18n::t("admin.writeScript"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let columns = this.columns.read(cx).value().to_string();
                            let Some(script) =
                                create_index(&this.schema, &this.table, &columns, this.unique)
                            else {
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

impl AppView {
    pub fn open_table_designer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.active_connection.clone() else {
            return;
        };
        let app = cx.weak_entity();
        let form = cx.new(|cx| TableDesigner::new(app, connection, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("admin.newTable"))
                .width(px(1100.))
                .child(form.clone())
        });
    }

    pub(crate) fn open_index_form(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let title = format!("{} · {schema}.{table}", i18n::t("admin.newIndex"));
        let columns = input("", &i18n::t("admin.indexColumns"), window, cx);
        let form = cx.new(|_| IndexForm {
            app,
            connection_id,
            schema,
            table,
            columns,
            unique: false,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(460.))
                .child(form.clone())
        });
    }
}
