//! Small pieces shared by the classic views.

use super::AppView;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, v_flex};
use gpui_kit::*;

pub fn icon(name: IconName) -> Icon {
    Icon::new(name).small()
}

/// A dropdown entry that acts on the app.
pub fn menu_item(
    app: &Entity<AppView>,
    label: String,
    run: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
) -> PopupMenuItem {
    let app = app.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        app.update(cx, |this, cx| run(this, window, cx));
    })
}

/// The centred note of an area that has nothing to show yet.
pub fn placeholder(name: IconName, text: String, cx: &App) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(name).large())
        .child(div().max_w(px(420.)).text_center().child(text))
}

/// The fonts ship inside the binary, so the app looks the same on every system.
const FONT: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

pub fn load_fonts(cx: &mut App) {
    let fonts: [&[u8]; 6] = [
        include_bytes!("../../assets/fonts/Inter-Regular.otf"),
        include_bytes!("../../assets/fonts/Inter-Medium.otf"),
        include_bytes!("../../assets/fonts/Inter-SemiBold.otf"),
        include_bytes!("../../assets/fonts/Inter-Bold.otf"),
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"),
        include_bytes!("../../assets/fonts/JetBrainsMono-Bold.ttf"),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts.map(Into::into).to_vec()) {
        eprintln!("cannot load the bundled fonts: {error}");
    }
}

/// Fonts and sizes of the whole app, and darker table headers: they are too
/// faint to read in the dark theme as shipped.
pub fn tune_theme(cx: &mut App) {
    let theme = gpui_kit::component::theme::Theme::global_mut(cx);
    theme.font_family = FONT.into();
    theme.mono_font_family = MONO.into();
    theme.font_size = px(15.);
    theme.mono_font_size = px(13.);
    theme.table_head_foreground = theme.foreground.opacity(0.75);
}
