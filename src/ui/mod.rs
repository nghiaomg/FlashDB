//! What the features share and that draws: the data grid, the cell view, icons,
//! menu entries and the bundled fonts.

pub mod cell_view;
pub mod grid;
pub mod logo;
pub mod markdown;
pub mod masking;
pub mod pg_types;
pub mod theme;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, v_flex};
use gpui_kit::*;

pub fn icon(name: IconName) -> Icon {
    Icon::new(name).small()
}

/// A dropdown entry that acts on a view.
pub fn menu_item<T: 'static>(
    view: &Entity<T>,
    label: String,
    run: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        view.update(cx, |this, cx| run(this, window, cx));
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

/// The text size of the app in pixels, as its bits. Set from the settings file
/// at start and by the Settings page; [`tune_theme`] applies it.
static FONT_SIZE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DEFAULT_FONT_SIZE.to_bits());
pub const DEFAULT_FONT_SIZE: f32 = 15.;

pub fn set_font_size(size: f32) {
    FONT_SIZE.store(size.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

pub fn font_size() -> f32 {
    f32::from_bits(FONT_SIZE.load(std::sync::atomic::Ordering::Relaxed))
}

/// Fonts and sizes of the whole app, and darker table headers: they are too
/// faint to read in the dark theme as shipped.
pub fn tune_theme(cx: &mut App) {
    let size = font_size();
    let theme = gpui_kit::component::theme::Theme::global_mut(cx);
    theme.font_family = FONT.into();
    theme.mono_font_family = MONO.into();
    theme.font_size = px(size);
    // The code font stays two pixels smaller than the text, as it was at 15.
    theme.mono_font_size = px(size - 2.);
    theme.table_head_foreground = theme.foreground.opacity(0.75);
}

/// A button that opens a list; `pick` gets the chosen index.
pub fn chooser<T: 'static>(
    id: impl Into<ElementId>,
    label: String,
    options: Vec<String>,
    this: &Entity<T>,
    pick: impl Fn(&mut T, usize, &mut Context<T>) + 'static,
) -> AnyElement {
    let this = this.clone();
    let pick = std::rc::Rc::new(pick);
    Button::new(id)
        .outline()
        .small()
        .label(label)
        .dropdown_menu(move |menu, _, _| {
            options.iter().enumerate().fold(
                menu.scrollable(true).max_h(px(320.)),
                |menu, (index, option)| {
                    let (this, pick) = (this.clone(), pick.clone());
                    menu.item(
                        PopupMenuItem::new(option.clone()).on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                pick(this, index, cx);
                                cx.notify();
                            });
                        }),
                    )
                },
            )
        })
        .into_any_element()
}
