//! Left sidebar: saved connections grouped by environment, the schema explorer
//! of the active connection, and the snippets panel. Port of `Sidebar.svelte`,
//! `ConnectionList.svelte` and `SidebarTree.svelte`.

use super::{AppView, parse_hex_color};
use crate::backend::db::Driver;
use crate::domain::dialect::driver_label;
use crate::domain::profile::Environment;
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const SIDEBAR_WIDTH: f32 = 280.;

impl AppView {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let snippets_panel = self
            .show_snippets
            .then(|| self.render_snippets(cx).into_any_element());

        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .min_h_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .child(
                h_flex()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i18n::t("sidebar.connections")),
                    )
                    .child(
                        Button::new("sidebar-add-connection")
                            .ghost()
                            .xsmall()
                            .label("+")
                            .tooltip(i18n::t("sidebar.addConnection"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_connection_dialog(None, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .flex_shrink_0()
                    .child(Input::new(&self.filter).small().cleanable(true)),
            )
            .child(
                div()
                    .id("connection-list")
                    .max_h(px(260.))
                    .flex_shrink_0()
                    .overflow_y_scroll()
                    .px_1()
                    .child(self.render_connection_list(cx)),
            )
            .child(self.render_explorer(cx))
            .children(snippets_panel)
    }

    fn render_connection_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter_text(cx);
        let mut groups: Vec<AnyElement> = Vec::new();
        if self.profiles.is_empty() {
            groups.push(
                div()
                    .px_2()
                    .py_2()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("connectionList.noConnections"))
                    .into_any_element(),
            );
        }
        for environment in Environment::ORDER {
            let matching: Vec<_> = self
                .profiles
                .iter()
                .filter(|profile| profile.env == environment)
                .filter(|profile| {
                    filter.is_empty()
                        || profile.config.name.to_ascii_lowercase().contains(&filter)
                        || profile.config.host.to_ascii_lowercase().contains(&filter)
                        || profile
                            .config
                            .database
                            .to_ascii_lowercase()
                            .contains(&filter)
                })
                .collect();
            if matching.is_empty() {
                continue;
            }
            groups.push(
                div()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(environment.label())
                    .into_any_element(),
            );
            for profile in matching {
                groups.push(self.render_connection_row(profile, cx).into_any_element());
            }
        }
        v_flex().gap_px().children(groups)
    }

    fn render_connection_row(
        &self,
        profile: &crate::domain::profile::Profile,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = profile.config.id.clone();
        let is_connected = self.connected.contains(&id);
        let is_active = self.active_connection.as_deref() == Some(id.as_str());
        let accent = rgb(parse_hex_color(&profile.accent()));
        let subtitle = format!(
            "{} · {}",
            driver_label(profile.config.driver),
            if profile.config.driver == crate::backend::db::Driver::DuckDb {
                profile.config.database.clone()
            } else {
                format!("{}:{}", profile.config.host, profile.config.port)
            }
        );
        let connect_id = id.clone();
        let edit_profile = profile.clone();
        let delete_id = id.clone();

        h_flex()
            .id(SharedString::from(format!("connection-{id}")))
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .when(is_active, |this| this.bg(cx.theme().secondary))
            .child(div().size(px(8.)).rounded_full().bg(accent).flex_shrink_0())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::MEDIUM)
                            .child(profile.config.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(cx.theme().muted_foreground)
                            .child(subtitle),
                    ),
            )
            .when(is_connected, |this| {
                this.child(div().text_xs().text_color(cx.theme().success).child("●"))
            })
            .child(
                Button::new(SharedString::from(format!("edit-{id}")))
                    .ghost()
                    .xsmall()
                    .label("✎")
                    .tooltip(i18n::t("connectionList.editConnection"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_connection_dialog(Some(edit_profile.clone()), window, cx);
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("delete-{id}")))
                    .ghost()
                    .xsmall()
                    .label("×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_profile(&delete_id, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.connected.contains(&connect_id) {
                    this.active_connection = Some(connect_id.clone());
                    this.follow_active_connection(cx);
                    this.load_schemas(connect_id.clone(), cx);
                } else {
                    this.connect(connect_id.clone(), cx);
                }
            }))
    }

    fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        // Renaming a table is offered only for SQL connections, as in the Svelte explorer.
        let can_rename = self
            .active_connection
            .as_deref()
            .is_some_and(|connection| self.table_driver(connection).is_sql());
        match &self.explorer.schemas {
            None => {
                if self.active_connection.is_some() {
                    rows.push(
                        div()
                            .px_2()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("connectionList.connecting"))
                            .into_any_element(),
                    );
                }
            }
            Some(schemas) => {
                for schema in schemas {
                    let name = schema.name.clone();
                    let toggle_name = name.clone();
                    rows.push(
                        h_flex()
                            .id(SharedString::from(format!("schema-{name}")))
                            .px_2()
                            .py_px()
                            .gap_1()
                            .items_center()
                            .cursor_pointer()
                            .child(
                                div()
                                    .w(px(12.))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if schema.expanded { "▾" } else { "▸" }),
                            )
                            .child(div().child(name.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_schema(toggle_name.clone(), cx);
                            }))
                            .into_any_element(),
                    );
                    if schema.expanded {
                        match &schema.tables {
                            None => rows.push(
                                div()
                                    .pl(px(28.))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(i18n::t("connectionList.connecting"))
                                    .into_any_element(),
                            ),
                            Some(tables) => {
                                for table in tables {
                                    let schema_name = name.clone();
                                    let table_name = table.clone();
                                    let rename_schema = name.clone();
                                    let rename_table = table.clone();
                                    rows.push(
                                        h_flex()
                                            .id(SharedString::from(format!("table-{name}.{table}")))
                                            .pl(px(28.))
                                            .pr_2()
                                            .py_px()
                                            .gap_1()
                                            .items_center()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .cursor_pointer()
                                            .child(div().flex_1().min_w_0().child(table.clone()))
                                            .when(can_rename, |row| {
                                                row.child(
                                                    Button::new(SharedString::from(format!(
                                                        "rename-{name}.{table}"
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("✎")
                                                    .tooltip(i18n::t("explorer.renameTable"))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            // The rename must not also open the table.
                                                            cx.stop_propagation();
                                                            this.open_rename_table_dialog(
                                                                rename_schema.clone(),
                                                                rename_table.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_table(
                                                    schema_name.clone(),
                                                    table_name.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .into_any_element(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        // The monitor entry appears only for PostgreSQL connections.
        let monitor = self
            .active_connection
            .as_deref()
            .filter(|connection| self.table_driver(connection) == Driver::Postgres)
            .map(|_| {
                Button::new("sidebar-monitor")
                    .ghost()
                    .xsmall()
                    .label(i18n::t("sidebar.monitor"))
                    .on_click(cx.listener(|this, _, _, cx| this.open_diagnostics(cx)))
            });

        v_flex()
            .id("explorer")
            .flex_1()
            .min_h_0()
            .mt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("sidebar.explorer")),
                    )
                    .children(monitor),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sidebar-scroll")
                    .overflow_y_scroll()
                    .child(v_flex().children(rows)),
            )
    }
}
