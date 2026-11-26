mod commands;
mod db;
mod drivers;
mod mongo;
mod redis_driver;
mod store;

use std::collections::HashMap;
use std::sync::Arc;
use tauri::Manager;

pub struct AppState {
    pub store: store::Store,
    pub conns: tokio::sync::Mutex<HashMap<String, Arc<drivers::Conn>>>,
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let store = store::Store::open(config_dir.join("flashpostgre.json"));
            let theme = store
                .get("preferences.theme")
                .as_str()
                .unwrap_or("light")
                .to_string();
            app.manage(AppState {
                store,
                conns: Default::default(),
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
