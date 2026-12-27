//! Compares two schemas or two row sets pasted as JSON, shows the SQL and can
//! run it on the active connection. Port of `DiffCompareDialog.svelte`.

use crate::app::{AppView, run_backend};
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::features::schema::data_diff::diff_rows;
use crate::features::schema::schema_diff::{DiffTable, Step, diff_schemas};
use crate::i18n;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

pub struct DiffForm {
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    rows_mode: bool,
    pub source: Entity<TextareaState>,
    pub target: Entity<TextareaState>,
    table: Entity<InputState>,
    keys: Entity<InputState>,
    /// Drop tables and columns, or delete rows, missing on the other side.
    destructive: bool,
    pub steps: Vec<Step>,
    message: Option<SharedString>,
    /// Set by the first click on Run when the script destroys something.
    confirming: bool,
    running: bool,
}

impl DiffForm {
    pub fn compare(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        self.steps.clear();
        let source = self.source.read(cx).value().to_string();
        let target = self.target.read(cx).value().to_string();
        let result = if self.rows_mode {
            self.compare_rows(&source, &target, cx)
        } else {
            self.compare_schemas(&source, &target)
        };
        self.message = match result {
            Ok((steps, warnings)) => {
                let mut notes: Vec<String> = warnings
                    .iter()
                    .map(|key| i18n::t(&format!("diff.{key}")))
                    .collect();
                if steps.is_empty() {
                    notes.insert(0, i18n::t("diff.same"));
                }
                self.steps = steps;
                (!notes.is_empty()).then(|| notes.join(" · ").into())
            }
            Err(error) => Some(error.into()),
        };
        cx.notify();
    }

    fn compare_schemas(
        &self,
        source: &str,
        target: &str,
    ) -> Result<(Vec<Step>, Vec<&'static str>), String> {
        let parse = |text: &str| {
            serde_json::from_str::<Vec<DiffTable>>(text).map_err(|error| error.to_string())
        };
        let diff = diff_schemas(
            self.driver,
            &parse(source)?,
            &parse(target)?,
            self.destructive,
        );
        Ok((diff.steps, diff.warnings))
    }

    fn compare_rows(
        &self,
        source: &str,
        target: &str,
        cx: &App,
    ) -> Result<(Vec<Step>, Vec<&'static str>), String> {
        let parse = |text: &str| {
            serde_json::from_str::<Vec<serde_json::Map<String, serde_json::Value>>>(text)
                .map_err(|error| error.to_string())
        };
        let table = self.table.read(cx).value().trim().to_string();
        let (schema, table) = table.split_once('.').unwrap_or(("", &table));
        let keys: Vec<String> = self
            .keys
            .read(cx)
            .value()
            .split(',')
            .map(|key| key.trim().to_string())
            .filter(|key| !key.is_empty())
            .collect();
        diff_rows(
            self.driver,
            schema,
            table,
            &keys,
            &parse(source)?,
            &parse(target)?,
            self.destructive,
        )
        .map(|diff| (diff.steps, diff.warnings))
        .map_err(|key| i18n::t(&format!("diff.{key}")))
    }

    fn script(&self) -> String {
        let lines: Vec<&str> = self.steps.iter().map(|step| step.sql.as_str()).collect();
        lines.join("\n")
    }

    /// Runs the script in one transaction.
    fn run(&mut self, cx: &mut Context<Self>) {
        if self.steps.iter().any(|step| step.destructive) && !self.confirming {
            self.confirming = true;
            cx.notify();
            return;
        }
        self.confirming = false;
        self.running = true;
        let id = self.connection_id.clone();
        let statements: Vec<String> = self.steps.iter().map(|step| step.sql.clone()).collect();
        let count = statements.len();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_transaction(&backend, &id, &statements).await },
            move |this, reply, cx| {
                this.running = false;
                if reply["ok"].as_bool() == Some(true) {
                    // Running the same script twice would fail or duplicate rows.
                    this.steps.clear();
                    this.message = Some(i18n::tp("diff.ran", count as f64, &[]).into());
                } else {
                    this.message = Some(AppView::reply_error(&reply).into());
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn switch(&mut self, rows_mode: bool, cx: &mut Context<Self>) {
        self.rows_mode = rows_mode;
        self.steps.clear();
        self.message = None;
        self.confirming = false;
        cx.notify();
    }
}

impl Render for DiffForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, key: &str, rows: bool| {
            Button::new(id)
                .small()
                .map(|button| {
                    if self.rows_mode == rows {
                        button.primary()
                    } else {
                        button.outline()
                    }
                })
                .label(i18n::t(key))
                .on_click(cx.listener(move |this, _, _, cx| this.switch(rows, cx)))
        };
        let tabs = h_flex()
            .gap_2()
            .child(tab("diff-schema", "diff.schema", false))
            .child(tab("diff-rows", "diff.rows", true));
        let side = |label: &str, state: &Entity<TextareaState>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_xs().child(i18n::t(label)))
                .child(Textarea::new(state))
        };
        let labelled = |label: &str, state: &Entity<InputState>| {
            v_flex()
                .w(px(180.))
                .gap_1()
                .child(div().text_xs().child(i18n::t(label)))
                .child(Input::new(state).small())
        };
        let options = h_flex()
            .gap_3()
            .items_end()
            .when(self.rows_mode, |row| {
                row.child(labelled("diff.table", &self.table))
                    .child(labelled("diff.keys", &self.keys))
            })
            .child(
                Checkbox::new("diff-destructive")
                    .checked(self.destructive)
                    .label(i18n::t(if self.rows_mode {
                        "diff.includeDeletes"
                    } else {
                        "diff.includeDrops"
                    }))
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.destructive = *checked;
                        this.steps.clear();
                        this.confirming = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("diff-compare")
                    .primary()
                    .small()
                    .label(i18n::t("diff.compare"))
                    .on_click(cx.listener(|this, _, _, cx| this.compare(cx))),
            );
        let empty = self.steps.is_empty();
        let script = self.script();
        let footer = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("diff-copy")
                    .outline()
                    .small()
                    .label(i18n::t("diff.copy"))
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(this.script()));
                    })),
            )
            .child(
                Button::new("diff-run")
                    .small()
                    .map(|button| {
                        if self.confirming {
                            button.danger().label(i18n::t("diff.confirmRun"))
                        } else {
                            button.outline().label(i18n::t("diff.run"))
                        }
                    })
                    .loading(self.running)
                    .disabled(empty || self.running)
                    .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
            );
        v_flex()
            .gap_3()
            .child(tabs)
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(side("diff.source", &self.source))
                    .child(side("diff.target", &self.target)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t(if self.rows_mode {
                        "diff.rowsHint"
                    } else {
                        "diff.schemaHint"
                    })),
            )
            .child(options)
            .child(
                div()
                    .id("diff-sql")
                    .h(px(160.))
                    .overflow_y_scroll()
                    .p_2()
                    .bg(cx.theme().muted)
                    .text_xs()
                    .child(script),
            )
            .children(
                self.message
                    .clone()
                    .map(|message| div().text_xs().child(message)),
            )
            .child(footer)
    }
}

impl AppView {
    /// Opens the comparison for the active connection's SQL dialect.
    pub fn open_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.new_diff_form(window, cx) else {
            return;
        };
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("diff.title"))
                .width(px(860.))
                .child(form.clone())
        });
    }

    /// The dialog body, or `None` (with a status message) when the active
    /// connection cannot be compared.
    pub fn new_diff_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DiffForm>> {
        let Some(connection_id) = self.active_connection.clone() else {
            self.set_status(i18n::t("messages.noActiveConnection"));
            cx.notify();
            return None;
        };
        let driver = self.table_driver(&connection_id);
        if matches!(driver, Driver::MongoDb | Driver::Redis) {
            self.set_status(i18n::t("diff.unsupported"));
            cx.notify();
            return None;
        }
        let backend = self.backend.clone();
        let form = cx.new(|cx| {
            let area = |window: &mut Window, cx: &mut Context<DiffForm>| {
                cx.new(|cx| TextareaState::new(window, cx).rows(8))
            };
            DiffForm {
                backend,
                connection_id,
                driver,
                rows_mode: false,
                source: area(window, cx),
                target: area(window, cx),
                table: cx.new(|cx| InputState::new(window, cx)),
                keys: cx.new(|cx| InputState::new(window, cx).default_value("id")),
                destructive: false,
                steps: Vec::new(),
                message: None,
                confirming: false,
                running: false,
            }
        });
        Some(form)
    }
}
