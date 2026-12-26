//! Snippets panel and the save dialog. Port of `SnippetsPanel.svelte` and
//! `SnippetDialog.svelte`: click a snippet to open it in a new query tab, save
//! the active query as a snippet, delete snippets.

use super::{AppView, TabBody};
use crate::backend::prefs;
use crate::domain::workspace::{Snippet, now_millis};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

const DEFAULT_FOLDER: &str = "General";

pub struct SnippetForm {
    app: WeakEntity<AppView>,
    id: String,
    sql: String,
    name: Entity<InputState>,
    folder: Entity<InputState>,
}

impl SnippetForm {
    pub fn new(
        app: WeakEntity<AppView>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let first_line = sql
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("")
            .trim()
            .chars()
            .take(48)
            .collect::<String>();
        let name_value = if first_line.is_empty() {
            i18n::t("snippets.untitled")
        } else {
            first_line
        };
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name_value));
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(DEFAULT_FOLDER));
        Self {
            app,
            id: format!("snippet-{}", now_millis()),
            sql,
            name,
            folder,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let folder = {
            let value = self.folder.read(cx).value().trim().to_string();
            if value.is_empty() {
                DEFAULT_FOLDER.to_string()
            } else {
                value
            }
        };
        let now = now_millis();
        let snippet = Snippet {
            id: self.id.clone(),
            name,
            folder,
            sql: self.sql.clone(),
            description: None,
            tags: None,
            created_at: now,
            updated_at: now,
        };
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                app.snippets = prefs::upsert_snippet(&app.backend.store, snippet);
                cx.notify();
            });
        }
        window.close_dialog(cx);
    }
}

impl Render for SnippetForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .p_1()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("snippets.name")),
                    )
                    .child(Input::new(&self.name).small()),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("snippets.folder")),
                    )
                    .child(Input::new(&self.folder).small()),
            )
            .child(
                div()
                    .id("snippet-sql-preview")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .font_family("monospace")
                    .text_xs()
                    .child(self.sql.clone()),
            )
            .child(
                h_flex().gap_2().justify_end().child(
                    Button::new("snippet-save")
                        .primary()
                        .label(i18n::t("snippets.save"))
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
}

impl AppView {
    /// Opens the save dialog seeded with the SQL of the active query tab.
    pub fn open_snippet_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self
            .active_tab
            .and_then(|id| self.tabs.iter().find(|tab| tab.id == id))
            .and_then(|tab| match &tab.body {
                TabBody::Query(query) => Some(query.editor_text(cx)),
                TabBody::Table(_) | TabBody::Diagnostics(_) => None,
            });
        let Some(sql) = sql.filter(|text| !text.trim().is_empty()) else {
            self.set_status(i18n::t("snippets.nothingToSave"));
            cx.notify();
            return;
        };
        let app = cx.weak_entity();
        let form = cx.new(|cx| SnippetForm::new(app, sql, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("snippets.saveTitle"))
                .width(px(560.))
                .child(form.clone())
        });
    }

    pub fn delete_snippet(&mut self, id: &str, cx: &mut Context<Self>) {
        self.snippets = prefs::delete_snippet(&self.backend.store, id);
        cx.notify();
    }

    pub fn render_snippets(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.snippets.is_empty() {
            rows.push(
                div()
                    .px_2()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("snippets.empty"))
                    .into_any_element(),
            );
        }
        for snippet in &self.snippets {
            let id = snippet.id.clone();
            let delete_id = snippet.id.clone();
            let sql = snippet.sql.clone();
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("snippet-{id}")))
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(snippet.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(snippet.folder.clone()),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("snippet-delete-{delete_id}")))
                            .ghost()
                            .xsmall()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete_snippet(&delete_id, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_query_tab(Some(sql.clone()), window, cx);
                    }))
                    .into_any_element(),
            );
        }

        v_flex()
            .flex_shrink_0()
            .max_h(px(260.))
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h(px(30.))
                    .px_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("titlebar.snippets")),
                    )
                    .child(
                        Button::new("snippets-save-current")
                            .ghost()
                            .xsmall()
                            .label("+")
                            .tooltip(i18n::t("snippets.saveTitle"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_snippet_dialog(window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("snippet-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(v_flex().children(rows)),
            )
    }
}
