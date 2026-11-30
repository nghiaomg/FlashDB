mod commands;
mod db;
mod drivers;
mod mongo;
mod native_ops;
mod redis_driver;
mod ssh_tunnel;
mod store;
mod types;

use std::collections::HashMap;
use std::sync::Arc;
use tauri::Manager;

pub struct AppState {
    pub store: store::Store,
    pub conns: tokio::sync::Mutex<HashMap<String, Arc<drivers::Conn>>>,
    /// In-flight query cancel senders keyed by connection id: (generation, sender).
    pub cancellations: tokio::sync::Mutex<HashMap<String, (u64, tokio::sync::oneshot::Sender<()>)>>,
    pub cancel_seq: std::sync::atomic::AtomicU64,
    /// In-flight queries tracked by query id, independent of connection-level cancellation.
    pub active_queries: Arc<native_ops::ActiveQueryRegistry>,
}

/// Only local application origins may be navigated to. External origins are blocked so a
/// compromised renderer cannot move the webview to an attacker-controlled page.
fn navigation_allowed(scheme: &str, host: Option<&str>, path: &str) -> bool {
    match scheme {
        "tauri" | "ipc" => true,
        "about" => path == "blank",
        "http" | "https" => matches!(
            host,
            Some("localhost" | "127.0.0.1" | "::1" | "[::1]" | "ipc.localhost")
        ),
        _ => false,
    }
}

pub fn run() {
    let navigation_guard =
        tauri::plugin::Builder::<tauri::Wry, ()>::new("flashdb-navigation-guard")
            .on_navigation(|_webview, url| {
                navigation_allowed(url.scheme(), url.host_str(), url.path())
            })
            .build();

    tauri::Builder::default()
        .plugin(navigation_guard)
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let store = store::Store::open(config_dir.join("flashdb.json"))
                .map_err(std::io::Error::other)?;
            let theme = store
                .get("preferences.theme")
                .as_str()
                .unwrap_or("light")
                .to_string();
            app.manage(AppState {
                store,
                conns: Default::default(),
                cancellations: Default::default(),
                cancel_seq: Default::default(),
                active_queries: Arc::new(native_ops::ActiveQueryRegistry::new()),
            });

            if let Some(window) = app.get_webview_window("main") {
                let color = if theme == "dark" {
                    tauri::window::Color(15, 17, 21, 255)
                } else {
                    tauri::window::Color(255, 255, 255, 255)
                };
                let _ = window.set_background_color(Some(color));

                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
                    if let Some(window) = handle.get_webview_window("main") {
                        if !window.is_visible().unwrap_or(false) {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::store_get,
            commands::store_set,
            commands::store_delete,
            commands::connection_test,
            commands::connection_connect,
            commands::connection_disconnect,
            commands::connection_list,
            commands::connection_active,
            commands::query_run,
            commands::query_explain,
            commands::query_run_batch,
            commands::query_transaction,
            commands::query_cancel,
            commands::run_native_db_cli,
            commands::register_running_query,
            commands::cancel_running_query,
            commands::list_running_queries,
            commands::upsert_scheduled_task,
            commands::list_scheduled_tasks,
            commands::list_due_scheduled_tasks,
            commands::mark_scheduled_task_run,
            commands::remove_scheduled_task,
            commands::schema_databases,
            commands::schema_schemas,
            commands::schema_tables,
            commands::schema_columns,
            commands::schema_indexes,
            commands::schema_primary_keys,
            commands::schema_count,
            commands::schema_preview,
            commands::save_text_file,
            commands::window_minimize,
            commands::window_maximize,
            commands::window_close,
            commands::window_is_maximized,
            commands::window_show,
            commands::window_set_background,
            commands::window_get_initial_theme
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::navigation_allowed;

    #[test]
    fn navigation_allows_application_and_local_origins() {
        assert!(navigation_allowed("tauri", Some("localhost"), "/"));
        assert!(navigation_allowed("ipc", Some("localhost"), "/"));
        assert!(navigation_allowed("http", Some("127.0.0.1"), "/"));
        assert!(navigation_allowed("http", Some("localhost"), "/"));
        assert!(navigation_allowed("https", Some("[::1]"), "/"));
        assert!(navigation_allowed("http", Some("ipc.localhost"), "/"));
        assert!(navigation_allowed("about", None, "blank"));
    }

    #[test]
    fn navigation_blocks_external_and_dangerous_origins() {
        assert!(!navigation_allowed("https", Some("evil.example"), "/"));
        assert!(!navigation_allowed("http", Some("attacker.local"), "/"));
        assert!(!navigation_allowed("file", None, "/etc/passwd"));
        assert!(!navigation_allowed("data", None, "text/html,evil"));
        assert!(!navigation_allowed("javascript", None, "alert(1)"));
        assert!(!navigation_allowed("about", None, "config"));
        assert!(!navigation_allowed("https", None, "/"));
    }
}
