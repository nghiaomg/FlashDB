//! Diagnostics tab (PostgreSQL only): active queries, lock contention, slow
//! statements, table sizes, unused indexes and cache hit rates. Cancel and
//! terminate actions work on the sessions listed, and a two-second live refresh
//! can be switched on for the two live tools. The tab follows the active
//! connection, as the Svelte version does. Port of `DiagnosticsTab.svelte`.

use crate::app::{AppView, Tab, TabBody, run_backend};
use crate::core::model::driver::Driver;
use crate::core::service::{self, Backend};
use crate::core::sql::pg_objects::Kind;
use crate::features::admin::pg_admin::{self, Catalog};
use crate::i18n;
use crate::ui::grid::{fields_from_reply, rows_from_reply};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::time::Duration;

/// How often the live tools reload while monitoring is on.
const LIVE_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Active,
    Locks,
    Slow,
    Size,
    Unused,
    HitRate,
    Health,
    Objects,
    Roles,
}

const TOOLS: [Tool; 9] = [
    Tool::Active,
    Tool::Locks,
    Tool::Slow,
    Tool::Size,
    Tool::Unused,
    Tool::HitRate,
    Tool::Health,
    Tool::Objects,
    Tool::Roles,
];

impl Tool {
    fn label_key(self) -> &'static str {
        match self {
            Tool::Active => "diagnostics.activeQueries",
            Tool::Locks => "diagnostics.lockContention",
            Tool::Slow => "diagnostics.slowestQueries",
            Tool::Size => "diagnostics.tablesSize",
            Tool::Unused => "diagnostics.unusedIndexes",
            Tool::HitRate => "diagnostics.cacheHitRates",
            Tool::Health => "admin.health",
            Tool::Objects => "admin.objects",
            Tool::Roles => "admin.roles",
        }
    }

    fn title_key(self, locks: LocksMode) -> &'static str {
        match self {
            Tool::Active => "diagnostics.activeQueriesTitle",
            Tool::Locks => match locks {
                LocksMode::Contentions => "diagnostics.lockContentionTitle",
                LocksMode::All => "diagnostics.activeLocksTitle",
            },
            Tool::Slow => "diagnostics.slowestQueriesTitle",
            Tool::Size => "diagnostics.tablesSizeTitle",
            Tool::Unused => "diagnostics.unusedIndexesTitle",
            Tool::HitRate => "diagnostics.cacheHitRatesTitle",
            Tool::Health => "admin.healthTitle",
            Tool::Objects => "admin.objects",
            Tool::Roles => "admin.roles",
        }
    }

    /// Only these two tools offer live monitoring and the actions column.
    fn live(self) -> bool {
        matches!(self, Tool::Active | Tool::Locks)
    }
}

/// Lock view: blocking pairs when there are any, otherwise every held lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocksMode {
    Contentions,
    All,
}

pub struct DiagnosticsTab {
    pub connection_id: Option<String>,
    pub tool: Tool,
    pub rows: Vec<Map<String, Value>>,
    pub fields: Vec<String>,
    pub loading: bool,
    pub error: Option<SharedString>,
    /// Whether `pg_stat_statements` is installed; only the slow-query tool asks.
    pub pg_stat_enabled: Option<bool>,
    pub auto_refresh: bool,
    pub locks_mode: LocksMode,
    /// Kind of object the catalog tool lists.
    pub catalog: Catalog,
    /// Bumped by every load; a reply from an older load is dropped.
    load_seq: u64,
    /// Bumped whenever live refresh starts or stops; an old tick then ends.
    live_seq: u64,
}

impl DiagnosticsTab {
    pub fn new(connection_id: Option<String>) -> Self {
        Self {
            connection_id,
            tool: Tool::Active,
            rows: Vec::new(),
            fields: Vec::new(),
            loading: true,
            error: None,
            pg_stat_enabled: None,
            auto_refresh: false,
            locks_mode: LocksMode::Contentions,
            catalog: Catalog::default(),
            load_seq: 0,
            live_seq: 0,
        }
    }
}

const ACTIVE_SQL: &str = r#"
SELECT
  pid AS "PID",
  usename AS "User",
  client_addr AS "Client IP",
  substring(cast(now() - query_start as text) from 1 for 8) AS "Duration",
  state AS "State",
  query AS "Query"
FROM pg_stat_activity
WHERE state != 'idle' AND query NOT LIKE '%pg_stat_activity%' AND pid != pg_backend_pid()
ORDER BY now() - query_start DESC;
"#;

const LOCKS_SQL: &str = r#"
SELECT
  blocked_locks.pid     AS "Blocked PID",
  blocked_activity.usename  AS "Blocked User",
  blocked_activity.query    AS "Blocked Query",
  blocking_locks.pid    AS "Blocking PID",
  blocking_activity.usename AS "Blocking User",
  blocking_activity.query   AS "Blocking Query",
  blocked_locks.mode    AS "Lock Mode",
  substring(cast(now() - blocked_activity.query_start as text) from 1 for 8) AS "Wait Time"
FROM pg_catalog.pg_locks         blocked_locks
JOIN pg_catalog.pg_stat_activity blocked_activity ON blocked_activity.pid = blocked_locks.pid
JOIN pg_catalog.pg_locks         blocking_locks
    ON blocking_locks.locktype = blocked_locks.locktype
    AND blocking_locks.database IS NOT DISTINCT FROM blocked_locks.database
    AND blocking_locks.relation IS NOT DISTINCT FROM blocked_locks.relation
    AND blocking_locks.page IS NOT DISTINCT FROM blocked_locks.page
    AND blocking_locks.tuple IS NOT DISTINCT FROM blocked_locks.tuple
    AND blocking_locks.virtualxid IS NOT DISTINCT FROM blocked_locks.virtualxid
    AND blocking_locks.transactionid IS NOT DISTINCT FROM blocked_locks.transactionid
    AND blocking_locks.classid IS NOT DISTINCT FROM blocked_locks.classid
    AND blocking_locks.objid IS NOT DISTINCT FROM blocked_locks.objid
    AND blocking_locks.objsubid IS NOT DISTINCT FROM blocked_locks.objsubid
    AND blocking_locks.pid != blocked_locks.pid
JOIN pg_catalog.pg_stat_activity blocking_activity ON blocking_activity.pid = blocking_locks.pid
WHERE NOT blocked_locks.granted;
"#;

const LOCKS_ALL_SQL: &str = r#"
SELECT
  l.pid AS "PID",
  a.usename AS "User",
  l.locktype AS "Lock Type",
  l.mode AS "Lock Mode",
  l.granted AS "Granted",
  a.query AS "Active Query"
FROM pg_locks l
JOIN pg_stat_activity a ON a.pid = l.pid
WHERE l.pid != pg_backend_pid()
ORDER BY l.pid;
"#;

const EXTENSION_CHECK_SQL: &str =
    "SELECT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'pg_stat_statements') AS enabled;";

const STAT_COLUMNS_SQL: &str = "SELECT column_name FROM information_schema.columns WHERE table_name = 'pg_stat_statements' AND column_name = 'total_exec_time';";

const SIZE_SQL: &str = r#"
SELECT
  schemaname AS "Schema",
  relname AS "Table Name",
  pg_size_pretty(pg_total_relation_size(relid)) AS "Total Size",
  pg_size_pretty(pg_relation_size(relid)) AS "Table Size",
  pg_size_pretty(pg_total_relation_size(relid) - pg_relation_size(relid)) AS "Index Size",
  n_live_tup AS "Row Estimate"
FROM pg_stat_user_tables
ORDER BY pg_total_relation_size(relid) DESC
LIMIT 20;
"#;

const UNUSED_SQL: &str = r#"
SELECT
  schemaname AS "Schema",
  relname AS "Table",
  indexrelname AS "Index Name",
  idx_scan AS "Index Scans"
FROM pg_stat_user_indexes
JOIN pg_index USING(indexrelid)
WHERE idx_scan = 0 AND indisunique = 'f'
ORDER BY indexrelname;
"#;

const HIT_RATE_SQL: &str = r#"
SELECT
  'Index Hit Rate' AS "Metric",
  coalesce(round(100.0 * sum(idx_blks_hit) / nullif(sum(idx_blks_hit + idx_blks_read), 0), 2), 0.0) AS "Rate (%)"
FROM pg_statio_user_indexes
UNION ALL
SELECT
  'Table Cache Hit Rate' AS "Metric",
  coalesce(round(100.0 * sum(heap_blks_hit) / nullif(sum(heap_blks_hit + heap_blks_read), 0), 2), 0.0) AS "Rate (%)"
FROM pg_statio_user_tables;
"#;

fn slow_sql(total: &str, mean: &str) -> String {
    format!(
        r#"
SELECT
  calls AS "Calls",
  round({total}::numeric, 2) AS "Total Time (ms)",
  round({mean}::numeric, 2) AS "Mean Time (ms)",
  rows AS "Rows",
  query AS "Query Template"
FROM pg_stat_statements
ORDER BY {total} DESC
LIMIT 20;
"#
    )
}

/// Result of one load, ready to show.
struct Loaded {
    rows: Vec<Map<String, Value>>,
    fields: Vec<String>,
    locks_mode: LocksMode,
    pg_stat_enabled: Option<bool>,
}

fn succeeded(reply: &Value) -> bool {
    reply["ok"].as_bool() == Some(true)
}

/// The database's own message when it gave one, otherwise the translated fallback.
fn failure(reply: &Value, fallback: &str) -> String {
    let message = AppView::reply_error(reply);
    if message.trim().is_empty() {
        i18n::t(fallback)
    } else {
        message
    }
}

fn loaded(reply: &Value, locks_mode: LocksMode) -> Loaded {
    let rows = rows_from_reply(reply);
    let mut fields: Vec<String> = fields_from_reply(reply)
        .into_iter()
        .map(|field| field.name)
        .collect();
    if fields.is_empty()
        && let Some(first) = rows.first()
    {
        fields = first.keys().cloned().collect();
    }
    // The rows keep these; the table does not show them.
    fields.retain(|field| !field.starts_with('_'));
    Loaded {
        rows,
        fields,
        locks_mode,
        pg_stat_enabled: None,
    }
}

async fn run_tool(
    backend: &Backend,
    connection_id: &str,
    tool: Tool,
    catalog: Catalog,
) -> Result<Loaded, String> {
    match tool {
        Tool::Locks => {
            let reply = service::query_run(backend, connection_id, LOCKS_SQL).await;
            if !succeeded(&reply) {
                return Err(failure(&reply, "diagnostics.failedLockContentions"));
            }
            if !rows_from_reply(&reply).is_empty() {
                return Ok(loaded(&reply, LocksMode::Contentions));
            }
            // No blocking pairs: show every lock held by another session instead.
            let fallback = service::query_run(backend, connection_id, LOCKS_ALL_SQL).await;
            if !succeeded(&fallback) {
                return Err(failure(&fallback, "diagnostics.failedActiveLocks"));
            }
            Ok(loaded(&fallback, LocksMode::All))
        }
        Tool::Slow => {
            let check = service::query_run(backend, connection_id, EXTENSION_CHECK_SQL).await;
            let enabled = succeeded(&check)
                && rows_from_reply(&check)
                    .first()
                    .and_then(|row| row.get("enabled"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            if !enabled {
                return Ok(Loaded {
                    rows: Vec::new(),
                    fields: Vec::new(),
                    locks_mode: LocksMode::Contentions,
                    pg_stat_enabled: Some(false),
                });
            }
            // PostgreSQL 13 renamed the timing columns; pick whichever exists.
            let columns = service::query_run(backend, connection_id, STAT_COLUMNS_SQL).await;
            let renamed = succeeded(&columns) && !rows_from_reply(&columns).is_empty();
            let (total, mean) = if renamed {
                ("total_exec_time", "mean_exec_time")
            } else {
                ("total_time", "mean_time")
            };
            let reply = service::query_run(backend, connection_id, &slow_sql(total, mean)).await;
            if !succeeded(&reply) {
                return Err(failure(&reply, "diagnostics.failedData"));
            }
            Ok(Loaded {
                pg_stat_enabled: Some(true),
                ..loaded(&reply, LocksMode::Contentions)
            })
        }
        Tool::Active
        | Tool::Size
        | Tool::Unused
        | Tool::HitRate
        | Tool::Health
        | Tool::Objects
        | Tool::Roles => {
            let sql = match tool {
                Tool::Active => ACTIVE_SQL,
                Tool::Size => SIZE_SQL,
                Tool::Unused => UNUSED_SQL,
                Tool::Health => pg_admin::HEALTH_SQL,
                Tool::Objects => catalog.sql(),
                Tool::Roles => pg_admin::ROLES_SQL,
                _ => HIT_RATE_SQL,
            };
            let reply = service::query_run(backend, connection_id, sql).await;
            if !succeeded(&reply) {
                return Err(failure(&reply, "diagnostics.failedData"));
            }
            Ok(loaded(&reply, LocksMode::Contentions))
        }
    }
}

/// Cancels or terminates the backend with the given process id.
async fn signal_backend(
    backend: &Backend,
    connection_id: &str,
    pid: i64,
    force: bool,
) -> Result<(), String> {
    let function = if force {
        "pg_terminate_backend"
    } else {
        "pg_cancel_backend"
    };
    let reply = service::query_run(
        backend,
        connection_id,
        &format!("SELECT {function}({pid}) AS ok;"),
    )
    .await;
    let accepted = succeeded(&reply)
        && rows_from_reply(&reply)
            .first()
            .and_then(|row| row.get("ok"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if accepted {
        return Ok(());
    }
    let fallback = if force {
        "diagnostics.terminationFailed"
    } else {
        "diagnostics.cancelFailed"
    };
    Err(if succeeded(&reply) {
        i18n::t(fallback)
    } else {
        failure(&reply, fallback)
    })
}

async fn enable_extension(backend: &Backend, connection_id: &str) -> Result<(), String> {
    let reply = service::query_run(
        backend,
        connection_id,
        "CREATE EXTENSION IF NOT EXISTS pg_stat_statements;",
    )
    .await;
    if succeeded(&reply) {
        Ok(())
    } else {
        Err(failure(&reply, "diagnostics.enableFailed"))
    }
}

/// Text of a cell, and whether it is NULL (shown muted).
fn display(value: Option<&Value>) -> (String, bool) {
    match value {
        None | Some(Value::Null) => (i18n::t("common.null"), true),
        Some(Value::String(text)) => (text.clone(), false),
        Some(other) => (other.to_string(), false),
    }
}

fn is_query_field(field: &str) -> bool {
    let lower = field.to_lowercase();
    lower.contains("query") || lower.contains("template")
}

fn cell(field: &str, value: Option<&Value>, cx: &App) -> Div {
    let (text, is_null) = display(value);
    let node = div()
        .flex_1()
        .min_w(px(120.))
        .overflow_hidden()
        .text_sm()
        .child(text);
    let node = if is_null {
        node.text_color(cx.theme().muted_foreground)
    } else {
        node
    };
    if is_query_field(field) {
        node.max_h(px(72.)).text_xs()
    } else {
        node
    }
}

/// One process with its cancel and terminate buttons.
fn pid_actions(
    tab_id: u64,
    key: u64,
    label: Option<String>,
    pid: Option<i64>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let Some(pid) = pid else {
        return div().into_any_element();
    };
    let mut line = h_flex().gap_1().items_center();
    if let Some(label) = label {
        line = line.child(div().text_xs().child(label));
    }
    line.child(
        Button::new(SharedString::from(format!("diag-cancel-{tab_id}-{key}")))
            .ghost()
            .xsmall()
            .label(i18n::t("diagnostics.cancel"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.cancel_diagnostics_query(tab_id, pid, false, cx)
            })),
    )
    .child(
        Button::new(SharedString::from(format!("diag-kill-{tab_id}-{key}")))
            .danger()
            .xsmall()
            .label(i18n::t("diagnostics.kill"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.cancel_diagnostics_query(tab_id, pid, true, cx)
            })),
    )
    .into_any_element()
}

/// Vacuum runs at once; a reindex locks the table, so its script is opened.
fn health_actions(
    tab_id: u64,
    key: u64,
    row: &Map<String, Value>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let text = |name: &str| row.get(name).and_then(Value::as_str).unwrap_or_default();
    let (schema, table) = (text("_schema"), text("_table"));
    let advised = row.get("_advised").and_then(Value::as_bool) == Some(true);
    let vacuum = pg_admin::vacuum_sql(schema, table);
    let reindex = pg_admin::reindex_sql(schema, table);
    h_flex()
        .gap_1()
        .child(
            Button::new(SharedString::from(format!("diag-vacuum-{tab_id}-{key}")))
                .map(|button| match advised {
                    true => button.primary(),
                    false => button.outline(),
                })
                .xsmall()
                .label("VACUUM")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.vacuum_table(tab_id, vacuum.clone(), cx);
                })),
        )
        .child(
            Button::new(SharedString::from(format!("diag-reindex-{tab_id}-{key}")))
                .ghost()
                .xsmall()
                .label("REINDEX…")
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(connection) = this.tab_connection(tab_id) else {
                        return;
                    };
                    this.new_query_tab_on(connection, Some(reindex.clone()), window, cx);
                })),
        )
        .into_any_element()
}

impl DiagnosticsTab {
    fn row_actions(
        &self,
        tab_id: u64,
        index: usize,
        row: &Map<String, Value>,
        cx: &mut Context<AppView>,
    ) -> AnyElement {
        let base = index as u64 * 4;
        if self.tool == Tool::Health {
            return health_actions(tab_id, base, row, cx);
        }
        if self.tool == Tool::Locks && self.locks_mode == LocksMode::Contentions {
            let blocking_pid = row.get("Blocking PID").and_then(Value::as_i64);
            let blocked_pid = row.get("Blocked PID").and_then(Value::as_i64);
            let blocking_text = display(row.get("Blocking PID")).0;
            let blocked_text = display(row.get("Blocked PID")).0;
            return v_flex()
                .gap_1()
                .child(pid_actions(
                    tab_id,
                    base,
                    Some(i18n::tv("diagnostics.blocking", &[("pid", blocking_text)])),
                    blocking_pid,
                    cx,
                ))
                .child(pid_actions(
                    tab_id,
                    base + 1,
                    Some(i18n::tv("diagnostics.blocked", &[("pid", blocked_text)])),
                    blocked_pid,
                    cx,
                ))
                .into_any_element();
        }
        pid_actions(
            tab_id,
            base,
            None,
            row.get("PID").and_then(Value::as_i64),
            cx,
        )
    }

    fn render_table(&self, tab_id: u64, cx: &mut Context<AppView>) -> AnyElement {
        let show_actions = self.tool.live() || self.tool == Tool::Health;
        let actions_width = match self.tool {
            Tool::Health => 160.,
            Tool::Locks if self.locks_mode == LocksMode::Contentions => 240.,
            _ => 130.,
        };
        let mut header = h_flex()
            .gap_2()
            .pb_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .font_weight(FontWeight::SEMIBOLD)
            .text_sm();
        for field in &self.fields {
            header = header.child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .overflow_hidden()
                    .child(field.clone()),
            );
        }
        if show_actions {
            header = header.child(
                div()
                    .w(px(actions_width))
                    .flex_shrink_0()
                    .child(i18n::t("diagnostics.actions")),
            );
        }
        let mut table = v_flex().gap_1().child(header);
        for (index, row) in self.rows.iter().enumerate() {
            let mut line = h_flex()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .items_start();
            for field in &self.fields {
                line = line.child(cell(field, row.get(field.as_str()), cx));
            }
            if show_actions {
                line = line.child(
                    div()
                        .w(px(actions_width))
                        .flex_shrink_0()
                        .child(self.row_actions(tab_id, index, row, cx)),
                );
            }
            table = table.child(line);
        }
        table.into_any_element()
    }

    /// Renders the tab. `is_postgres` is false when there is no connection or
    /// the active connection is not PostgreSQL; the tab then shows a notice.
    pub fn render(&self, id: u64, is_postgres: bool, cx: &mut Context<AppView>) -> AnyElement {
        if !is_postgres {
            return div()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(i18n::t("diagnostics.postgresOnly"))
                .into_any_element();
        }
        let tool = self.tool;
        let muted = cx.theme().muted_foreground;

        let header = h_flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(i18n::t("diagnostics.title")),
            )
            .child(
                Button::new(("diag-refresh", id))
                    .ghost()
                    .small()
                    .label(i18n::t("common.refresh"))
                    .disabled(self.loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.load_diagnostics(id, cx))),
            );

        let menu = v_flex()
            .w(px(200.))
            .flex_shrink_0()
            .gap_px()
            .children(TOOLS.iter().map(|&item| {
                let selected = item == tool;
                div()
                    .id(("diag-tool", id * 16 + item as u64))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .when(selected, |row| {
                        row.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(cx.theme().secondary))
                    })
                    .child(i18n::t(item.label_key()))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_diagnostics_tool(id, item, cx)),
                    )
            }));

        let mut toolbar = h_flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(i18n::t(tool.title_key(self.locks_mode))),
            );
        if tool.live() {
            let live = Button::new(("diag-live", id)).small();
            let live = if self.auto_refresh {
                live.primary()
            } else {
                live.outline()
            };
            let label = if self.auto_refresh {
                i18n::t("diagnostics.liveMonitoring")
            } else {
                i18n::t("diagnostics.startLiveMonitor")
            };
            toolbar =
                toolbar.child(live.label(label).on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_diagnostics_live(id, cx)),
                ));
        }

        if tool == Tool::Roles
            && let Some(connection) = self.connection_id.clone()
        {
            toolbar = toolbar.child(
                Button::new(("diag-new-role", id))
                    .primary()
                    .small()
                    .label(i18n::t("pg.createRole"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_role_form(connection.clone(), id, window, cx)
                    })),
            );
        }

        if tool == Tool::Objects
            && let Some(connection) = self.connection_id.clone()
        {
            let create_connection = connection.clone();
            toolbar = toolbar
                .child(
                    Button::new(("diag-new-object", id))
                        .primary()
                        .small()
                        .label(i18n::t("pgobj.create"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_object_form(
                                create_connection.clone(),
                                Some(Kind::View),
                                Vec::new(),
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new(("diag-change-object", id))
                        .outline()
                        .small()
                        .label(i18n::t("pgobj.change"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_object_form(connection.clone(), None, Vec::new(), window, cx)
                        })),
                );
        }

        let kinds = (tool == Tool::Objects).then(|| {
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(Catalog::ALL.map(|kind| {
                    Button::new(("diag-catalog", id * 16 + kind as u64))
                        .ghost()
                        .small()
                        .selected(kind == self.catalog)
                        .label(i18n::t(kind.label_key()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_diagnostics_catalog(id, kind, cx);
                        }))
                }))
        });

        let body: AnyElement = if self.loading {
            div()
                .text_color(muted)
                .child(i18n::t("common.loading"))
                .into_any_element()
        } else if let Some(message) = &self.error {
            div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().danger)
                .text_color(cx.theme().danger)
                .child(message.clone())
                .into_any_element()
        } else if tool == Tool::Slow && self.pg_stat_enabled == Some(false) {
            v_flex()
                .gap_2()
                .items_start()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(i18n::t("diagnostics.extensionMissingTitle")),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child(i18n::t("diagnostics.extensionMissingDescription")),
                )
                .child(
                    Button::new(("diag-enable", id))
                        .primary()
                        .small()
                        .label(i18n::t("diagnostics.enableExtension"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.enable_pg_stat_statements(id, cx)
                        })),
                )
                .into_any_element()
        } else if self.rows.is_empty() {
            div()
                .text_color(muted)
                .child(i18n::t("diagnostics.noData"))
                .into_any_element()
        } else {
            self.render_table(id, cx)
        };

        let card = div()
            .id(("diag-card", id))
            .flex_1()
            .min_h_0()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .overflow_scrollbar()
            .child(body);

        v_flex()
            .size_full()
            .gap_3()
            .p_3()
            .child(header)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .flex_1()
                    .min_h_0()
                    .child(menu)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .gap_2()
                            .child(toolbar)
                            .children(kinds)
                            .child(card),
                    ),
            )
            .into_any_element()
    }
}

impl AppView {
    /// Opens the diagnostics tab on the active connection, or switches to the one already open.
    pub fn open_diagnostics(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self
            .tabs
            .iter()
            .find(|tab| matches!(tab.body, TabBody::Diagnostics(_)))
            .map(|tab| tab.id)
        {
            self.active_tab = Some(id);
            cx.notify();
            return;
        }
        let id = self.next_id();
        let connection_id = self.active_connection.clone();
        self.tabs.push(Tab {
            id,
            title: i18n::t("tabs.diagnosticsTitle").into(),
            body: TabBody::Diagnostics(DiagnosticsTab::new(connection_id)),
        });
        self.active_tab = Some(id);
        self.load_diagnostics(id, cx);
        cx.notify();
    }

    /// The diagnostics tab, on its table health tool.
    pub(crate) fn open_table_health(&mut self, cx: &mut Context<Self>) {
        self.open_diagnostics(cx);
        if let Some(id) = self.active_tab {
            self.set_diagnostics_tool(id, Tool::Health, cx);
        }
    }

    fn diagnostics_mut(&mut self, tab_id: u64) -> Option<&mut DiagnosticsTab> {
        match self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            Some(TabBody::Diagnostics(diag)) => Some(diag),
            _ => None,
        }
    }

    /// Loads the rows of the tab's current tool.
    pub fn load_diagnostics(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(connection) = self
            .diagnostics_mut(tab_id)
            .and_then(|diag| diag.connection_id.clone())
        else {
            return;
        };
        let postgres = self.table_driver(&connection) == Driver::Postgres;
        let Some(diag) = self.diagnostics_mut(tab_id) else {
            return;
        };
        if !postgres {
            diag.loading = false;
            cx.notify();
            return;
        }
        diag.load_seq += 1;
        diag.loading = true;
        diag.error = None;
        let seq = diag.load_seq;
        let tool = diag.tool;
        let catalog = diag.catalog;
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { run_tool(&backend, &connection, tool, catalog).await },
            move |this, outcome: Result<Loaded, String>, cx| {
                let Some(diag) = this.diagnostics_mut(tab_id) else {
                    return;
                };
                if diag.load_seq != seq {
                    return;
                }
                diag.loading = false;
                match outcome {
                    Ok(loaded) => {
                        diag.rows = loaded.rows;
                        diag.fields = loaded.fields;
                        diag.locks_mode = loaded.locks_mode;
                        if loaded.pg_stat_enabled.is_some() {
                            diag.pg_stat_enabled = loaded.pg_stat_enabled;
                        }
                        diag.error = None;
                    }
                    Err(message) => diag.error = Some(message.into()),
                }
                cx.notify();
            },
        );
    }

    /// Switches the tool shown in the tab and loads it.
    pub fn set_diagnostics_tool(&mut self, tab_id: u64, tool: Tool, cx: &mut Context<Self>) {
        let Some(diag) = self.diagnostics_mut(tab_id) else {
            return;
        };
        if diag.tool == tool {
            return;
        }
        diag.tool = tool;
        diag.rows.clear();
        diag.fields.clear();
        diag.error = None;
        self.load_diagnostics(tab_id, cx);
        self.restart_live(tab_id, cx);
    }

    fn set_diagnostics_catalog(&mut self, tab_id: u64, catalog: Catalog, cx: &mut Context<Self>) {
        let Some(diag) = self.diagnostics_mut(tab_id) else {
            return;
        };
        diag.catalog = catalog;
        diag.rows.clear();
        diag.fields.clear();
        self.load_diagnostics(tab_id, cx);
    }

    /// Vacuums one table, then reloads the health list.
    fn vacuum_table(&mut self, tab_id: u64, sql: String, cx: &mut Context<Self>) {
        let Some(connection) = self
            .diagnostics_mut(tab_id)
            .and_then(|diag| diag.connection_id.clone())
        else {
            return;
        };
        self.set_status(i18n::t("query.running"));
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let reply = service::query_run_logged(&backend, &connection, &sql).await;
                match succeeded(&reply) {
                    true => Ok(sql),
                    false => Err(failure(&reply, "diagnostics.failedData")),
                }
            },
            move |this, outcome: Result<String, String>, cx| {
                match outcome {
                    Ok(sql) => {
                        this.set_status(sql);
                        this.load_diagnostics(tab_id, cx);
                    }
                    Err(message) => {
                        this.set_status(message.clone());
                        if let Some(diag) = this.diagnostics_mut(tab_id) {
                            diag.error = Some(message.into());
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// Switches live monitoring on or off for the tab.
    pub fn toggle_diagnostics_live(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(diag) = self.diagnostics_mut(tab_id) else {
            return;
        };
        diag.auto_refresh = !diag.auto_refresh;
        self.restart_live(tab_id, cx);
        cx.notify();
    }

    /// Ends the running live-refresh chain and, when monitoring is on for a tool
    /// that supports it, starts a fresh one. A stale chain ends at its next tick.
    fn restart_live(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(diag) = self.diagnostics_mut(tab_id) else {
            return;
        };
        diag.live_seq += 1;
        let seq = diag.live_seq;
        let running = diag.auto_refresh && diag.tool.live() && diag.connection_id.is_some();
        if running {
            self.schedule_live_tick(tab_id, seq, cx);
        }
    }

    fn schedule_live_tick(&mut self, tab_id: u64, seq: u64, cx: &mut Context<Self>) {
        run_backend(
            cx,
            self.backend.clone(),
            |_backend| async move {
                tokio::time::sleep(LIVE_INTERVAL).await;
            },
            move |this, _, cx| {
                let Some(diag) = this.diagnostics_mut(tab_id) else {
                    return;
                };
                if diag.live_seq != seq || !diag.auto_refresh || !diag.tool.live() {
                    return;
                }
                this.load_diagnostics(tab_id, cx);
                this.schedule_live_tick(tab_id, seq, cx);
            },
        );
    }

    /// Cancels (or terminates) a backend, then reloads the tab.
    pub fn cancel_diagnostics_query(
        &mut self,
        tab_id: u64,
        pid: i64,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = self
            .diagnostics_mut(tab_id)
            .and_then(|diag| diag.connection_id.clone())
        else {
            return;
        };
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { signal_backend(&backend, &connection, pid, force).await },
            move |this, outcome: Result<(), String>, cx| match outcome {
                Ok(()) => this.load_diagnostics(tab_id, cx),
                Err(message) => {
                    if let Some(diag) = this.diagnostics_mut(tab_id) {
                        diag.error = Some(message.into());
                    }
                    cx.notify();
                }
            },
        );
    }

    /// Installs `pg_stat_statements` on the connection, then reloads the slow-query tool.
    pub fn enable_pg_stat_statements(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(connection) = self
            .diagnostics_mut(tab_id)
            .and_then(|diag| diag.connection_id.clone())
        else {
            return;
        };
        if let Some(diag) = self.diagnostics_mut(tab_id) {
            diag.loading = true;
            diag.error = None;
        }
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { enable_extension(&backend, &connection).await },
            move |this, outcome: Result<(), String>, cx| match outcome {
                Ok(()) => {
                    if let Some(diag) = this.diagnostics_mut(tab_id) {
                        diag.pg_stat_enabled = None;
                    }
                    this.load_diagnostics(tab_id, cx);
                }
                Err(message) => {
                    if let Some(diag) = this.diagnostics_mut(tab_id) {
                        diag.loading = false;
                        diag.error = Some(message.into());
                    }
                    cx.notify();
                }
            },
        );
    }

    /// Points open diagnostics tabs at the active connection and reloads them.
    pub fn follow_active_connection(&mut self, cx: &mut Context<Self>) {
        let active = self.active_connection.clone();
        let ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| matches!(tab.body, TabBody::Diagnostics(_)))
            .map(|tab| tab.id)
            .collect();
        for id in ids {
            let Some(diag) = self.diagnostics_mut(id) else {
                continue;
            };
            if diag.connection_id == active {
                continue;
            }
            diag.connection_id = active.clone();
            diag.rows.clear();
            diag.fields.clear();
            diag.pg_stat_enabled = None;
            diag.error = None;
            self.load_diagnostics(id, cx);
            self.restart_live(id, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LocksMode, TOOLS, Tool, display, is_query_field, slow_sql};
    use serde_json::json;

    #[test]
    fn only_active_and_locks_are_live_tools() {
        let live: Vec<Tool> = TOOLS.iter().copied().filter(|tool| tool.live()).collect();
        assert_eq!(live, vec![Tool::Active, Tool::Locks]);
    }

    #[test]
    fn query_and_template_columns_are_recognised_in_any_case() {
        assert!(is_query_field("Query Template"));
        assert!(is_query_field("Blocked Query"));
        assert!(!is_query_field("PID"));
    }

    #[test]
    fn slow_query_uses_the_timing_columns_it_is_given() {
        let sql = slow_sql("total_exec_time", "mean_exec_time");
        assert!(sql.contains("round(total_exec_time::numeric, 2)"));
        assert!(sql.contains("ORDER BY total_exec_time DESC"));
        assert!(!sql.contains("total_time"));
    }

    #[test]
    fn text_and_numbers_are_shown_as_typed() {
        assert_eq!(
            display(Some(&json!("SELECT 1"))),
            ("SELECT 1".to_string(), false)
        );
        assert_eq!(display(Some(&json!(42))), ("42".to_string(), false));
        assert_eq!(
            display(Some(&json!({"a": 1}))),
            ("{\"a\":1}".to_string(), false)
        );
    }

    #[test]
    fn locks_mode_defaults_are_distinct() {
        assert_ne!(LocksMode::Contentions, LocksMode::All);
    }
}
