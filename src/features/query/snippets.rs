//! Snippets panel and the save dialog. Port of `SnippetsPanel.svelte` and
//! `SnippetDialog.svelte`: click a snippet to open it in a new query tab, save
//! the active query as a snippet, delete snippets.

use crate::app::{AppView, TabBody};
use crate::core::model::workspace::{Snippet, group_snippets, now_millis, parse_tags};
use crate::core::storage::prefs;
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

const DEFAULT_FOLDER: &str = "general";

/// The built-in folders have translated names; the user's own show as typed.
fn folder_label(folder: &str) -> String {
    match folder {
        "schema" | "monitor" | "debug" | "migration" | "data" | "general" => {
            i18n::t(&format!("snippets.folders.{folder}"))
        }
        _ => folder.to_string(),
    }
}

pub struct SnippetForm {
    app: WeakEntity<AppView>,
    id: String,
    sql: String,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    tags: Entity<InputState>,
    created_at: i64,
}

impl SnippetForm {
    /// A new snippet holding `sql`, or with `existing` the form to rename,
    /// refile or retag it.
    pub fn new(
        app: WeakEntity<AppView>,
        sql: String,
        existing: Option<Snippet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = now_millis();
        let (id, name, folder, tags, created_at) = match existing {
            Some(old) => (
                old.id,
                old.name,
                old.folder,
                old.tags.unwrap_or_default().join(", "),
                old.created_at,
            ),
            None => {
                let first_line = sql
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .map(|line| line.trim().chars().take(48).collect::<String>());
                (
                    format!("snippet-{now}"),
                    first_line.unwrap_or_else(|| i18n::t("snippets.untitled")),
                    DEFAULT_FOLDER.to_string(),
                    String::new(),
                    now,
                )
            }
        };
        let mut input = |value: String, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        Self {
            app,
            id,
            sql,
            name: input(name, cx),
            folder: input(folder, cx),
            tags: input(tags, cx),
            created_at,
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
        let tags = parse_tags(&self.tags.read(cx).value());
        let snippet = Snippet {
            id: self.id.clone(),
            name,
            folder,
            sql: self.sql.clone(),
            description: None,
            tags: (!tags.is_empty()).then_some(tags),
            created_at: self.created_at,
            updated_at: now_millis(),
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
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("snippets.tags")),
                    )
                    .child(Input::new(&self.tags).small()),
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
                    .font_family(ui::MONO)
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
                TabBody::Table(_)
                | TabBody::Diagnostics(_)
                | TabBody::ErDiagram(_)
                | TabBody::Debugger(_) => None,
            });
        let Some(sql) = sql.filter(|text| !text.trim().is_empty()) else {
            self.set_status(i18n::t("snippets.nothingToSave"));
            cx.notify();
            return;
        };
        let app = cx.weak_entity();
        self.show_snippet_form(app, sql, None, window, cx);
    }

    pub fn edit_snippet(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.snippets.iter().find(|snippet| snippet.id == id) else {
            return;
        };
        let (old, app) = (old.clone(), cx.weak_entity());
        self.show_snippet_form(app, old.sql.clone(), Some(old), window, cx);
    }

    fn show_snippet_form(
        &mut self,
        app: WeakEntity<AppView>,
        sql: String,
        existing: Option<Snippet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if existing.is_some() {
            "snippets.editTitle"
        } else {
            "snippets.saveTitle"
        };
        let form = cx.new(|cx| SnippetForm::new(app, sql, existing, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t(title))
                .width(px(560.))
                .child(form.clone())
        });
    }

    pub fn delete_snippet(&mut self, id: &str, cx: &mut Context<Self>) {
        self.snippets = prefs::delete_snippet(&self.backend.store, id);
        cx.notify();
    }

    pub fn toggle_snippet_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if !self.closed_folders.remove(&folder) {
            self.closed_folders.insert(folder);
        }
        cx.notify();
    }

    pub fn render_snippets(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.snippet_search.read(cx).value();
        let groups = group_snippets(&self.snippets, &query);
        let muted = cx.theme().muted_foreground;
        let mut rows: Vec<AnyElement> = Vec::new();
        if groups.is_empty() {
            rows.push(
                div()
                    .px_2()
                    .text_color(muted)
                    .child(i18n::t("snippets.empty"))
                    .into_any_element(),
            );
        }
        for (folder, snippets) in groups {
            // A search opens every folder, so no hit stays hidden.
            let open = !query.trim().is_empty() || !self.closed_folders.contains(&folder);
            let name = folder.clone();
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("snippet-folder-{folder}")))
                    .px_2()
                    .py_1()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(muted)
                    .child(ui::icon(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    }))
                    .child(ui::icon(IconName::Folder))
                    .child(format!("{} ({})", folder_label(&folder), snippets.len()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_snippet_folder(name.clone(), cx);
                    }))
                    .into_any_element(),
            );
            if open {
                for snippet in snippets {
                    rows.push(snippet_row(snippet, cx));
                }
            }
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
                    .px_2()
                    .pb_1()
                    .child(Input::new(&self.snippet_search).small().cleanable(true)),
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

fn snippet_row(snippet: &Snippet, cx: &mut Context<AppView>) -> AnyElement {
    let id = snippet.id.clone();
    let delete_id = snippet.id.clone();
    let edit_id = snippet.id.clone();
    let sql = snippet.sql.clone();
    let tags = snippet
        .tags
        .iter()
        .flatten()
        .map(|tag| format!("#{tag}"))
        .collect::<Vec<_>>()
        .join(" ");
    h_flex()
        .id(SharedString::from(format!("snippet-{id}")))
        .pl_6()
        .pr_2()
        .py_1()
        .gap_1()
        .items_center()
        .rounded_md()
        .cursor_pointer()
        .hover(|row| row.bg(cx.theme().list_hover))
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
                .children((!tags.is_empty()).then(|| {
                    div()
                        .text_xs()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(cx.theme().muted_foreground)
                        .child(tags)
                })),
        )
        .child(
            Button::new(SharedString::from(format!("snippet-edit-{id}")))
                .ghost()
                .xsmall()
                .icon(ui::icon(IconName::Pencil))
                .tooltip(i18n::t("snippets.editTooltip"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.edit_snippet(&edit_id, window, cx);
                })),
        )
        .child(
            Button::new(SharedString::from(format!("snippet-delete-{id}")))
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
        .into_any_element()
}
