//! FlashDB: a multi-engine database client (PostgreSQL, MySQL/MariaDB,
//! DuckDB, MongoDB, Redis) built on GPUI.

// The backend and domain layers expose more API than the window uses yet
// (CSV import, add-row, diagnostics, filter builder, history panels). Silence
// the dead-code lint for those modules until each feature is wired in.
#![allow(dead_code)]
// A release build on Windows must not open a console next to the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
mod domain;
mod i18n;

use gpui_kit::*;

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            app::load_fonts(cx);
            app::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| app::AppView::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
