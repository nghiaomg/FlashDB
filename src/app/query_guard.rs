//! The step between "Run" and the database: asks for placeholder values, and
//! asks for confirmation before a destructive script.

use super::AppView;
use crate::backend::db::Driver;
use crate::domain::query_guard::{bind_params, extract_params, risks};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

struct GuardForm {
    app: WeakEntity<AppView>,
    tab_id: u64,
    sql: String,
    driver: Driver,
    explain: bool,
    reasons: Vec<&'static str>,
    params: Vec<(String, Entity<InputState>)>,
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
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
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
        if names.is_empty() && reasons.is_empty() {
            self.run_query(tab_id, sql, explain, cx);
            return;
        }
        let app = cx.weak_entity();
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
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("guard.title"))
                .width(px(460.))
                .child(form.clone())
        });
    }
}
