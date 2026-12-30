//! The step between "Run" and the database: asks for placeholder values, and
//! asks for confirmation before a destructive script.

use crate::app::{AppView, run_backend};
use crate::core::engine::drivers::OPEN_TRANSACTION;
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::core::sql::dry_run;
use crate::core::sql::query_guard::{bind_params, extract_params, risks};
use crate::features::query::fix::Fix;
use crate::i18n;
use crate::ui::grid::{GridField, RowsDelegate, fields_from_reply, rows_from_reply};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;

/// Where the dry run of the statement stands.
enum Preview {
    /// Not asked for, or the placeholder values changed since.
    Missing,
    Loading,
    Ready {
        summary: SharedString,
        rows: bool,
    },
    /// Nothing to show, for a reason the statement can still run under.
    Unavailable(SharedString),
    /// The statement did not work: there is nothing to apply.
    Failed {
        shown: SharedString,
        /// The server's own words, which a fix is asked about.
        error: String,
    },
}

struct GuardForm {
    app: WeakEntity<AppView>,
    tab_id: u64,
    sql: String,
    driver: Driver,
    explain: bool,
    reasons: Vec<&'static str>,
    params: Vec<(String, Entity<InputState>)>,
    /// One `INSERT`, `UPDATE` or `DELETE`, which is tried before it runs.
    previewable: bool,
    /// Held here: the app cannot be read while it is opening this dialog.
    connection_id: String,
    backend: Arc<Backend>,
    preview: Preview,
    grid: Entity<TableState<RowsDelegate>>,
    _param_changes: Vec<Subscription>,
}

impl GuardForm {
    fn bound_sql(&self, cx: &App) -> String {
        let values: Vec<(String, String)> = self
            .params
            .iter()
            .map(|(name, input)| (name.clone(), input.read(cx).value().to_string()))
            .collect();
        bind_params(self.driver, &self.sql, &values)
    }

    /// Tries the statement with the values typed so far.
    fn try_out(&mut self, cx: &mut Context<Self>) {
        let sql = self.bound_sql(cx);
        let (connection, backend) = (self.connection_id.clone(), self.backend.clone());
        self.preview = Preview::Loading;
        let sent = sql.clone();
        run_backend(
            cx,
            backend,
            move |backend| async move { service::query_dry_run(&backend, &connection, &sent).await },
            move |this, reply, cx| {
                // The values may have been edited while the database worked.
                if matches!(this.preview, Preview::Loading) && this.bound_sql(cx) == sql {
                    this.show_preview(&reply, cx);
                }
            },
        );
        cx.notify();
    }

    fn show_preview(&mut self, reply: &Value, cx: &mut Context<Self>) {
        let unavailable = if reply["error"].as_str() == Some(OPEN_TRANSACTION) {
            Some("guard.inTransaction")
        } else {
            (reply["skipped"].as_bool() == Some(true)).then_some("guard.irreversible")
        };
        if let Some(reason) = unavailable {
            self.preview = Preview::Unavailable(i18n::t(reason).into());
            cx.notify();
            return;
        }
        if reply["ok"].as_bool() != Some(true) {
            self.preview = Preview::Failed {
                shown: AppView::reply_error(reply).into(),
                error: reply["error"].as_str().unwrap_or("").to_string(),
            };
            cx.notify();
            return;
        }
        let fields: Vec<GridField> = fields_from_reply(reply);
        let rows = rows_from_reply(reply);
        let shown = rows.len();
        let mut lines = vec![match reply["affected"].as_u64() {
            Some(count) => i18n::tv("guard.affected", &[("count", count.to_string())]),
            None => i18n::t("guard.notTried"),
        }];
        if shown == dry_run::PREVIEW_ROWS {
            lines.push(i18n::tv("guard.firstRows", &[("count", shown.to_string())]));
        }
        let changed = reply["changed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|name| name.as_str().map(str::to_lowercase))
            .collect();
        self.preview = Preview::Ready {
            summary: lines.join("\n").into(),
            rows: !fields.is_empty(),
        };
        self.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.set_fields(fields);
            delegate.load_rows(rows);
            delegate.highlighted = changed;
            grid.refresh(cx);
        });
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

    /// Leaves the dialog to ask the model about the statement that failed.
    fn fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Preview::Failed { shown, error } = &self.preview else {
            return;
        };
        let (shown, fix) = (shown.clone(), Fix::offered(&self.bound_sql(cx), error));
        let (tab_id, app) = (self.tab_id, self.app.clone());
        window.close_dialog(cx);
        let Some(app) = app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            if let Some(query) = app.query_tab_mut(tab_id) {
                query.error = Some(shown);
                query.fix = fix;
                app.ask_fix(tab_id, window, cx);
            }
        });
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
            .children(match &self.preview {
                Preview::Missing => None,
                Preview::Loading => Some(div().child(i18n::t("guard.trying")).into_any_element()),
                Preview::Unavailable(reason) => {
                    Some(div().child(reason.clone()).into_any_element())
                }
                Preview::Failed { shown, .. } => Some(
                    div()
                        .text_color(cx.theme().danger)
                        .child(shown.clone())
                        .into_any_element(),
                ),
                Preview::Ready { summary, rows } => Some(
                    v_flex()
                        .gap_2()
                        .child(div().child(summary.clone()))
                        .children(rows.then(|| div().h(px(280.)).child(DataTable::new(&self.grid))))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(i18n::t("guard.sideEffects")),
                        )
                        .into_any_element(),
                ),
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .children(
                        matches!(&self.preview, Preview::Failed { error, .. }
                            if self.driver.is_sql() && Fix::offered("", error).is_some())
                        .then(|| {
                            Button::new("guard-fix")
                                .ghost()
                                .label(i18n::t("fix.button"))
                                .tooltip(i18n::t("fix.sends"))
                                .on_click(cx.listener(|this, _, window, cx| this.fix(window, cx)))
                        }),
                    )
                    .children(
                        (self.previewable
                            && (!self.params.is_empty()
                                || matches!(self.preview, Preview::Failed { .. })))
                        .then(|| {
                            Button::new("guard-preview")
                                .ghost()
                                .label(i18n::t("guard.preview"))
                                .on_click(cx.listener(|this, _, _, cx| this.try_out(cx)))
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
                            .label(match self.previewable {
                                true if !matches!(self.preview, Preview::Unavailable(_)) => {
                                    i18n::t("guard.apply")
                                }
                                _ => i18n::t("query.run"),
                            })
                            // Nothing is applied that has not been seen to work.
                            .disabled(
                                self.previewable
                                    && matches!(
                                        self.preview,
                                        Preview::Missing
                                            | Preview::Loading
                                            | Preview::Failed { .. }
                                    ),
                            )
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
        let mut reasons = if explain {
            Vec::new()
        } else {
            risks(driver, &sql)
        };
        if driver.is_sql() {
            names = extract_params(driver, &sql);
        } else {
            // Key names and documents are not SQL: only Redis's flush commands count.
            reasons.retain(|reason| *reason == "flush");
        }
        let previewable = !explain && driver.is_sql() && dry_run::plan(driver, &sql).is_some();
        if names.is_empty() && reasons.is_empty() && !previewable {
            self.run_query(tab_id, sql, explain, cx);
            return;
        }
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| {
            let params: Vec<(String, Entity<InputState>)> = names
                .into_iter()
                .map(|name| (name, cx.new(|cx| InputState::new(window, cx))))
                .collect();
            let changes = params
                .iter()
                .map(|(_, input)| {
                    cx.subscribe(input, |this: &mut GuardForm, _, event, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.preview = Preview::Missing;
                            cx.notify();
                        }
                    })
                })
                .collect();
            let delegate = RowsDelegate::new(Vec::new(), Vec::new());
            let grid = cx.new(|cx| TableState::new(delegate, window, cx));
            let mut form = GuardForm {
                app,
                tab_id,
                sql,
                driver,
                explain,
                reasons,
                params,
                previewable,
                connection_id,
                backend,
                preview: Preview::Missing,
                grid,
                _param_changes: changes,
            };
            if form.previewable && form.params.is_empty() {
                form.try_out(cx);
            }
            form
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("guard.title"))
                .width(px(if previewable { 760. } else { 460. }))
                .child(form.clone())
        });
    }
}
