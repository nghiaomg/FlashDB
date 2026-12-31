//! Markdown that may quote a model. A link's text and its address are both
//! chosen by whoever wrote them, so none opens without the user seeing where it
//! goes, and only web addresses open at all.

use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

pub fn view(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    let text: SharedString = without_images(&text.into()).into();
    TextView::markdown(id, text).on_link_click(|url, event, window, cx| {
        let asked = match event {
            ClickEvent::Mouse(click) => {
                matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
            }
            ClickEvent::Keyboard(_) => true,
            ClickEvent::Touch(click) => !click.long_press,
        };
        if asked {
            ask(url.clone(), window, cx);
        }
    })
}

/// Replaces every image with its alt text. A model-written image would load
/// from whatever address it names, which tells that address the app is open
/// and can show a picture the user never asked for, so images are not shown.
fn without_images(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("![") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let parsed = after.find("](").and_then(|close| {
            let alt = &after[..close];
            let tail = &after[close + 2..];
            let end = tail.find(')')?;
            (!alt.contains('\n')).then(|| (alt.to_string(), &tail[end + 1..]))
        });
        match parsed {
            Some((alt, remaining)) => {
                out.push_str(&alt);
                rest = remaining;
            }
            None => {
                out.push_str("![");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod image_tests {
    use super::without_images;

    #[test]
    fn an_image_becomes_its_alt_text() {
        assert_eq!(
            without_images("see ![chart](https://x.example/a.png) now"),
            "see chart now"
        );
        assert_eq!(without_images("no image ![ here"), "no image ![ here");
    }
}

/// Whether `url` is a web address: not a file, a program or anything another
/// handler of the system would take.
fn web_address(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Shows where a link goes, and opens it if that is a web address and the user
/// says so.
fn ask(url: SharedString, window: &mut Window, cx: &mut App) {
    let openable = web_address(&url);
    window.open_dialog(cx, move |dialog, _, cx| {
        let (copied, opened) = (url.to_string(), url.clone());
        let footer = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("link-copy")
                    .ghost()
                    .label(i18n::t("link.copy"))
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        window.close_dialog(cx);
                    }),
            )
            .child(
                Button::new("link-cancel")
                    .outline()
                    .label(i18n::t(match openable {
                        true => "common.cancel",
                        false => "common.close",
                    }))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .children(openable.then(|| {
                Button::new("link-open")
                    .primary()
                    .label(i18n::t("link.open"))
                    .on_click(move |_, window, cx| {
                        cx.open_url(&opened);
                        window.close_dialog(cx);
                    })
            }));
        dialog
            .title(i18n::t(match openable {
                true => "link.title",
                false => "link.refused",
            }))
            .width(px(520.))
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t(match openable {
                                true => "link.check",
                                false => "link.webOnly",
                            })),
                    )
                    .child(
                        div()
                            .id("link-address")
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .text_sm()
                            .font_family(cx.theme().mono_font_family.clone())
                            .child(url.clone()),
                    )
                    .child(footer),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::web_address;

    #[test]
    fn only_web_addresses_can_be_opened() {
        for url in ["https://example.com/a?b=c#d", "HTTP://localhost:8080/"] {
            assert!(web_address(url), "{url}");
        }
        for url in [
            "file:///usr/bin/xcalc",
            "C:\\Windows\\System32\\calc.exe",
            "\\\\server\\share\\run.bat",
            "javascript:alert(1)",
            "ms-msdt:/id",
            "mailto:a@example.com",
            "www.example.com",
            "https:example.com",
            "https://example.com/\nfile:///etc/passwd",
            " https://example.com",
            "",
        ] {
            assert!(!web_address(url), "{url:?}");
        }
    }
}
