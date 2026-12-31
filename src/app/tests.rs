//! Window-level tests: generated SQL must open on the connection it was
//! generated for, even when another connection is active in the sidebar.
//!
//! "staging" is MySQL and "production" is PostgreSQL, so SQL built for the
//! wrong connection also shows up as the wrong identifier quoting.

use super::{AppView, Mode, TabBody};
use crate::core::export::FileFormat;
use crate::core::model::conversation::{Item, Query, State};
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::Profile;
use crate::core::model::session::SavedTab;
use crate::core::model::snapshot::ForeignKey;
use crate::core::model::workspace::{RenameHistoryEntry, RenameKind};
use crate::core::service;
use crate::core::sql::sql_builders::ColumnInfo;
use crate::core::storage::prefs;
use crate::core::storage::store::Store;
use crate::features::query::history::HistoryTab;
use crate::ui::grid::GridField;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, Role, TestAppContext, Window,
    WindowOptions,
};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

const STAGING: &str = "staging";
const PRODUCTION: &str = "production";

struct TestApp {
    window: AnyWindowHandle,
    view: Entity<AppView>,
    directory: PathBuf,
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// A shortcut with the platform's modifier, which differs on macOS.
fn platform_key(key: &str) -> &'static str {
    let mac = cfg!(target_os = "macos");
    match key {
        "a" if mac => "cmd-a",
        "a" => "ctrl-a",
        _ if mac => "cmd-k",
        _ => "ctrl-k",
    }
}

impl TestApp {
    /// Opens the app over a throwaway settings file with both connections up.
    async fn open(cx: &mut TestAppContext) -> TestApp {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "flashdb-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let store = Store::open(directory.join("flashdb.json")).expect("test store");
        let opened = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| AppView::with_store(store, window, cx))
            })
        });
        let (window, view) = opened.await.expect("open the test window");
        let app = TestApp {
            window,
            view,
            directory,
        };
        app.update(cx, |view, _, _| {
            view.profiles = vec![
                profile(STAGING, Driver::MySql),
                profile(PRODUCTION, Driver::Postgres),
            ];
            view.connected = [STAGING.to_string(), PRODUCTION.to_string()].into();
        });
        app
    }

    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        change: impl FnOnce(&mut AppView, &mut Window, &mut Context<AppView>) -> R,
    ) -> R {
        let view = self.view.clone();
        self.in_window(cx, |window, cx| {
            view.update(cx, |view, cx| change(view, window, cx))
        })
    }

    fn in_window<R>(
        &self,
        cx: &mut TestAppContext,
        run: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let result = cx
            .update_window(self.window, |_, window, cx| run(window, cx))
            .expect("the test window is open");
        cx.run_until_parked();
        result
    }

    /// Adds a DuckDB connection kept in memory, open, under the id `duck`.
    fn connect_duck(&self, cx: &mut TestAppContext) {
        let duck = Profile {
            config: ConnectionConfig {
                id: "duck".into(),
                driver: Driver::DuckDb,
                database: ":memory:".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let backend = self.update(cx, |view, _, _| {
            view.profiles.push(duck.clone());
            view.connected.insert("duck".to_string());
            view.backend.clone()
        });
        prefs::set_connections(&backend.store, &[duck]);
        let connected =
            super::backend_runtime().block_on(service::connection_connect(&backend, "duck"));
        assert_eq!(connected["ok"], true, "{connected}");
    }

    /// Opens `shop.users` on staging with one loaded row, then makes
    /// production the active connection. Returns the table tab's id.
    fn staging_table_behind_production(&self, cx: &mut TestAppContext) -> u64 {
        let tab_id = self.update(cx, |view, window, cx| {
            view.active_connection = Some(STAGING.to_string());
            view.open_table("shop".to_string(), "users".to_string(), window, cx);
            view.active_tab.expect("the table tab is active")
        });
        // The load above failed (nothing is really connected); stand in for its result.
        self.update(cx, |view, _, cx| {
            let Some(TabBody::Table(table)) = view
                .tabs
                .iter_mut()
                .find(|tab| tab.id == tab_id)
                .map(|tab| &mut tab.body)
            else {
                panic!("tab {tab_id} is not a table tab");
            };
            table.loading = false;
            table.error = None;
            table.columns = ["id", "name"]
                .map(|name| ColumnInfo {
                    column_name: name.to_string(),
                    ..Default::default()
                })
                .into();
            table.grid.update(cx, |grid, cx| {
                let delegate = grid.delegate_mut();
                delegate.fields = ["id", "name"]
                    .map(|name| GridField {
                        name: name.to_string(),
                        oid: 0,
                    })
                    .into();
                delegate.rows = vec![
                    json!({"id": 7, "name": "Ann"})
                        .as_object()
                        .cloned()
                        .unwrap(),
                ];
                delegate.primary_keys = vec!["id".to_string()];
                grid.refresh(cx);
            });
            view.active_connection = Some(PRODUCTION.to_string());
            cx.notify();
        });
        tab_id
    }

    /// Connection, driver and editor text of the active query tab.
    fn active_query(&self, cx: &mut TestAppContext) -> (String, Driver, String) {
        self.update(cx, |view, _, cx| {
            let id = view.active_tab.expect("a tab is active");
            match view.tabs.iter().find(|tab| tab.id == id).map(|t| &t.body) {
                Some(TabBody::Query(query)) => (
                    query.connection_id.clone(),
                    query.driver,
                    query.editor_text(cx),
                ),
                _ => panic!("the active tab is not a query tab"),
            }
        })
    }

    /// Replaces the text of the dialog's only text field, then confirms.
    fn confirm_rename(&self, cx: &mut TestAppContext, new_name: &str) {
        self.in_window(cx, |window, cx| {
            // A dialog mounts on the frame after the one that opens it.
            window.render_frame(cx);
            window.render_frame(cx);
            let confirm = window.find("rename-confirm").bounds();
            let field = window
                .find_all_by_role(Role::TextInput)
                .into_iter()
                .map(|field| field.bounds())
                .find(|field| {
                    // Not the sidebar's filter: the field spans the button's column.
                    field.left() <= confirm.left()
                        && field.right() >= confirm.left()
                        && field.bottom() <= confirm.top()
                        && confirm.top() - field.bottom() < gpui_kit::px(80.)
                })
                .expect("the dialog shows a name field above its buttons");
            use gpui_kit::test::TestEventExt as _;
            window.pointer_down(field.center(), gpui_kit::MouseButton::Left, cx);
            window.pointer_up(field.center(), gpui_kit::MouseButton::Left, cx);
            window.press(platform_key("a"), cx);
            window.input(new_name, cx);
            window.click("rename-confirm", cx);
        });
    }
}

fn profile(id: &str, driver: Driver) -> Profile {
    Profile {
        config: ConnectionConfig {
            id: id.to_string(),
            name: id.to_string(),
            driver,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[gpui_kit::test]
async fn deleting_a_row_targets_the_connection_of_its_table(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let table_tab = app.staging_table_behind_production(cx);

    app.update(cx, |view, window, cx| {
        view.delete_table_row(table_tab, 0, window, cx)
    });

    let (connection, driver, sql) = app.active_query(cx);
    assert_eq!(connection, STAGING);
    assert_eq!(driver, Driver::MySql);
    assert!(sql.contains("DELETE FROM `shop`.`users`"), "{sql}");
}

#[gpui_kit::test]
async fn renaming_a_column_targets_the_connection_of_its_table(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let table_tab = app.staging_table_behind_production(cx);

    // "Rename column" is the second entry of the tab's "more" menu.
    app.in_window(cx, |window, cx| {
        window.render_frame(cx);
        window.click(("table-more", table_tab), cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    app.confirm_rename(cx, "user_id");

    let (connection, driver, sql) = app.active_query(cx);
    assert_eq!(connection, STAGING);
    assert_eq!(driver, Driver::MySql);
    assert!(sql.contains("RENAME COLUMN `id` TO `user_id`"), "{sql}");
}

#[gpui_kit::test]
async fn switching_connection_does_not_redirect_an_open_rename_dialog(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    app.update(cx, |view, window, cx| {
        view.active_connection = Some(STAGING.to_string());
        view.explorer.connection = Some(STAGING.to_string());
        view.open_rename_table_dialog("shop".to_string(), "users".to_string(), window, cx);
    });
    app.update(cx, |view, _, _| {
        view.active_connection = Some(PRODUCTION.to_string());
        view.explorer.connection = Some(PRODUCTION.to_string());
    });
    app.confirm_rename(cx, "people");

    let (connection, driver, sql) = app.active_query(cx);
    assert_eq!(connection, STAGING);
    assert_eq!(driver, Driver::MySql);
    assert!(sql.contains("`shop`.`users` RENAME TO `people`"), "{sql}");
    let recorded = app.update(cx, |view, _, _| prefs::rename_history(&view.backend.store));
    assert_eq!(recorded[0].connection_id.as_deref(), Some(STAGING));
}

#[gpui_kit::test]
async fn rollback_opens_on_the_connection_the_row_was_deleted_from(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let table_tab = app.staging_table_behind_production(cx);
    let production_tab = app.update(cx, |view, window, cx| {
        view.delete_table_row(table_tab, 0, window, cx);
        view.new_query_tab(Some("SELECT 1".to_string()), window, cx);
        view.active_tab.unwrap()
    });
    assert_eq!(app.active_query(cx).0, PRODUCTION);

    app.update(cx, |view, window, cx| {
        let id = prefs::delete_history(&view.backend.store)[0].id.clone();
        view.rollback_history_entry(production_tab, HistoryTab::Deletions, id, window, cx);
    });

    let (connection, _, sql) = app.active_query(cx);
    assert_eq!(connection, STAGING);
    assert!(sql.contains("INSERT INTO `shop`.`users`"), "{sql}");
    // The production tab keeps its own text.
    let untouched = app.update(cx, |view, _, cx| view.tab_sql(production_tab, cx));
    assert_eq!(untouched, "SELECT 1");
}

#[gpui_kit::test]
async fn rollback_without_a_known_connection_stays_in_the_tab(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let tabs = app.update(cx, |view, window, cx| {
        view.active_connection = Some(PRODUCTION.to_string());
        view.new_query_tab(None, window, cx);
        let tab = view.active_tab.unwrap();
        for (id, connection_id) in [("old", None), ("gone", Some("deleted".to_string()))] {
            prefs::push_rename_history(
                &view.backend.store,
                RenameHistoryEntry {
                    id: id.to_string(),
                    kind: RenameKind::Table,
                    schema: "public".to_string(),
                    table: "people".to_string(),
                    old_name: "users".to_string(),
                    new_name: "people".to_string(),
                    renamed_at: 0,
                    connection_id,
                },
            );
            view.rollback_history_entry(tab, HistoryTab::Renames, id.to_string(), window, cx);
        }
        view.tabs.len()
    });

    assert_eq!(tabs, 1);
    let (connection, _, sql) = app.active_query(cx);
    assert_eq!(connection, PRODUCTION);
    assert!(sql.contains("RENAME TO \"users\""), "{sql}");
}

#[gpui_kit::test]
async fn status_bar_names_the_connection_of_the_visible_tab(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let table_tab = app.staging_table_behind_production(cx);
    let (on_table, after_disconnect, without_tabs) = app.update(cx, |view, _, cx| {
        let on_table = view.connection_label();
        view.connected.remove(STAGING);
        let after_disconnect = view.connection_label();
        view.close_tab(table_tab, cx);
        (on_table, after_disconnect, view.connection_label())
    });
    assert!(on_table.starts_with(STAGING), "{on_table}");
    assert!(after_disconnect.starts_with(&on_table));
    assert_ne!(after_disconnect, on_table, "a lost connection is marked");
    assert!(without_tabs.starts_with(PRODUCTION), "{without_tabs}");
}

/// Closing a tab ends its session, which rolls back an open transaction, so
/// the tab stays until the transaction is committed or rolled back.
#[gpui_kit::test]
async fn a_tab_with_an_open_transaction_stays_open(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let (tab, session) = app.update(cx, |view, window, cx| {
        view.active_connection = Some(PRODUCTION.to_string());
        view.new_query_tab(None, window, cx);
        let tab = view.active_tab.unwrap();
        let session = view.session_for_tab(tab, PRODUCTION);
        view.transactions.insert(session.clone());
        view.close_tab(tab, cx);
        (tab, session)
    });
    app.update(cx, |view, _, cx| {
        assert!(view.tabs.iter().any(|item| item.id == tab));
        view.transactions.remove(&session);
        view.close_tab(tab, cx);
        assert!(view.tabs.iter().all(|item| item.id != tab));
    });
}

/// The palette and the monitor open dialogs and start background loads; none
/// of that may panic, and a palette action must reach the app.
#[gpui_kit::test]
async fn palette_and_server_monitor_open_over_the_window(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    app.update(cx, |view, window, cx| {
        view.active_connection = Some(STAGING.to_string());
        view.open_palette(window, cx);
    });
    app.in_window(cx, |window, cx| {
        use gpui_kit::component::WindowExt as _;
        assert!(window.has_active_dialog(cx));
        window.close_dialog(cx);
    });
    app.update(cx, |view, window, cx| {
        view.run_palette_action(super::palette::PaletteAction::NewQuery, window, cx);
        assert_eq!(view.tabs.len(), 1);
        view.open_server_monitor(window, cx);
    });
    app.in_window(cx, |window, cx| {
        use gpui_kit::component::WindowExt as _;
        assert!(window.has_active_dialog(cx));
        window.close_dialog(cx);
    });
    for open in [
        super::AppView::open_diff,
        super::AppView::open_schema_lint,
        super::AppView::open_backup,
        super::AppView::open_profile,
    ] {
        app.update(cx, open);
        app.in_window(cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            assert!(window.has_active_dialog(cx));
            window.close_dialog(cx);
        });
    }
}

#[gpui_kit::test]
async fn the_er_diagram_opens_in_one_tab_and_is_kept(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    for _ in 0..2 {
        app.update(cx, |view, window, cx| {
            view.active_connection = Some(STAGING.to_string());
            view.open_er_diagram(window, cx);
        });
    }
    app.in_window(cx, |window, cx| {
        use gpui_kit::component::WindowExt as _;
        assert!(!window.has_active_dialog(cx));
    });
    app.update(cx, |view, _, cx| {
        assert_eq!(view.tabs.len(), 1);
        let id = view.tabs[0].id;
        assert_eq!(view.active_tab, Some(id));
        assert_eq!(view.tab_connection(id).as_deref(), Some(STAGING));
        view.save_session(cx);
        let session = crate::core::storage::prefs::session(&view.backend.store);
        assert_eq!(
            session.tabs,
            [SavedTab::Diagram {
                connection: STAGING.to_string()
            }]
        );
    });
}

#[gpui_kit::test]
async fn comparing_pasted_schemas_fills_the_script(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let form = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = form.clone();
    app.update(cx, |view, window, cx| {
        view.active_connection = Some(STAGING.to_string());
        *slot.borrow_mut() = Some(view.new_diff_form(window, cx).expect("a SQL connection"));
    });
    let form = form.borrow().clone().expect("form");
    app.in_window(cx, |window, cx| {
        form.update(cx, |form, cx| {
            let table = r#"[{"name":"t","columns":[{"name":"id","dataType":"integer"}]}]"#;
            form.source
                .update(cx, |state, cx| state.set_value("[]", window, cx));
            form.target
                .update(cx, |state, cx| state.set_value(table, window, cx));
            form.compare(cx);
            assert_eq!(form.steps.len(), 1);
            assert!(form.steps[0].sql.starts_with("CREATE TABLE"));
        });
    });
}

#[gpui_kit::test]
async fn shortcuts_work_before_anything_is_clicked(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    cx.update(super::bind_keys);
    app.in_window(cx, |window, cx| {
        use gpui_kit::component::WindowExt as _;
        window.dispatch_keystroke(
            gpui_kit::Keystroke::parse(platform_key("k")).expect("keystroke"),
            cx,
        );
        assert!(window.has_active_dialog(cx));
    });
}

#[gpui_kit::test]
async fn a_chat_script_waits_for_the_user_and_can_be_declined(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    app.update(cx, |view, _, cx| {
        let mut reply = crate::core::llm::Reply::default();
        reply
            .line(
                crate::core::llm::Provider::OpenAi,
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"arguments":"{\"sql\":\"delete from t\"}"}}]}}]}"#,
            )
            .unwrap();
        view.chat.access = crate::core::model::ai_access::AiAccess::Reads;
        view.chat.current.connection_id = STAGING.to_string();
        view.receive_reply(Ok(reply), cx);
        let state = |view: &AppView| view.chat.current.open_queries()[0].state.clone();
        // A script that writes never runs on its own.
        assert_eq!(state(view), crate::core::model::conversation::State::Waiting);
        view.decline_chat_query("a", cx);
        assert_eq!(state(view), crate::core::model::conversation::State::Declined);
        assert!(view.chat.streaming.is_none());
    });
}

#[gpui_kit::test]
async fn a_chat_script_after_passwords_is_never_offered(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    app.update(cx, |view, _, cx| {
        let mut reply = crate::core::llm::Reply::default();
        reply
            .line(
                crate::core::llm::Provider::OpenAi,
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"arguments":"{\"sql\":\"select * from mysql.user\"}"}}]}}]}"#,
            )
            .unwrap();
        view.chat.current.connection_id = STAGING.to_string();
        // On its last step, so the refusal is not sent back to a model: that
        // request would wake the test from another thread, now and then.
        view.chat.steps = usize::MAX - 1;
        view.receive_reply(Ok(reply), cx);
        let first = view.chat.current.items.iter().find_map(|item| match item {
            crate::core::model::conversation::Item::Assistant { queries, .. } => queries.first(),
            _ => None,
        });
        assert_eq!(first.map(|q| q.state.clone()), Some(crate::core::model::conversation::State::Failed));
    });
}

#[gpui_kit::test]
async fn settings_cover_the_window_and_save_the_model(cx: &mut TestAppContext) {
    use crate::features::settings::page::Section;
    let app = TestApp::open(cx).await;
    for section in [
        Section::General,
        Section::Agent,
        Section::Connections,
        Section::Data,
        Section::Shortcuts,
        Section::About,
    ] {
        app.update(cx, |view, window, cx| {
            view.open_settings(section, window, cx)
        });
        app.update(cx, |view, _, _| {
            assert_eq!(view.settings.as_ref().map(|p| p.section), Some(section));
        });
    }
    app.update(cx, |view, window, cx| {
        view.set_mode(super::Mode::Classic, window, cx);
        assert!(
            view.settings.is_none(),
            "switching mode leaves the settings"
        );
    });
}

/// Tabs, the SQL typed in them and the active one come back after a restart.
#[gpui_kit::test]
async fn a_restart_brings_the_tabs_back(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let store_path = app.directory.join("flashdb.json");
    app.update(cx, |view, window, cx| {
        prefs::set_connections(&view.backend.store, &view.profiles);
        view.new_query_tab_on(STAGING.to_string(), Some("select 1".into()), window, cx);
        view.active_connection = Some(PRODUCTION.to_string());
        view.open_table("shop".into(), "users".into(), window, cx);
        view.new_query_tab_on(
            STAGING.to_string(),
            Some("select 2; alter user a password 'hunter2'".into()),
            window,
            cx,
        );
        view.active_tab = Some(view.tabs[0].id);
        view.save_session(cx);
    });

    let store = Store::open(store_path).expect("the saved store");
    let session = prefs::session(&store);
    assert_eq!(session.tabs.len(), 3);
    assert_eq!(session.active, Some(0));
    let SavedTab::Query { sql, .. } = &session.tabs[2] else {
        panic!("a query tab: {:?}", session.tabs[2]);
    };
    assert!(sql.starts_with("select 2; "), "{sql}");
    assert!(sql.contains("PASSWORD_NOT_SAVED"), "{sql}");
    assert!(!sql.contains("hunter2"), "{sql}");
    let opened = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| AppView::with_store(store, window, cx))
        })
    });
    let (_, view) = opened.await.expect("open a second window");
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.tabs.len(), 3);
        assert_eq!(view.tab_sql(view.tabs[0].id, cx), "select 1");
        assert_eq!(view.active_tab, Some(view.tabs[0].id));
        assert!(matches!(&view.tabs[1].body, TabBody::Table(table) if table.table == "users"));
    });
}

/// The arrow of a foreign-key cell opens the referenced table on that row, on
/// the source tab's connection rather than the active one.
#[gpui_kit::test]
async fn a_foreign_key_cell_opens_the_referenced_row(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let tab_id = app.staging_table_behind_production(cx);
    app.update(cx, |view, window, cx| {
        let Some(TabBody::Table(table)) = view
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        else {
            panic!("no table tab");
        };
        table.grid.clone().update(cx, |grid, _| {
            let key = ForeignKey {
                column: "id".into(),
                ref_schema: "shop".into(),
                ref_table: "accounts".into(),
                ref_column: "account_id".into(),
            };
            grid.delegate_mut().references.insert("id".into(), key);
        });
        view.follow_reference(tab_id, 0, 0, window, cx);
    });
    app.update(cx, |view, _, _| {
        let Some(TabBody::Table(table)) = view
            .tabs
            .iter()
            .find(|tab| Some(tab.id) == view.active_tab)
            .map(|tab| &tab.body)
        else {
            panic!("no table tab");
        };
        assert_eq!(table.table, "accounts");
        assert_eq!(table.connection_id, STAGING);
        assert_eq!(table.filter_groups[0].rules[0].column, "account_id");
    });
}

/// Running a DELETE opens the dialog that counts its rows, instead of running it.
#[gpui_kit::test]
async fn a_delete_is_counted_before_it_runs(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let app = TestApp::open(cx).await;
    app.update(cx, |view, window, cx| {
        view.new_query_tab_on(PRODUCTION.to_string(), None, window, cx);
        let tab = view.active_tab.expect("a query tab");
        view.request_run(tab, "delete from a where b = 1".into(), false, window, cx);
    });
    assert!(app.in_window(cx, |window, cx| window.has_active_dialog(cx)));
}

/// A result longer than a page is saved whole, not just the rows on screen.
#[gpui_kit::test]
async fn exporting_a_long_result_writes_every_row(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let path = app.directory.join("all.csv");
    app.connect_duck(cx);
    let tab = app.update(cx, |view, window, cx| {
        view.new_query_tab_on("duck".to_string(), None, window, cx);
        let tab = view.active_tab.expect("a query tab");
        let sql = "SELECT * FROM generate_series(1, 1500) t(n)".to_string();
        view.request_run(tab, sql, false, window, cx);
        tab
    });
    app.update(cx, |view, _, cx| view.export_tab(tab, true, cx));
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();

    let text = std::fs::read_to_string(&path).expect("the exported file");
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!((lines.len(), lines[0], lines[1500]), (1501, "n", "1500"));
    app.update(cx, |view, _, _| {
        let job = view.export.as_ref().expect("the export's note");
        assert!(matches!(&job.outcome, Some(Ok(text)) if text.contains("1500")));
    });
}

/// A chat result can be charted, and saved whole past the rows its card holds.
#[gpui_kit::test]
async fn a_chat_result_is_charted_and_saved_whole(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    let path = app.directory.join("chat.csv");
    app.connect_duck(cx);
    app.update(cx, |view, window, cx| {
        view.set_mode(Mode::Chat, window, cx);
        view.chat.current.connection_id = "duck".to_string();
        let row = |n: u32| json!({ "n": n }).as_object().unwrap().clone();
        view.chat.current.items.push(Item::Assistant {
            text: String::new(),
            queries: vec![Query {
                id: "a".into(),
                sql: "SELECT * FROM generate_series(1, 1500) t(n)".into(),
                state: State::Done,
                row_count: 1500,
                columns: vec!["n".into()],
                rows: (1..=1000).map(row).collect(),
                ..Query::default()
            }],
            blocks: Vec::new(),
        });
        cx.notify();
    });
    app.in_window(cx, |window, cx| window.click(("chat-chart", 0usize), cx));
    app.update(cx, |view, _, cx| {
        assert_eq!(view.chat.charts.len(), 1);
        let card = (view.chat.current.id.clone(), 0, 0);
        view.export_chat_result(card, FileFormat::Csv, cx);
    });
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();

    let text = std::fs::read_to_string(&path).expect("the exported file");
    assert_eq!(text.split("\r\n").count(), 1501);
}

/// A failed statement can be sent for a fix, which only reaches the editor when
/// the user puts it there.
#[gpui_kit::test]
async fn a_suggested_fix_waits_to_be_put_in_the_editor(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    app.connect_duck(cx);
    let failing = "SELECT nam FROM generate_series(1, 3) t(n)";
    let fixed = "SELECT n FROM generate_series(1, 3) t(n)";
    let tab = app.update(cx, |view, window, cx| {
        view.new_query_tab_on("duck".to_string(), Some(failing.into()), window, cx);
        let tab = view.active_tab.expect("a query tab");
        view.request_run(tab, failing.into(), false, window, cx);
        tab
    });
    app.update(cx, |view, _, cx| {
        let query = view.query_tab_mut(tab).expect("the tab");
        assert!(query.error.is_some());
        assert_eq!(query.fix.as_ref().expect("an offer").sql, failing);
        let reply = format!("No column `nam`.\n```sql\n{fixed}\n```");
        view.receive_fix(tab, 0, Ok(reply), cx);
        // Nothing changes before the user says so.
        assert_eq!(view.tab_sql(tab, cx), failing);
    });
    app.in_window(cx, |window, cx| window.click(("fix-apply", tab), cx));
    app.update(cx, |view, _, cx| {
        assert_eq!(view.tab_sql(tab, cx), fixed);
        assert!(view.query_tab_mut(tab).expect("the tab").fix.is_none());
    });
}

/// The dry run of a statement that does not work offers the same fix; with no
/// model set up it leads to the settings, and nothing is sent.
#[gpui_kit::test]
async fn a_failed_dry_run_offers_a_fix(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    app.connect_duck(cx);
    let tab = app.update(cx, |view, window, cx| {
        view.new_query_tab_on("duck".to_string(), None, window, cx);
        let tab = view.active_tab.expect("a query tab");
        view.request_run(tab, "DELETE FROM no_such_table".into(), false, window, cx);
        tab
    });
    app.in_window(cx, |window, cx| window.click("guard-fix", cx));
    app.update(cx, |view, _, _| {
        assert!(view.settings.is_some());
        let query = view.query_tab_mut(tab).expect("the tab");
        assert!(query.error.is_some() && query.fix.is_some());
    });
}

/// On Redis and MongoDB a change waits for the user even with auto-run on, and
/// a command that reaches accounts is never offered.
#[gpui_kit::test]
async fn chat_commands_for_redis_and_mongodb_are_held_to_their_lists(cx: &mut TestAppContext) {
    use crate::core::model::conversation::State;
    let app = TestApp::open(cx).await;
    for (driver, private, change) in [
        (Driver::Redis, "ACL LIST", "DEL a"),
        (
            Driver::MongoDb,
            r#"{"operation":"find","database":"admin","collection":"system.users"}"#,
            r#"{"operation":"deleteMany","database":"shop","collection":"orders"}"#,
        ),
    ] {
        app.update(cx, |view, _, cx| {
            let id = format!("{driver:?}");
            view.profiles.push(Profile {
                config: ConnectionConfig {
                    id: id.clone(),
                    driver,
                    ..Default::default()
                },
                ..Default::default()
            });
            let calls: Vec<serde_json::Value> = [private, change]
                .iter()
                .enumerate()
                .map(|(index, script)| {
                    let arguments = json!({ "sql": script }).to_string();
                    json!({ "index": index, "id": format!("{id}-{index}"),
                        "function": { "arguments": arguments } })
                })
                .collect();
            let event = json!({ "choices": [{ "delta": { "tool_calls": calls } }] });
            let mut reply = crate::core::llm::Reply::default();
            reply
                .line(
                    crate::core::llm::Provider::OpenAi,
                    &format!("data: {event}"),
                )
                .unwrap();
            view.chat.access = crate::core::model::ai_access::AiAccess::Reads;
            view.chat.current = Default::default();
            view.chat.current.connection_id = id;
            view.receive_reply(Ok(reply), cx);
            let states: Vec<State> = view
                .chat
                .current
                .open_queries()
                .iter()
                .map(|query| query.state.clone())
                .collect();
            assert_eq!(states, [State::Failed, State::Waiting], "{driver:?}");
        });
    }
}

#[gpui_kit::test]
async fn a_newcomer_can_open_the_sample_data(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    // Without the two connections the tests start with: a first run.
    let file = app.update(cx, |view, window, cx| {
        view.profiles.clear();
        view.connected.clear();
        view.set_mode(Mode::Chat, window, cx);
        assert!(view.is_first_run());
        view.open_sample(window, cx);
        app.directory.join("sample.duckdb")
    });
    for _ in 0..200 {
        cx.run_until_parked();
        if app.update(cx, |view, _, _| view.connected.contains("sample")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    app.update(cx, |view, _, _| {
        assert!(view.connected.contains("sample"), "not connected");
        assert!(!view.is_first_run());
        // No model to ask yet, so the tables are shown.
        assert!(view.mode == Mode::Classic);
        let sample = view.profile("sample").expect("the sample's connection");
        assert_eq!(sample.config.database, file.display().to_string());
    });
}

#[gpui_kit::test]
async fn every_shortcut_is_a_keystroke_that_settings_can_show(_cx: &mut TestAppContext) {
    for shortcut in super::SHORTCUTS {
        assert!(
            gpui_kit::Keystroke::parse(shortcut.keys()).is_ok(),
            "{} is not a keystroke",
            shortcut.keys()
        );
    }
    assert_eq!(super::describe_keys("ctrl-shift-tab"), "Ctrl + Shift + Tab");
    assert_eq!(super::describe_keys("cmd-,"), "Cmd + ,");
    assert_eq!(super::describe_keys("f5"), "F5");
    assert_eq!(super::describe_keys("ctrl-space"), "Ctrl + Space");
}

#[gpui_kit::test]
async fn ctrl_tab_moves_through_the_tabs_and_wraps(cx: &mut TestAppContext) {
    let app = TestApp::open(cx).await;
    cx.update(super::bind_keys);
    app.update(cx, |view, window, cx| {
        view.set_mode(super::Mode::Classic, window, cx);
        view.active_connection = Some(PRODUCTION.to_string());
        for _ in 0..3 {
            view.new_query_tab(None, window, cx);
        }
    });
    let ids = app.update(cx, |view, _, _| {
        view.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>()
    });
    let [first, second, third]: [u64; 3] = ids.try_into().expect("three tabs");
    let active = |cx: &mut TestAppContext| app.update(cx, |view, _, _| view.active_tab);
    let press = |cx: &mut TestAppContext, keys: &'static str| {
        app.in_window(cx, |window, cx| {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(keys).expect("keystroke"), cx);
        })
    };
    assert_eq!(active(cx), Some(third));
    press(cx, "ctrl-tab");
    assert_eq!(active(cx), Some(first), "the last tab wraps to the first");
    press(cx, "ctrl-tab");
    assert_eq!(active(cx), Some(second));
    press(cx, "ctrl-shift-tab");
    assert_eq!(active(cx), Some(first));
    press(cx, "ctrl-shift-tab");
    assert_eq!(
        active(cx),
        Some(third),
        "the first tab wraps back to the last"
    );
}
