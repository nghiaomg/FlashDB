//! What breaks when a PostgreSQL table or column goes: its dependents, and the
//! statements that remove them first, opened in a query tab to be read.

use crate::app::{AppView, run_backend};
use crate::core::service::{self, Backend};
use crate::core::sql::dialect::string_literal;
use crate::features::schema::impact::{Dependent, Risk, dependents_sql, drop_script, risk};
use crate::i18n;
use crate::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;

struct ImpactForm {
    app: WeakEntity<AppView>,
    backend: Arc<Backend>,
    connection_id: String,
    schema: String,
    table: String,
    columns: Vec<String>,
    /// Empty for the whole table.
    column: String,
    /// `None` while the catalog is being read.
    found: Option<Result<Vec<Dependent>, String>>,
}

impl ImpactForm {
    fn analyze(&mut self, cx: &mut Context<Self>) {
        self.found = None;
        cx.notify();
        let sql = dependents_sql(&self.schema, &self.table, &self.column);
        let connection = self.connection_id.clone();
        let asked = self.column.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_run(&backend, &connection, &sql).await },
            move |this: &mut Self, reply: Value, cx| {
                // Another column may have been chosen meanwhile.
                if this.column != asked {
                    return;
                }
                this.found = Some(if reply["ok"].as_bool() == Some(true) {
                    let text =
                        |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_string();
                    Ok(reply["rows"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| Dependent {
                            kind: text(row, "kind"),
                            name: text(row, "name"),
                            detail: text(row, "detail"),
                            statement: text(row, "statement"),
                        })
                        .collect())
                } else {
                    Err(AppView::reply_error(&reply))
                });
                cx.notify();
            },
        );
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(dependents)) = &self.found else {
            return;
        };
        let script = drop_script(&self.schema, &self.table, &self.column, dependents);
        let connection = self.connection_id.clone();
        window.close_dialog(cx);
        let _ = self.app.update(cx, |app, cx| {
            app.new_query_tab_on(connection, Some(script), window, cx);
        });
    }
}

impl Render for ImpactForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let whole = i18n::t("impact.wholeTable");
        let mut options = vec![whole.clone()];
        options.extend(self.columns.iter().cloned());
        let choices = self.columns.clone();
        let target = ui::chooser(
            "impact-column",
            if self.column.is_empty() {
                whole
            } else {
                self.column.clone()
            },
            options,
            &entity,
            move |this: &mut Self, index, cx| {
                this.column = index
                    .checked_sub(1)
                    .map(|index| choices[index].clone())
                    .unwrap_or_default();
                this.analyze(cx);
            },
        );
        let muted = cx.theme().muted_foreground;
        let (banner, rows): (Div, Vec<Div>) = match &self.found {
            None => (
                div().text_color(muted).child(i18n::t("common.loading")),
                Vec::new(),
            ),
            Some(Err(error)) => (
                div().text_color(cx.theme().danger).child(error.clone()),
                Vec::new(),
            ),
            Some(Ok(dependents)) => {
                let (color, key) = match risk(dependents) {
                    Risk::None => (cx.theme().success, "impact.none"),
                    Risk::Warn => (cx.theme().warning, "impact.warn"),
                    Risk::Critical => (cx.theme().danger, "impact.critical"),
                };
                let rows = dependents
                    .iter()
                    .map(|dependent| {
                        h_flex()
                            .gap_3()
                            .px_2()
                            .py_1()
                            .items_start()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .w(px(130.))
                                    .flex_shrink_0()
                                    .text_color(if dependent.statement.is_empty() {
                                        muted
                                    } else {
                                        cx.theme().danger
                                    })
                                    .child(i18n::t(&format!("impact.kind.{}", dependent.kind))),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(dependent.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(ui::MONO)
                                            .text_xs()
                                            .text_color(muted)
                                            .child(dependent.detail.clone()),
                                    ),
                            )
                    })
                    .collect();
                (div().text_color(color).child(i18n::t(key)), rows)
            }
        };
        v_flex()
            .gap_3()
            .child(h_flex().gap_3().items_center().child(target).child(banner))
            .child(
                v_flex()
                    .id("impact-list")
                    .h(px(360.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("impact-write")
                        .primary()
                        .small()
                        .label(i18n::t("impact.write"))
                        .disabled(!matches!(self.found, Some(Ok(_))))
                        .on_click(cx.listener(|this, _, window, cx| this.write(window, cx))),
                ),
            )
    }
}

impl AppView {
    pub(crate) fn open_impact(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let driver = self.table_driver(&connection_id);
        let title = format!("{} · {schema}.{table}", i18n::t("impact.title"));
        let form =
            cx.new(|cx| {
                let columns = {
                    let (s, t) = (
                        string_literal(driver, &schema),
                        string_literal(driver, &table),
                    );
                    format!(
                        "SELECT column_name AS name FROM information_schema.columns \
                     WHERE table_schema = {s} AND table_name = {t} ORDER BY ordinal_position"
                    )
                };
                let connection = connection_id.clone();
                run_backend(
                    cx,
                    backend.clone(),
                    move |backend| async move {
                        service::query_run(&backend, &connection, &columns).await
                    },
                    |form: &mut ImpactForm, reply: Value, cx| {
                        form.columns = reply["rows"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|row| row["name"].as_str().map(str::to_string))
                            .collect();
                        cx.notify();
                    },
                );
                let mut form = ImpactForm {
                    app,
                    backend,
                    connection_id,
                    schema,
                    table,
                    columns: Vec::new(),
                    column: String::new(),
                    found: None,
                };
                form.analyze(cx);
                form
            });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(820.))
                .child(form.clone())
        });
    }
}
