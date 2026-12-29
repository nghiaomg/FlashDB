//! Applies a colour theme, and draws the preview of each one in Settings.

use crate::app::parse_hex_color;
use crate::core::model::theme::{self as palettes, Palette};
use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeMode};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// Makes `id` the current theme. An unknown id gives the default one.
pub fn apply(id: &str, cx: &mut App) {
    let id = palettes::known(id);
    let mode = if palettes::is_dark(id) {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    // Back to the toolkit's own theme for this mode, then the palette over it.
    Theme::change(mode, None::<&mut Window>, cx);
    if let Some(palette) = palettes::palette(id) {
        match serde_json::from_value::<ThemeConfig>(config(palette)) {
            Ok(config) => Theme::update(cx, |theme| theme.apply_config(&Rc::new(config))),
            Err(error) => eprintln!("cannot read theme {id}: {error}"),
        }
    }
}

/// The toolkit's theme format: the colours of the palette, the rest it fills in.
fn config(palette: &Palette) -> Value {
    json!({
        "name": palette.id,
        "mode": if palette.dark { "dark" } else { "light" },
        "colors": {
            "background": palette.background,
            "foreground": palette.foreground,
            "border": palette.border,
            "input.border": palette.border,
            "muted.background": palette.sidebar,
            "muted.foreground": palette.muted,
            "sidebar.background": palette.sidebar,
            "sidebar.foreground": palette.foreground,
            "sidebar.border": palette.border,
            "primary.background": palette.primary,
            "primary.foreground": palette.primary_foreground,
            "secondary.background": palette.selected,
            "secondary.foreground": palette.foreground,
            "accent.background": palette.selected,
            "selection.background": palette.selected,
            "success.background": palette.success,
            "warning.background": palette.warning,
            "danger.background": palette.danger,
        }
    })
}

/// A small window in the colours of `id`: a sidebar, a table and the buttons.
pub fn preview(id: &str, selected: bool) -> Div {
    let palette = palettes::preview(id);
    let colour = |hex: &str| rgb(parse_hex_color(hex));
    let bar = |width: f32, fill: Rgba| div().w(px(width)).h(px(5.)).rounded_full().bg(fill);
    let row = |fill: &str| {
        h_flex()
            .h(px(13.))
            .px_1()
            .items_center()
            .rounded_sm()
            .bg(colour(fill))
    };
    h_flex()
        .w(px(164.))
        .h(px(100.))
        .rounded_lg()
        .overflow_hidden()
        .border_2()
        .border_color(if selected {
            colour(palette.primary)
        } else {
            colour(palette.border)
        })
        .bg(colour(palette.background))
        .child(
            v_flex()
                .w(px(40.))
                .h_full()
                .p_2()
                .gap_1()
                .bg(colour(palette.sidebar))
                .child(
                    div()
                        .size(px(10.))
                        .rounded_full()
                        .bg(colour(palette.primary)),
                )
                .child(bar(22., colour(palette.muted)))
                .child(bar(18., colour(palette.muted))),
        )
        .child(
            v_flex()
                .flex_1()
                .p_2()
                .gap_2()
                .child(bar(56., colour(palette.foreground)))
                .child(
                    v_flex()
                        .gap_1()
                        .child(row(palette.selected).child(bar(40., colour(palette.foreground))))
                        .child(row(palette.background).child(bar(48., colour(palette.muted))))
                        .child(row(palette.background).child(bar(30., colour(palette.muted)))),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .w(px(30.))
                                .h(px(12.))
                                .rounded_sm()
                                .bg(colour(palette.primary)),
                        )
                        .child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(colour(palette.success)),
                        )
                        .child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(colour(palette.warning)),
                        )
                        .child(div().size(px(8.)).rounded_full().bg(colour(palette.danger))),
                ),
        )
}

#[cfg(test)]
mod tests {
    use crate::core::model::theme::THEMES;

    /// WCAG relative luminance of a `#rrggbb` colour.
    fn luminance(hex: &str) -> f64 {
        let channel = |start: usize| {
            let value = u8::from_str_radix(&hex[start..start + 2], 16).unwrap_or(0) as f64 / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
    }

    fn contrast(a: &str, b: &str) -> f64 {
        let (light, dark) = {
            let (x, y) = (luminance(a), luminance(b));
            if x > y { (x, y) } else { (y, x) }
        };
        (light + 0.05) / (dark + 0.05)
    }

    /// Body text stays readable on every surface it sits on, in every theme.
    #[test]
    fn body_text_has_enough_contrast_in_every_theme() {
        for palette in THEMES.iter() {
            for surface in [palette.background, palette.sidebar, palette.selected] {
                let ratio = contrast(palette.foreground, surface);
                assert!(
                    ratio >= 4.5,
                    "{}: foreground on {surface} is {ratio:.2}:1",
                    palette.id
                );
            }
        }
    }
}
