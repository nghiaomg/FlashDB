//! What the classic view shows while no tab is open: the tools, tables and
//! recent queries of the active connection, or the saved connections.

use crate::app::palette_rank::search;
use crate::app::{AppView, parse_hex_color};
use crate::core::model::driver::Driver;
use crate::core::sql::dialect::driver_label;
use crate::core::storage::prefs;
use crate::i18n;
use crate::ui;
use crate::ui::logo::driver_logo;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;

/// How many tables and queries the page lists.
const LISTED: usize = 10;

#[derive(Clone, Copy)]
enum Tool {
    Monitor,
    Health,
    NewTable,
    Builder,
    Diagram,
    Compare,
    Lint,
    Backup,
    Profile,
}

impl Tool {
    fn face(self) -> (&'static str, &'static str, IconName) {
        match self {
            Tool::Monitor => ("home-monitor", "monitor.title", IconName::Activity),
            Tool::Health => ("home-health", "admin.health", IconName::HeartPulse),
            Tool::Builder => ("home-builder", "builder.title", IconName::Blocks),
            Tool::NewTable => ("home-new-table", "admin.newTable", IconName::Table2),
            Tool::Diagram => ("home-diagram", "er.title", IconName::Network),
            Tool::Compare => ("home-compare", "diff.title", IconName::Replace),
            Tool::Lint => ("home-lint", "lint.title", IconName::ShieldCheck),
            Tool::Backup => ("home-backup", "backup.title", IconName::HardDrive),
            Tool::Profile => ("home-profile", "profile.title", IconName::Cpu),
        }
    }
}

impl AppView {
    pub(super) fn render_home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self
            .active_connection
            .as_ref()
            .and_then(|id| self.profile(id))
            .cloned();
        let page = v_flex().w_full().max_w(px(1040.)).mx_auto().p_8().gap_6();
        let page = match active {
            Some(profile) => {
                let id = profile.config.id.clone();
                let driver = profile.config.driver;
                let mut subtitle = driver_label(driver).to_string();
                if !profile.config.host.is_empty() {
                    subtitle.push_str(&format!(" · {}", profile.config.host));
                }
                // A file by its name: the whole path is in the edit dialog.
                let database = match driver {
                    Driver::DuckDb | Driver::Sqlite => {
                        std::path::Path::new(&profile.config.database)
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_default()
                    }
                    _ => profile.config.database.clone(),
                };
                if !database.is_empty() {
                    subtitle.push_str(&format!(" · {database}"));
                }
                let new_query = Button::new("empty-action")
                    .primary()
                    .icon(ui::icon(IconName::SquareTerminal))
                    .label(i18n::t("tabs.newQuery"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.new_query_tab(None, window, cx)),
                    );
                page.child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap_4()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .gap_3()
                                .items_center()
                                .child(driver_logo(driver, px(40.), cx))
                                .child(heading(profile.config.name.clone(), subtitle, cx)),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                // MongoDB and Redis have no grid of tools.
                                .children((!driver.is_sql()).then(|| {
                                    Button::new("home-backup")
                                        .outline()
                                        .icon(ui::icon(IconName::HardDrive))
                                        .label(i18n::t("backup.title"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_backup(window, cx)
                                        }))
                                }))
                                .child(new_query),
                        ),
                )
                .children(self.render_tools(driver, cx))
                // Two columns of one width and one height.
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap_3()
                        .child(self.render_home_tables(&id, cx))
                        .child(self.render_recent_queries(&id, cx)),
                )
            }
            // Chats are left from connections that are gone.
            None if self.profiles.is_empty() => {
                return div().id("home").size_full().child(self.render_start(cx));
            }
            None => page
                .child(heading(
                    i18n::t("empty.noConnectionTitle"),
                    i18n::t("empty.noConnectionDescription"),
                    cx,
                ))
                .child(self.render_home_connections(cx))
                .child(self.render_export_connections(cx)),
        };
        div().id("home").size_full().overflow_y_scroll().child(page)
    }

    /// The tools of a connection in three columns. Every driver that has any
    /// has a multiple of three, so no line is left ragged.
    fn render_tools(&self, driver: Driver, cx: &mut Context<Self>) -> Option<Div> {
        let mut tools = Vec::new();
        if driver == Driver::Postgres {
            tools.extend([Tool::Monitor, Tool::Health, Tool::NewTable]);
        }
        if driver.is_sql() {
            tools.extend([
                Tool::Builder,
                Tool::Diagram,
                Tool::Compare,
                Tool::Lint,
                Tool::Backup,
                Tool::Profile,
            ]);
        }
        if tools.is_empty() {
            return None;
        }
        let cells: Vec<AnyElement> = tools
            .into_iter()
            .map(|tool| {
                let (id, label, icon) = tool.face();
                tile(id)
                    .child(ui::icon(icon).text_color(cx.theme().muted_foreground))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(i18n::t(label)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| match tool {
                        Tool::Monitor => this.open_server_monitor(window, cx),
                        Tool::Health => this.open_table_health(cx),
                        Tool::Builder => this.open_query_builder(window, cx),
                        Tool::NewTable => this.open_table_designer(window, cx),
                        Tool::Diagram => this.open_er_diagram(window, cx),
                        Tool::Compare => this.open_diff(window, cx),
                        Tool::Lint => this.open_schema_lint(window, cx),
                        Tool::Backup => this.open_backup(window, cx),
                        Tool::Profile => this.open_profile(window, cx),
                    }))
                    .into_any_element()
            })
            .collect();
        Some(ui::cell_grid(3, cells, cx))
    }

    fn render_home_tables(&self, connection_id: &str, cx: &mut Context<Self>) -> Div {
        let locations = self
            .schemas
            .get(connection_id)
            .map(|cache| cache.borrow().locations.clone())
            .unwrap_or_default();
        let total = locations.len();
        let title = format!("{} ({total})", i18n::t("classic.tables"));
        let mut panel = panel(title, IconName::Table2, cx);
        if locations.is_empty() {
            panel = panel.child(empty_line(i18n::t("classic.noTables"), cx));
        }
        let panel = panel.children(locations.into_iter().take(LISTED).enumerate().map(
            |(index, (schema, table))| {
                line(("home-table", index))
                    .child(
                        // The button centres its content; this row starts left.
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_start()
                            .gap_1()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{schema} /")),
                            )
                            .child(div().min_w_0().text_ellipsis().child(table.clone())),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_table(schema.clone(), table.clone(), window, cx)
                    }))
            },
        ));
        // Only the first tables are listed here; the dialog lists them all.
        if total > LISTED {
            let connection_id = connection_id.to_string();
            panel.child(
                Button::new("home-show-all-tables")
                    .ghost()
                    .small()
                    .label(i18n::tv("classic.showAll", &[("count", total.to_string())]))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_all_tables(connection_id.clone(), window, cx)
                    })),
            )
        } else {
            panel
        }
    }

    /// Every table of the connection in a dialog that filters as one types.
    fn open_all_tables(
        &mut self,
        connection_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tables: Vec<(String, String)> = self
            .schemas
            .get(&connection_id)
            .map(|cache| cache.borrow().locations.clone())
            .unwrap_or_default();
        let entries: Vec<(String, String)> = tables
            .iter()
            .map(|(schema, table)| (table.clone(), schema.clone()))
            .collect();
        let delegate = TableListDelegate {
            app: cx.weak_entity(),
            matches: search(&entries, "", usize::MAX),
            selected: Some(IndexPath::default()),
            tables,
            entries,
        };
        let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(true));
        let focused = list.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("classic.tables"))
                .width(px(560.))
                .child(
                    div()
                        .h(px(360.))
                        .child(List::new(&list).search_placeholder(i18n::t("classic.search"))),
                )
        });
        // After the dialog takes focus itself.
        window.defer(cx, move |window, cx| {
            focused.update(cx, |list, cx| list.focus(window, cx));
        });
    }

    fn render_recent_queries(&self, connection_id: &str, cx: &mut Context<Self>) -> Div {
        let recent: Vec<String> = prefs::query_history(&self.backend.store)
            .into_iter()
            .filter(|entry| entry.connection_id == connection_id)
            .take(LISTED)
            .map(|entry| entry.sql)
            .collect();
        let mut panel = panel(i18n::t("classic.recent"), IconName::Clock, cx);
        if recent.is_empty() {
            panel = panel.child(empty_line(i18n::t("classic.noRecent"), cx));
        }
        let id = connection_id.to_string();
        panel.children(recent.into_iter().enumerate().map(|(index, sql)| {
            // The starter comment says nothing about the query.
            let summary = sql
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .flat_map(str::split_whitespace)
                .collect::<Vec<_>>()
                .join(" ");
            let id = id.clone();
            line(("home-query", index))
                .tooltip(sql.clone())
                .child(
                    h_flex().w_full().min_w_0().justify_start().child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(ui::MONO)
                            .text_xs()
                            .child(summary),
                    ),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.new_query_tab_on(id.clone(), Some(sql.clone()), window, cx)
                }))
        }))
    }

    /// Saves the saved connections as a file a team can import. Passwords stay out.
    fn render_export_connections(&self, cx: &mut Context<Self>) -> Div {
        h_flex().justify_end().child(
            Button::new("home-export-connections")
                .ghost()
                .small()
                .icon(ui::icon(IconName::Save))
                .label(i18n::t("connections.export"))
                .on_click(cx.listener(|this, _, _, cx| this.export_connections(cx))),
        )
    }

    /// The saved connections in two columns, with the add cell last.
    fn render_home_connections(&self, cx: &mut Context<Self>) -> Div {
        let mut cells: Vec<AnyElement> = self
            .profiles
            .iter()
            .enumerate()
            .map(|(index, profile)| {
                let id = profile.config.id.clone();
                let accent = rgb(parse_hex_color(&profile.accent()));
                tile(("home-connection", index))
                    .h(px(56.))
                    .child(
                        // The button centres its content, so the row is
                        // full width and starts at the left edge.
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_start()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(10.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(accent),
                            )
                            .child(driver_logo(profile.config.driver, px(28.), cx))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .child(div().child(profile.config.name.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "{} · {}",
                                                driver_label(profile.config.driver),
                                                profile.env_name()
                                            )),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(id.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        cells.push(
            tile("home-add-connection")
                .h(px(56.))
                .child(ui::icon(IconName::Plus).text_color(cx.theme().muted_foreground))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(i18n::t("chat.addConnection")),
                )
                .on_click(
                    cx.listener(|this, _, window, cx| {
                        this.open_connection_dialog(None, window, cx)
                    }),
                )
                .into_any_element(),
        );
        ui::cell_grid(2, cells, cx)
    }
}

fn heading(title: String, subtitle: String, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(subtitle),
        )
}

/// A cell to click. It is a button, so the keyboard reaches it and Enter and
/// Space press it.
fn tile(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .ghost()
        .w_full()
        .h(px(44.))
        .px_3()
        .gap_2()
        .rounded_none()
        .justify_start()
}

/// A titled list, one of the two columns under the tools. Its heading has a
/// hairline under it; the list needs no frame of its own.
fn panel(title: String, icon: IconName, cx: &App) -> Div {
    v_flex().min_w_0().gap_1().child(
        h_flex()
            .gap_2()
            .px_2()
            .pb_2()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(ui::icon(icon)),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title)),
    )
}

/// One row of a list: a button, so it takes the keyboard too.
fn line(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .ghost()
        .h(px(30.))
        .px_2()
        .gap_1()
        .w_full()
        .rounded_md()
        .justify_start()
}

fn empty_line(text: String, cx: &App) -> Div {
    div()
        .px_2()
        .py_1()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// The tables of a connection in the dialog that lists them all.
struct TableListDelegate {
    app: WeakEntity<AppView>,
    /// `(schema, table)` of each table.
    tables: Vec<(String, String)>,
    /// `(table, schema)` of each table, the label and detail the search reads.
    entries: Vec<(String, String)>,
    matches: Vec<usize>,
    selected: Option<IndexPath>,
}

impl ListDelegate for TableListDelegate {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.matches = search(&self.entries, query, usize::MAX);
        self.selected = (!self.matches.is_empty()).then(IndexPath::default);
        cx.notify();
        Task::ready(())
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (table, schema) = self.entries.get(*self.matches.get(ix.row)?)?.clone();
        Some(
            ListItem::new(ix.row)
                .selected(self.selected == Some(ix))
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .justify_between()
                        .child(table)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(schema),
                        ),
                ),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
        cx.notify();
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(&index) = self.selected.and_then(|ix| self.matches.get(ix.row)) else {
            return;
        };
        let Some((schema, table)) = self.tables.get(index).cloned() else {
            return;
        };
        let app = self.app.clone();
        // Close first, so the table's tab is not opened under the dialog.
        window.defer(cx, move |window, cx| {
            window.close_dialog(cx);
            let _ = app.update(cx, |app, cx| app.open_table(schema, table, window, cx));
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        window.defer(cx, |window, cx| window.close_dialog(cx));
    }
}
