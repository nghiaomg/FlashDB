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

/// Table headers are too faint to read in the dark theme as shipped.
pub fn tune_theme(cx: &mut App) {
    let theme = gpui_kit::component::theme::Theme::global_mut(cx);
    theme.table_head_foreground = theme.foreground.opacity(0.75);
}
