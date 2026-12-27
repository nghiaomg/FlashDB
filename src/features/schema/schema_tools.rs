//! The ER diagram tab and the schema check dialog. Ports of `ErDiagramView.svelte`
//! and the lint tab of `SeedLintDrawer.svelte`.

use crate::app::{AppView, Mode, Tab, TabBody, run_backend};
use crate::core::model::driver::Driver;
use crate::core::model::snapshot::{Snapshot, TableInfo};
use crate::core::service::Backend;
use crate::core::snapshot;
use crate::features::schema::er_diagram::{Diagram, HEADER_HEIGHT, NODE_WIDTH, ROW_HEIGHT, layout};
use crate::features::schema::schema_lint::{Finding, Severity, lint};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

/// More boxes than this cannot be read.
const DIAGRAM_TABLES: usize = 40;
const LINTED_TABLES: usize = 200;

/// The diagram of one connection, in a tab of its own.
pub struct ErTab {
    pub connection_id: String,
    view: Entity<ErView>,
}

impl ErTab {
    pub fn render(&self) -> AnyElement {
        self.view.clone().into_any_element()
    }
}

struct ErView {
    app: WeakEntity<AppView>,
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    tables: Vec<TableInfo>,
    diagram: Diagram,
    truncated: bool,
    zoom: f32,
    /// Loading or failure text while there is no diagram.
    status: Option<SharedString>,
}

impl ErView {
    /// Reads the tables, again if they were read before.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.status = Some(i18n::t("er.loading").into());
        let (id, driver) = (self.connection_id.clone(), self.driver);
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { snapshot::load(&backend, &id, driver, DIAGRAM_TABLES).await },
            |this: &mut ErView, snapshot, cx| {
                this.show(snapshot);
                cx.notify();
            },
        );
        cx.notify();
    }

    fn show(&mut self, snapshot: Result<Snapshot, String>) {
        match snapshot {
            Ok(snapshot) => {
                self.status = snapshot
                    .tables
                    .is_empty()
                    .then(|| i18n::t("er.empty").into());
                self.diagram = layout(&snapshot.tables);
                self.truncated = snapshot.truncated;
                self.tables = snapshot.tables;
            }
            Err(error) => self.status = Some(error.into()),
        }
    }

    fn node(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let table = &self.tables[index];
        let node = &self.diagram.nodes[index];
        let zoom = self.zoom;
        let (schema, name) = (table.schema.clone(), table.name.clone());
        let columns = table.columns.iter().map(|(column, kind)| {
            let key = table.primary_key.contains(column);
            h_flex()
                .h(px(ROW_HEIGHT * zoom))
                .px_2()
                .gap_2()
                .justify_between()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(
                    div()
                        .when(key, |name| name.font_weight(FontWeight::BOLD))
                        .child(column.clone()),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(kind.clone()),
                )
        });
        v_flex()
            .id(("er-node", index))
            .absolute()
            .left(px(node.x * zoom))
            .top(px(node.y * zoom))
            .w(px(NODE_WIDTH * zoom))
            .h(px(node.height * zoom))
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .bg(cx.theme().background)
            .text_size(px(12. * zoom))
            .cursor_pointer()
            .child(
                div()
                    .h(px(HEADER_HEIGHT * zoom))
                    .px_2()
                    .flex()
                    .items_center()
                    .bg(cx.theme().muted)
                    .font_weight(FontWeight::BOLD)
                    .child(format!("{schema}.{name}")),
            )
            .children(columns)
            .on_click(cx.listener(move |this, _, window, cx| {
                let (app, id) = (this.app.clone(), this.connection_id.clone());
                let (schema, name) = (schema.clone(), name.clone());
                window.defer(cx, move |window, cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.open_table_on(id, schema, name, window, cx)
                    });
                });
            }))
    }

    /// The lines between tables, painted beneath the boxes.
    fn edges(&self, cx: &App) -> impl IntoElement {
        let edges = self.diagram.edges.clone();
        let zoom = self.zoom;
        let declared = cx.theme().primary;
        let guessed = cx.theme().muted_foreground;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                for edge in &edges {
                    let at = |x: f32, y: f32| bounds.origin + point(px(x * zoom), px(y * zoom));
                    let (from, to) = (edge.from, edge.to);
                    let (first, second) = if edge.stacked {
                        ((from.0 + 48., from.1), (to.0 + 48., to.1))
                    } else if edge.self_reference {
                        let top = from.1.min(to.1) - 22.;
                        ((from.0 + 64., top), (to.0 - 64., top))
                    } else {
                        let direction = if to.0 >= from.0 { 1. } else { -1. };
                        let bend = ((to.0 - from.0).abs() / 2.).clamp(24., 120.) * direction;
                        ((from.0 + bend, from.1), (to.0 - bend, to.1))
                    };
                    let mut path = PathBuilder::stroke(px(1.5));
                    if edge.inferred {
                        path = path.dash_array(&[px(4.), px(4.)]);
                    }
                    path.move_to(at(from.0, from.1));
                    path.cubic_bezier_to(
                        at(to.0, to.1),
                        at(first.0, first.1),
                        at(second.0, second.1),
                    );
                    if let Ok(path) = path.build() {
                        window.paint_path(path, if edge.inferred { guessed } else { declared });
                    }
                }
            },
        )
        .absolute()
        .size_full()
    }
}

impl Render for ErView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom = self.zoom;
        let step = |id: &'static str, label: &'static str, zoom: f32| {
            Button::new(id)
                .outline()
                .small()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.zoom = zoom.clamp(0.4, 2.);
                    cx.notify();
                }))
        };
        let toolbar = h_flex()
            .gap_2()
            .items_center()
            .child(step("er-out", "−", zoom - 0.2))
            .child(step("er-in", "+", zoom + 0.2))
            .child(step("er-reset", "1:1", 1.))
            .child(
                Button::new("er-refresh")
                    .outline()
                    .small()
                    .label(i18n::t("common.refresh"))
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{:.0}%", zoom * 100.)),
            )
            .when(self.truncated, |row| {
                row.child(div().text_xs().child(i18n::tv(
                    "er.truncated",
                    &[("count", DIAGRAM_TABLES.to_string())],
                )))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("er.legend")),
            );
        let nodes: Vec<_> = (0..self.tables.len())
            .map(|index| self.node(index, cx).into_any_element())
            .collect();
        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .child(toolbar)
            .children(self.status.clone().map(|status| div().child(status)))
            .child(
                div()
                    .id("er-viewport")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_scroll()
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .w(px(self.diagram.width * zoom))
                            .h(px(self.diagram.height * zoom))
                            .child(self.edges(cx))
                            .children(nodes),
                    ),
            )
    }
}

struct LintView {
    findings: Vec<Finding>,
    status: Option<SharedString>,
    truncated: bool,
}

impl Render for LintView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.findings.iter().enumerate().map(|(index, finding)| {
            let color = match finding.severity {
                Severity::Critical => cx.theme().danger,
                Severity::Warning => cx.theme().warning,
                Severity::Info => cx.theme().muted_foreground,
            };
            let fix = finding.fix.clone();
            v_flex()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_xs()
                .child(
                    h_flex()
                        .gap_2()
                        .justify_between()
                        .child(
                            div()
                                .text_color(color)
                                .child(i18n::t(&format!("lint.{}", finding.code))),
                        )
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(finding.target.clone()),
                        ),
                )
                .children(fix.map(|fix| {
                    let copied = fix.clone();
                    h_flex()
                        .gap_2()
                        .justify_between()
                        .child(div().min_w_0().child(fix))
                        .child(
                            Button::new(("lint-copy", index))
                                .ghost()
                                .xsmall()
                                .label(i18n::t("diff.copy"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copied.clone(),
                                    ));
                                }),
                        )
                }))
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .gap_2()
            .children(self.status.clone().map(|status| div().child(status)))
            .when(self.truncated, |view| {
                view.child(div().text_xs().child(i18n::tv(
                    "er.truncated",
                    &[("count", LINTED_TABLES.to_string())],
                )))
            })
            .child(
                v_flex()
                    .id("lint-findings")
                    .h(px(460.))
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

impl AppView {
    /// The active connection, if it speaks SQL; otherwise says why not.
    fn sql_target(&mut self, cx: &mut Context<Self>) -> Option<(String, Driver)> {
        let Some(id) = self.active_connection.clone() else {
            self.set_status(i18n::t("messages.noActiveConnection"));
            cx.notify();
            return None;
        };
        let driver = self.table_driver(&id);
        if matches!(driver, Driver::MongoDb | Driver::Redis) {
            self.set_status(i18n::t("er.unsupported"));
            cx.notify();
            return None;
        }
        Some((id, driver))
    }

    /// Shows the diagram of the active connection in its tab, read anew.
    pub fn open_er_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, _)) = self.sql_target(cx) else {
            return;
        };
        self.set_mode(Mode::Classic, window, cx);
        let existing = self.tabs.iter().find_map(|tab| match &tab.body {
            TabBody::ErDiagram(diagram) if diagram.connection_id == id => Some(tab.id),
            _ => None,
        });
        match existing {
            Some(tab) => self.active_tab = Some(tab),
            None => self.add_er_tab(id, cx),
        }
        if let Some(tab) = self.active_tab {
            self.load_er_tab(tab, cx);
        }
        cx.notify();
    }

    /// A diagram tab with nothing read into it yet.
    pub(crate) fn add_er_tab(&mut self, connection_id: String, cx: &mut Context<Self>) {
        let name = self
            .profile(&connection_id)
            .map(|profile| profile.config.name.clone())
            .unwrap_or_default();
        let view = ErView {
            app: cx.weak_entity(),
            backend: self.backend.clone(),
            driver: self.table_driver(&connection_id),
            connection_id: connection_id.clone(),
            tables: Vec::new(),
            diagram: Diagram::default(),
            truncated: false,
            zoom: 1.,
            status: Some(i18n::t("er.waiting").into()),
        };
        let id = self.next_id();
        self.tabs.push(Tab {
            id,
            title: i18n::tv("er.tabTitle", &[("name", name)]).into(),
            body: TabBody::ErDiagram(ErTab {
                connection_id,
                view: cx.new(|_| view),
            }),
        });
        self.active_tab = Some(id);
    }

    pub(crate) fn load_er_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let view = self.tabs.iter().find_map(|tab| match &tab.body {
            TabBody::ErDiagram(diagram) if tab.id == tab_id => Some(diagram.view.clone()),
            _ => None,
        });
        if let Some(view) = view {
            view.update(cx, |view, cx| view.load(cx));
        }
    }

    /// Checks the tables, and the script in the active query tab.
    pub fn open_schema_lint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, driver)) = self.sql_target(cx) else {
            return;
        };
        let sql = self
            .active_tab
            .and_then(|active| self.tabs.iter().find(|tab| tab.id == active))
            .and_then(|tab| match &tab.body {
                TabBody::Query(query) => Some(query.editor_text(cx)),
                _ => None,
            })
            .unwrap_or_default();
        let backend = self.backend.clone();
        let view =
            cx.new(|cx| {
                run_backend(
                    cx,
                    backend,
                    move |backend| async move {
                        snapshot::load(&backend, &id, driver, LINTED_TABLES).await
                    },
                    move |this: &mut LintView, snapshot: Result<Snapshot, String>, cx| {
                        match snapshot {
                            Ok(snapshot) => {
                                this.findings = lint(driver, &snapshot.tables, &sql);
                                this.truncated = snapshot.truncated;
                                this.status = this
                                    .findings
                                    .is_empty()
                                    .then(|| i18n::t("lint.clean").into());
                            }
                            Err(error) => this.status = Some(error.into()),
                        }
                        cx.notify();
                    },
                );
                LintView {
                    findings: Vec::new(),
                    status: Some(i18n::t("er.loading").into()),
                    truncated: false,
                }
            });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("lint.title"))
                .width(px(760.))
                .child(view.clone())
        });
    }
}
