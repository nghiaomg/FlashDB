//! The step between "Run" and the database: asks for placeholder values, and
//! asks for confirmation before a destructive script.

use super::{AppView, run_backend};
use crate::backend::db::Driver;
use crate::backend::service::{self, Backend};
use crate::domain::query_guard::{bind_params, count_query, extract_params, risks};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::sync::Arc;

struct GuardForm {
    app: WeakEntity<AppView>,
    tab_id: u64,
    sql: String,
    driver: Driver,
    explain: bool,
    reasons: Vec<&'static str>,
    params: Vec<(String, Entity<InputState>)>,
    countable: bool,
    /// Held here: the app cannot be read while it is opening this dialog.
    connection_id: String,
    backend: Arc<Backend>,
    /// What an `UPDATE` or `DELETE` would touch, once counted.
    affected: Option<SharedString>,
}

impl GuardForm {
    fn bound_sql(&self, cx: &App) -> String {
        let values: Vec<(String, String)> = self
            .params
            .iter()
            .map(|(name, input)| (name.clone(), input.read(cx).value().to_string()))
            .collect();
        bind_params(&self.sql, &values, self.driver == Driver::MySql)
    }

    /// Counts the rows with the values typed so far.
    fn count(&mut self, cx: &mut Context<Self>) {
        let Some(count) = count_query(self.driver, &self.bound_sql(cx)) else {
            return;
        };
        let (connection, backend) = (self.connection_id.clone(), self.backend.clone());
        self.affected = Some(i18n::t("guard.counting").into());
        run_backend(
            cx,
            backend,
            move |backend| async move { service::query_run(&backend, &connection, &count).await },
            |this, reply, cx| {
                let value = &reply["rows"][0]["n"];
                let rows = value
                    .as_u64()
                    .or_else(|| value.as_str().and_then(|text| text.parse().ok()));
                this.affected = Some(match rows {
                    Some(rows) => i18n::tv("guard.affected", &[("count", rows.to_string())]).into(),
                    None => i18n::t("guard.countFailed").into(),
                });
                cx.notify();
            },
        );
        cx.notify();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.bound_sql(cx);
        let (tab_id, explain) = (self.tab_id, self.explain);
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| app.run_query(tab_id, sql, explain, cx));
        }
        window.close_dialog(cx);
    }
}

impl Render for GuardForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let warnings = self.reasons.iter().map(|reason| {
            div()
                .text_color(cx.theme().danger)
                .child(i18n::t(&format!("guard.{reason}")))
        });
        let fields = self.params.iter().map(|(name, input)| {
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(name.clone()),
                )
                .child(Input::new(input).small())
        });
        v_flex()
            .gap_3()
            .p_1()
            .children(warnings)
            .children(fields)
            .children(self.affected.clone().map(|text| div().child(text)))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .children(
                        (!self.explain && !self.params.is_empty() && self.countable).then(|| {
                            Button::new("guard-count")
                                .ghost()
                                .label(i18n::t("guard.count"))
                                .on_click(cx.listener(|this, _, _, cx| this.count(cx)))
                        }),
                    )
                    .child(
                        Button::new("guard-cancel")
                            .outline()
                            .label(i18n::t("common.cancel"))
                            .on_click(cx.listener(|_, _, window, cx| window.close_dialog(cx))),
                    )
                    .child(
                        Button::new("guard-run")
                            .primary()
                            .label(i18n::t("query.run"))
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                    ),
            )
    }
}

impl AppView {
    /// Runs a query tab's SQL, first opening a dialog when it has placeholders
    /// or would destroy data. EXPLAIN never executes, so it is not confirmed.
    pub fn request_run(
        &mut self,
        tab_id: u64,
        sql: String,
        explain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection_id) = self.tab_connection(tab_id) else {
            return;
        };
        let driver = self.table_driver(&connection_id);
        let mut names = Vec::new();
        let mut reasons = if explain { Vec::new() } else { risks(&sql) };
        if driver.is_sql() {
            names = extract_params(&sql);
        } else {
            // Key names and documents are not SQL: only Redis's flush commands count.
            reasons.retain(|reason| *reason == "flush");
        }
        let countable = !explain && driver.is_sql() && count_query(driver, &sql).is_some();
        if names.is_empty() && reasons.is_empty() && !countable {
            self.run_query(tab_id, sql, explain, cx);
            return;
        }
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| GuardForm {
            app,
            tab_id,
            sql,
            driver,
            explain,
            reasons,
            params: names
                .into_iter()
                .map(|name| (name, cx.new(|cx| InputState::new(window, cx))))
                .collect(),
            countable,
            connection_id,
            backend,
            affected: None,
        });
        form.update(cx, |form, cx| {
            if form.params.is_empty() && form.countable {
                form.count(cx);
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("guard.title"))
                .width(px(460.))
                .child(form.clone())
        });
    }
}
