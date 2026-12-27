//! Reading one long value: a dialog with the whole text, JSON laid out.

use super::ui;
use crate::domain::format::display_text;
use crate::i18n;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;

/// Lines drawn at most; the copy button still copies everything.
const SHOWN_LINES: usize = 2000;

/// The text shown for a value: JSON, also when stored as text, is indented.
pub fn readable(value: &Value) -> String {
    let parsed = match value {
        Value::String(text) if text.trim_start().starts_with(['{', '[']) => {
            serde_json::from_str::<Value>(text).ok()
        }
        Value::Object(_) | Value::Array(_) => Some(value.clone()),
        _ => None,
    };
    parsed
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or_else(|| display_text(value))
}

pub fn open(column: String, value: &Value, window: &mut Window, cx: &mut App) {
    let text = SharedString::from(readable(value));
    window.open_dialog(cx, move |dialog, _, cx| {
        let copy = text.clone();
        let lines: Vec<SharedString> = text
            .lines()
            .take(SHOWN_LINES)
            .map(|line| SharedString::from(line.to_string()))
            .collect();
        dialog.title(column.clone()).width(px(640.)).child(
            v_flex()
                .gap_2()
                .child(
                    v_flex()
                        .id("cell-value")
                        .h(px(360.))
                        .overflow_y_scroll()
                        .p_2()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded_md()
                        .font_family(ui::MONO)
                        .text_xs()
                        // An empty line keeps its height.
                        .children(
                            lines
                                .into_iter()
                                .map(|line| div().min_h(px(16.)).child(line)),
                        ),
                )
                .child(
                    h_flex().justify_end().child(
                        Button::new("cell-copy")
                            .label(i18n::t("table.copy"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                            }),
                    ),
                ),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::readable;
    use serde_json::json;

    #[test]
    fn json_is_indented_wherever_it_is_stored() {
        assert_eq!(readable(&json!("{\"a\":1}")), "{\n  \"a\": 1\n}");
        assert_eq!(readable(&json!([1])), "[\n  1\n]");
        assert_eq!(readable(&json!("{not json")), "{not json");
    }
}
