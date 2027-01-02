//! Left sidebar: saved connections grouped by environment, the schema explorer
//! of the active connection, and the snippets panel. Port of `Sidebar.svelte`,
//! `ConnectionList.svelte` and `SidebarTree.svelte`.

use crate::app::{AppView, TabBody, parse_hex_color};
use crate::core::model::driver::Driver;
use crate::core::model::profile::Environment;
use crate::core::sql::dialect::driver_label;
use crate::features::settings::page::Section;
use crate::i18n;
use crate::ui;
use crate::ui::logo::driver_logo;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashSet;

const SIDEBAR_WIDTH: f32 = 280.;

/// Row height shared by the section headers, so the groups line up.
const HEADER_HEIGHT: f32 = 28.;
/// Row height of a saved connection.
const CONNECTION_HEIGHT: f32 = 40.;

thread_local! {
    /// Sections folded away: an environment's group or the explorer. Kept for
    /// the session; the sidebar is drawn again on every frame.
    static COLLAPSED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn is_collapsed(key: &str) -> bool {
    COLLAPSED.with(|set| set.borrow().contains(key))
}

/// Folds a section that is open, or opens one that is folded.
fn toggle_collapsed(key: &str) {
    COLLAPSED.with(|set| {
        let mut set = set.borrow_mut();
        if !set.remove(key) {
            set.insert(key.to_string());
        }
    });
}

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
            // Same place as the Chat/Classic switch in the chat sidebar.
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .flex_shrink_0()
                    .child(self.render_mode_switch(cx)),
            )
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_shrink_0()
                    .pl_3()
                    .pr_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("sidebar.connections")),
                    )
                    .child(
                        Button::new("sidebar-add-connection")
                            .ghost()
                            .xsmall()
                            .icon(ui::icon(IconName::Plus))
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
            .child(self.render_sidebar_footer(cx))
    }

    /// The row at the foot of the sidebar: Activity and Snippets, and Settings
    /// as an icon on the right.
    fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("sidebar-activity")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Activity))
                    .label(i18n::t("activity.title"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_activity(window, cx))),
            )
            .child(
                Button::new("sidebar-snippets")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::BookOpen))
                    .label(i18n::t("titlebar.snippets"))
                    .selected(self.show_snippets)
                    .tooltip(i18n::t("titlebar.toggleSnippets"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_snippets(cx))),
            )
            .child(div().flex_1())
            .child(
                Button::new("sidebar-settings")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Settings))
                    .selected(self.settings.is_some())
                    .tooltip(i18n::t("settings.title"))
                    .on_click(cx.listener(|this, _, window, cx| match this.settings {
                        Some(_) => this.close_settings(window, cx),
                        None => this.open_settings(Section::General, window, cx),
                    })),
            )
    }

    fn render_connection_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter_text(cx);
        let mut groups: Vec<AnyElement> = Vec::new();
        if self.profiles.is_empty() {
            groups.push(
                div()
                    .px_2()
                    .py_2()
                    .text_sm()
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
            let Some(first) = matching.first() else {
                continue;
            };
            // The dot takes the colour of the environment's connections. A
            // filter shows the matches even in a folded group.
            let key = format!("env-{}", environment.key());
            let collapsed = filter.is_empty() && is_collapsed(&key);
            if !groups.is_empty() {
                groups.push(div().h(px(6.)).into_any_element());
            }
            groups.push(self.section_header(
                &key,
                environment.label(),
                Some(matching.len()),
                Some(parse_hex_color(&first.accent())),
                cx,
            ));
            if !collapsed {
                for profile in matching {
                    groups.push(self.render_connection_row(profile, cx).into_any_element());
                }
            }
        }
        v_flex().children(groups)
    }

    /// The heading of a collapsible section: a chevron, an optional colour
    /// dot, the title and the number of items. A click folds or opens it.
    fn section_header(
        &self,
        key: &str,
        title: String,
        count: Option<usize>,
        dot: Option<u32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let chevron = if is_collapsed(key) {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let toggled = key.to_string();
        h_flex()
            .id(SharedString::from(format!("section-{key}")))
            // A tab stop: Enter or Space folds the section, as a click does.
            .tab_index(0)
            .h(px(HEADER_HEIGHT))
            .px_2()
            .gap_1()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().muted))
            .child(div().text_color(muted).child(ui::icon(chevron)))
            .children(dot.map(|dot| {
                div()
                    .size(px(7.))
                    .mx_1()
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(dot))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(title),
            )
            .children(count.map(|count| div().text_xs().text_color(muted).child(count.to_string())))
            .on_click(cx.listener(move |_, _, _, cx| {
                toggle_collapsed(&toggled);
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_connection_row(
        &self,
        profile: &crate::core::model::profile::Profile,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = profile.config.id.clone();
        let is_connected = self.connected.contains(&id);
        let is_active = self.active_connection.as_deref() == Some(id.as_str());
        let accent = rgb(parse_hex_color(&profile.accent()));
        let subtitle = format!(
            "{} · {}",
            driver_label(profile.config.driver),
            if profile.config.driver.is_file() {
                // The row is narrow: the file's name, not where it is.
                std::path::Path::new(&profile.config.database)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| profile.config.database.clone())
            } else {
                format!("{}:{}", profile.config.host, profile.config.port)
            }
        );
        let connect_id = id.clone();
        let edit_profile = profile.clone();

        let app = cx.entity();
        let menu_id = id.clone();
        let menu = Button::new(SharedString::from(format!("menu-{id}")))
            .ghost()
            .xsmall()
            .icon(ui::icon(IconName::Ellipsis))
            .tooltip(i18n::t("sidebar.connectionActions"))
            .accessibility_label(i18n::t("sidebar.connectionActions"))
            .dropdown_menu(move |menu, _, _| {
                let id = menu_id.clone();
                let toggle = id.clone();
                let delete = id.clone();
                let edit = edit_profile.clone();
                let label = if is_connected {
                    "settings.disconnect"
                } else {
                    "settings.connect"
                };
                menu.item(ui::menu_item(&app, i18n::t(label), move |this, _, cx| {
                    if is_connected {
                        this.disconnect(toggle.clone(), cx);
                    } else {
                        this.connect(toggle.clone(), cx);
                    }
                }))
                .item(ui::menu_item(
                    &app,
                    i18n::t("connectionList.editConnection"),
                    move |this, window, cx| {
                        this.open_connection_dialog(Some(edit.clone()), window, cx);
                    },
                ))
                .separator()
                .item(ui::menu_item(
                    &app,
                    i18n::t("settings.delete"),
                    move |this, window, cx| {
                        this.confirm_delete_profile(delete.clone(), window, cx);
                    },
                ))
            });

        // The logo sits in a fixed box, so the names of every row line up.
        let tile = h_flex()
            .size(px(30.))
            .flex_shrink_0()
            .justify_center()
            .items_center()
            .child(driver_logo(profile.config.driver, px(18.), cx));

        h_flex()
            .id(SharedString::from(format!("connection-{id}")))
            // A tab stop: Enter or Space opens it, as a click does.
            .tab_index(0)
            .h(px(CONNECTION_HEIGHT))
            .pl_1()
            .pr_1()
            .gap_2()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().muted))
            // The connection being browsed: a tinted row with the accent bar.
            .when(is_active, |row| row.bg(cx.theme().secondary))
            // A bar on the left marks the connection being browsed.
            .child(
                div()
                    .w(px(3.))
                    .h(px(22.))
                    .flex_shrink_0()
                    .rounded_full()
                    .when(is_active, |bar| bar.bg(accent)),
            )
            .child(tile)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(profile.config.name.clone()),
                            )
                            .when(is_connected, |name| {
                                name.child(
                                    div()
                                        .size(px(6.))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(cx.theme().success),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(cx.theme().muted_foreground)
                            .child(subtitle),
                    ),
            )
            .child(
                // Opening the menu must not also pick the connection.
                div()
                    .id(SharedString::from(format!("menu-area-{id}")))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(menu),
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

    /// Asks before a saved connection is deleted: the saved details are gone
    /// for good, so the menu item only opens this dialog.
    fn confirm_delete_profile(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.profile(&id).map(|profile| profile.config.name.clone()) else {
            return;
        };
        let app = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (app, id) = (app.clone(), id.clone());
            let footer = h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("delete-profile-cancel")
                        .outline()
                        .label(i18n::t("common.cancel"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("delete-profile-confirm")
                        .danger()
                        .label(i18n::t("settings.delete"))
                        .on_click(move |_, window, cx| {
                            let _ = app.update(cx, |this, cx| this.delete_profile(&id, cx));
                            window.close_dialog(cx);
                        }),
                );
            dialog
                .title(i18n::tv(
                    "connectionList.deleteTitle",
                    &[("name", name.clone())],
                ))
                .width(px(420.))
                .child(i18n::t("connectionList.deleteBody"))
                .footer(footer)
        });
    }

    /// A small heading between the groups of an expanded schema or table.
    fn render_section(&self, label: String, cx: &mut Context<Self>) -> AnyElement {
        div()
            .pl_2()
            .pt_2()
            .pb_0p5()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(label.to_uppercase())
            .into_any_element()
    }

    /// One table or view of an expanded schema. Its chevron shows the columns
    /// and indexes; the row itself opens the table.
    fn render_table_node(
        &self,
        schema: &str,
        table: &crate::app::explorer::TableNode,
        can_rename: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let name = table.name.clone();
        let shown = self.tabs.iter().any(|tab| {
            Some(tab.id) == self.active_tab
                && matches!(&tab.body, TabBody::Table(view)
                    if view.schema == schema && view.table == name)
        });
        let (open_schema, open_table) = (schema.to_string(), name.clone());
        let (expand_schema, expand_table) = (schema.to_string(), name.clone());
        let (rename_schema, rename_table) = (schema.to_string(), name.clone());
        let chevron = if table.expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let icon = if table.view {
            IconName::Eye
        } else {
            IconName::Table2
        };
        let row = h_flex()
            .id(SharedString::from(format!("table-{schema}.{name}")))
            // A tab stop: Enter or Space opens the table, as a click does.
            .tab_index(0)
            .pr_1()
            .h(px(26.))
            .gap_1()
            .items_center()
            .rounded_md()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().muted))
            .when(shown, |row| row.bg(cx.theme().secondary))
            .child(
                Button::new(SharedString::from(format!("expand-{schema}.{name}")))
                    .ghost()
                    .xsmall()
                    .icon(ui::icon(chevron))
                    .tooltip(i18n::t("explorer.expandTable"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Opening the columns must not also open the table.
                        cx.stop_propagation();
                        this.toggle_table_node(expand_schema.clone(), expand_table.clone(), cx);
                    })),
            )
            .child(div().text_color(muted).child(ui::icon(icon)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(name.clone()),
            )
            // Always shown, so the rename can be found and reached by keyboard.
            .when(can_rename, |row| {
                row.child(
                    Button::new(SharedString::from(format!("rename-{schema}.{name}")))
                        .ghost()
                        .xsmall()
                        .icon(ui::icon(IconName::Pencil))
                        .tooltip(i18n::t("explorer.renameTable"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // The rename must not also open the table.
                            cx.stop_propagation();
                            this.open_rename_table_dialog(
                                rename_schema.clone(),
                                rename_table.clone(),
                                window,
                                cx,
                            );
                        })),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_table(open_schema.clone(), open_table.clone(), window, cx);
            }));
        let mut lines: Vec<AnyElement> = vec![row.into_any_element()];
        if table.expanded {
            match &table.detail {
                None => lines.push(
                    div()
                        .pl(px(36.))
                        .py_1()
                        .text_sm()
                        .text_color(muted)
                        .child(i18n::t("connectionList.connecting"))
                        .into_any_element(),
                ),
                Some(detail) => {
                    if !detail.columns.is_empty() {
                        lines
                            .push(self.render_section(i18n::t("explorer.columns").to_string(), cx));
                        for (column, data_type) in &detail.columns {
                            lines.push(
                                h_flex()
                                    .pl(px(36.))
                                    .pr_1()
                                    .h(px(22.))
                                    .gap_2()
                                    .items_center()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(column.clone()),
                                    )
                                    .child(div().text_color(muted).child(data_type.clone()))
                                    .into_any_element(),
                            );
                        }
                    }
                    if !detail.indexes.is_empty() {
                        lines
                            .push(self.render_section(i18n::t("explorer.indexes").to_string(), cx));
                        for index in &detail.indexes {
                            lines.push(
                                h_flex()
                                    .pl(px(36.))
                                    .pr_1()
                                    .h(px(22.))
                                    .gap_1()
                                    .items_center()
                                    .text_xs()
                                    .child(div().text_color(muted).child(ui::icon(IconName::Key)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(index.clone()),
                                    )
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
        }
        v_flex().children(lines).into_any_element()
    }

    /// A function or procedure of an expanded schema; its row shows the source.
    fn render_routine(
        &self,
        schema: &str,
        routine: &crate::app::explorer::RoutineNode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (schema_name, name, kind) = (
            schema.to_string(),
            routine.name.clone(),
            routine.kind.clone(),
        );
        h_flex()
            .id(SharedString::from(format!(
                "routine-{schema}.{}",
                routine.name
            )))
            .pl_2()
            .pr_1()
            .h(px(26.))
            .gap_2()
            .items_center()
            .rounded_md()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().muted))
            .child(div().text_color(muted).child(ui::icon(IconName::Braces)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(routine.name.clone()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_source(&schema_name, "", &name, &kind, window, cx);
            }))
            .into_any_element()
    }

    /// A trigger of an expanded schema, with the table it is on; its row shows
    /// the definition.
    fn render_trigger(
        &self,
        schema: &str,
        trigger: &crate::app::explorer::TriggerNode,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (schema_name, table, name) = (
            schema.to_string(),
            trigger.table.clone(),
            trigger.name.clone(),
        );
        h_flex()
            .id(SharedString::from(format!(
                "trigger-{schema}.{}",
                trigger.name
            )))
            .pl_2()
            .pr_1()
            .h(px(26.))
            .gap_2()
            .items_center()
            .rounded_md()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().muted))
            .child(div().text_color(muted).child(ui::icon(IconName::Bolt)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(trigger.name.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(trigger.table.clone()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_source(&schema_name, &table, &name, "trigger", window, cx);
            }))
            .into_any_element()
    }

    /// The database the active SQL connection uses, which opens a list of the
    /// others on its server. Other kinds of connection have no such choice.
    fn render_database_switch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let connection = self.active_connection.as_deref()?;
        if !matches!(
            self.table_driver(connection),
            Driver::Postgres | Driver::MySql
        ) {
            return None;
        }
        let current = self.explorer.database.clone();
        let database = current
            .clone()
            .unwrap_or_else(|| i18n::t("sidebar.chooseDatabase").to_string());
        let connection_name = self
            .profile(connection)
            .map(|profile| profile.config.name.clone())
            .unwrap_or_default();
        let label = if connection_name.is_empty() {
            database
        } else {
            format!("{connection_name} • {database}")
        };
        let button = tool_row(
            "sidebar-database",
            Some(IconName::Database),
            label,
            false,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_database_menu(cx)));
        let mut column = v_flex().w_full().child(button);
        if self.explorer.database_menu {
            let muted = cx.theme().muted_foreground;
            let list = match &self.explorer.databases {
                None => div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("connectionList.connecting"))
                    .into_any_element(),
                Some(names) => v_flex()
                    .id("sidebar-databases")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .children(names.iter().enumerate().map(|(index, name)| {
                        let picked = name.clone();
                        let chosen = current.as_deref() == Some(name.as_str());
                        tool_row(
                            ("sidebar-database-row", index),
                            None,
                            name.clone(),
                            chosen,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_database(picked.clone(), cx);
                        }))
                    }))
                    .into_any_element(),
            };
            column = column.child(list);
        }
        Some(column.into_any_element())
    }

    fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        let muted = cx.theme().muted_foreground;
        // Renaming a table is offered only for SQL connections, as in the Svelte explorer.
        let can_rename = self
            .active_connection
            .as_deref()
            .is_some_and(|connection| self.table_driver(connection).is_sql());
        match &self.explorer.schemas {
            None => {
                let text = if self.active_connection.is_some() {
                    i18n::t("connectionList.connecting")
                } else {
                    i18n::t("explorer.pickConnection")
                };
                rows.push(
                    div()
                        .px_3()
                        .py_2()
                        .text_sm()
                        .text_color(muted)
                        .child(text)
                        .into_any_element(),
                );
            }
            Some(schemas) => {
                if schemas.is_empty() {
                    rows.push(
                        div()
                            .px_3()
                            .py_2()
                            .text_sm()
                            .text_color(muted)
                            .child(i18n::t("explorer.noSchemas"))
                            .into_any_element(),
                    );
                }
                for schema in schemas {
                    let name = schema.name.clone();
                    let chevron = if schema.expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    };
                    let toggle_name = name.clone();
                    let count = schema.objects.as_ref().map(|objects| objects.tables.len());
                    rows.push(
                        h_flex()
                            .id(SharedString::from(format!("schema-{name}")))
                            .mx_1()
                            .px_2()
                            .h(px(26.))
                            .gap_2()
                            .items_center()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|row| row.bg(cx.theme().muted))
                            .child(div().text_color(muted).child(ui::icon(chevron)))
                            .child(div().text_color(muted).child(ui::icon(IconName::Folder)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name.clone()),
                            )
                            .children(count.map(|count| {
                                div().text_xs().text_color(muted).child(count.to_string())
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_schema(toggle_name.clone(), cx);
                            }))
                            .into_any_element(),
                    );
                    if schema.expanded {
                        match &schema.objects {
                            None => rows.push(
                                div()
                                    .pl(px(36.))
                                    .py_1()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(i18n::t("connectionList.connecting"))
                                    .into_any_element(),
                            ),
                            Some(objects) => {
                                let mut children: Vec<AnyElement> = Vec::new();
                                for table in &objects.tables {
                                    children
                                        .push(self.render_table_node(&name, table, can_rename, cx));
                                }
                                if objects.truncated {
                                    children.push(
                                        div()
                                            .pl(px(36.))
                                            .py_1()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(i18n::tv(
                                                "redis.keysCapped",
                                                &[(
                                                    "count",
                                                    crate::core::engine::redis_driver::MAX_SCAN_KEYS
                                                        .to_string(),
                                                )],
                                            ))
                                            .into_any_element(),
                                    );
                                }
                                if !objects.routines.is_empty() {
                                    children.push(self.render_section(
                                        i18n::t("explorer.functions").to_string(),
                                        cx,
                                    ));
                                    for routine in &objects.routines {
                                        children.push(self.render_routine(&name, routine, cx));
                                    }
                                }
                                if !objects.triggers.is_empty() {
                                    children.push(self.render_section(
                                        i18n::t("explorer.triggers").to_string(),
                                        cx,
                                    ));
                                    for trigger in &objects.triggers {
                                        children.push(self.render_trigger(&name, trigger, cx));
                                    }
                                }
                                // A guide line ties the objects to their schema.
                                rows.push(
                                    v_flex()
                                        .ml(px(20.))
                                        .mr_1()
                                        .border_l_1()
                                        .border_color(cx.theme().border)
                                        .children(children)
                                        .into_any_element(),
                                );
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
                tool_row(
                    "sidebar-monitor",
                    Some(IconName::Activity),
                    i18n::t("sidebar.monitor").to_string(),
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_diagnostics(cx)))
            });
        // The PL/pgSQL debugger, for PostgreSQL connections.
        let debugger = self
            .active_connection
            .as_deref()
            .filter(|connection| self.table_driver(connection) == Driver::Postgres)
            .map(|_| {
                tool_row(
                    "sidebar-debugger",
                    Some(IconName::Play),
                    i18n::t("sidebar.debugger").to_string(),
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_debugger(window, cx)))
            });
        // The schema count shows once the server has listed the schemas.
        let count = self.explorer.schemas.as_ref().map(Vec::len);
        let collapsed = is_collapsed("explorer");
        let header = self.section_header(
            "explorer",
            i18n::t("sidebar.explorer").to_string(),
            count,
            None,
            cx,
        );
        let mut section = v_flex()
            .id("explorer")
            .min_h_0()
            .mt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(header);
        if !collapsed {
            // Redis keys are listed by pattern, so the box that sets it shows for Redis only.
            let key_box = self
                .active_connection
                .as_deref()
                .filter(|connection| self.table_driver(connection) == Driver::Redis)
                .map(|_| {
                    div()
                        .px_2()
                        .pb_1()
                        .flex_shrink_0()
                        .child(Input::new(&self.key_filter).small().cleanable(true))
                });
            let body = v_flex()
                .flex_1()
                .min_h_0()
                .children(key_box)
                .children(
                    self.render_database_switch(cx)
                        .map(|switch| div().px_1().pb_1().child(switch)),
                )
                .children((monitor.is_some() || debugger.is_some()).then(|| {
                    v_flex()
                        .flex_shrink_0()
                        .px_1()
                        .pb_1()
                        .children(monitor)
                        .children(debugger)
                }))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .id("sidebar-scroll")
                        .px_1()
                        .overflow_y_scrollbar()
                        .child(v_flex().gap_px().children(rows)),
                );
            section = section.flex_1().child(body);
        }
        section
    }
}

/// A full-width sidebar row: the same font, size and spacing for every tool
/// and database entry. The selected row is filled with the accent colour.
fn tool_row(
    id: impl Into<ElementId>,
    icon: Option<IconName>,
    label: String,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .id(id)
        .w_full()
        .h(px(26.))
        .px_2()
        .gap_2()
        .rounded_md()
        .text_sm()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .cursor_pointer()
        .when(selected, |row| {
            row.bg(cx.theme().accent)
                .text_color(cx.theme().accent_foreground)
        })
        .when(!selected, |row| {
            row.hover(|style| style.bg(cx.theme().secondary))
        })
        .child(
            div()
                .w(px(14.))
                .flex_shrink_0()
                .text_color(muted)
                .children(icon.map(ui::icon)),
        )
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::{is_collapsed, toggle_collapsed};

    #[test]
    fn a_section_folds_and_opens_again() {
        let key = "test-section";
        assert!(!is_collapsed(key));
        toggle_collapsed(key);
        assert!(is_collapsed(key));
        toggle_collapsed(key);
        assert!(!is_collapsed(key));
    }
}
