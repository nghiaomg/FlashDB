//! FlashDB: a multi-engine database client (PostgreSQL, MySQL/MariaDB,
//! DuckDB, MongoDB, Redis) built on GPUI.

// A release build on Windows must not open a console next to the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod features;
mod i18n;
mod ui;

use gpui_kit::*;

fn main() {
    app::crash::install();
    // `flashdb mcp` opens no window: it answers an AI app over stdio.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return features::mcp::serve(app::settings_file());
    }
    // `flashdb query` and `flashdb migrate` run a script and exit, with no window.
    if let Some(command @ ("query" | "migrate")) = std::env::args().nth(1).as_deref() {
        let args: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(features::cli::run(command, &args));
    }
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            app::load_fonts(cx);
            app::bind_keys(cx);
            let screen = cx.primary_display().map(|d| d.visible_bounds().size);
            let bounds = Bounds::centered(None, window_size(screen), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(880.), px(540.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("FlashDB".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| app::AppView::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}

/// The first size of the window, small enough to be seen whole, its title bar
/// included, on a laptop whose screen is scaled up.
fn window_size(screen: Option<Size<Pixels>>) -> Size<Pixels> {
    let wanted = size(px(1100.), px(700.));
    match screen {
        Some(screen) => wanted.min(&size(screen.width * 0.9, screen.height * 0.85)),
        None => wanted,
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` would come with it.
    use super::window_size;
    use gpui_kit::{px, size};

    #[test]
    fn the_window_fits_inside_the_screen() {
        // 1920x1080 at 125% and 1366x768 at 100%, less their taskbars.
        for (width, height) in [(1536., 816.), (1366., 728.), (2560., 1400.)] {
            let window = window_size(Some(size(px(width), px(height))));
            assert!(window.width <= px(width * 0.9), "{width}x{height}");
            // Room for the title bar, which the size does not count.
            assert!(window.height + px(40.) <= px(height), "{width}x{height}");
            assert!(window.width <= px(1100.) && window.height <= px(700.));
        }
    }
}
