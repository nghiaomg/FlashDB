//! The MCP page of the settings: what AI apps may read, and how to add FlashDB
//! to one.

use crate::app::AppView;
use crate::core::model::mcp::McpAccess;
use crate::core::sql::dialect::driver_label;
use crate::core::storage::prefs;
use crate::features::settings::page::{Section, SettingsPage, card, columns, note, row};
use crate::i18n;
use crate::ui;
use crate::ui::logo::driver_logo;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::json;
use std::path::{Path, PathBuf};

/// The program an AI app is told to start.
fn program() -> PathBuf {
    // An AppImage runs from a folder that is gone at the next start.
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("flashdb"))
}

/// The entry of `mcpServers`, as Claude Desktop and Cursor read it.
fn config_text(program: &Path) -> String {
    let config = json!({
        "mcpServers": {
            "flashdb": { "command": program.to_string_lossy(), "args": ["mcp"] }
        }
    });
    serde_json::to_string_pretty(&config).unwrap_or_default()
}

fn command_text(program: &Path) -> String {
    format!(
        "claude mcp add --scope user flashdb -- \"{}\" mcp",
        program.to_string_lossy()
    )
}

impl AppView {
    /// One line for the overview of the settings.
    pub(crate) fn mcp_summary(&self) -> String {
        let access = prefs::mcp(&self.backend.store);
        let count = self
            .profiles
            .iter()
            .filter(|profile| access.connections.contains(&profile.config.id))
            .count();
        i18n::tv("mcp.sharedCount", &[("count", count.to_string())])
    }

    fn change_mcp(&mut self, change: impl FnOnce(&mut McpAccess), cx: &mut Context<Self>) {
        let mut access = prefs::mcp(&self.backend.store);
        change(&mut access);
        prefs::set_mcp(&self.backend.store, &access);
        cx.notify();
    }

    pub(crate) fn render_mcp(&self, page: &SettingsPage, cx: &mut Context<Self>) -> Div {
        let access = prefs::mcp(&self.backend.store);

        let mut shared = card("mcp.databases", IconName::Database, cx)
            .child(note(i18n::t("mcp.databasesHint"), cx));
        for (index, profile) in self.profiles.iter().enumerate() {
            let config = &profile.config;
            let id = config.id.clone();
            let on = Switch::new(("mcp-share", index))
                .checked(access.connections.contains(&config.id))
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    let (id, on) = (id.clone(), *on);
                    this.change_mcp(
                        |access| {
                            access.connections.retain(|other| *other != id);
                            if on {
                                access.connections.push(id);
                            }
                        },
                        cx,
                    );
                }));
            let details = format!("{} · {}", driver_label(config.driver), profile.env_name());
            shared = shared.child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(driver_logo(config.driver, px(22.), cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(config.name.clone()))
                            .child(note(details, cx)),
                    )
                    .child(on),
            );
        }
        if self.profiles.is_empty() {
            shared = shared.child(
                h_flex().child(
                    Button::new("mcp-add-connection")
                        .primary()
                        .icon(ui::icon(IconName::Plus))
                        .label(i18n::t("chat.addConnection"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_connection_dialog(None, window, cx);
                        })),
                ),
            );
        }
        let values = Switch::new("mcp-share-rows")
            .checked(access.share_rows)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                let on = *on;
                this.change_mcp(|access| access.share_rows = on, cx);
            }));
        let privacy = card("settings.privacy", IconName::ShieldCheck, cx).child(row(
            "mcp.shareRows",
            Some("mcp.shareRowsHint"),
            values,
            cx,
        ));

        let program = program();
        let snippet = |index: usize, label: &str, text: String, cx: &mut Context<Self>| {
            let copied = page.copied == Some(index);
            let button = Button::new(("mcp-copy", index))
                .small()
                .outline()
                .icon(ui::icon(if copied {
                    IconName::Check
                } else {
                    IconName::Copy
                }))
                .label(i18n::t(if copied { "mcp.copied" } else { "mcp.copy" }));
            let value = text.clone();
            let button = button.on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                if let Some(page) = &mut this.settings {
                    page.copied = Some(index);
                    page.section = Section::Mcp;
                }
                cx.notify();
            }));
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(i18n::t(label)))
                        .child(button),
                )
                .child(
                    v_flex()
                        .p_3()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .font_family(ui::MONO)
                        .text_xs()
                        .children(text.lines().map(|line| div().child(line.to_string()))),
                )
        };
        let setup = card("mcp.setup", IconName::Cable, cx)
            .child(note(i18n::t("mcp.steps"), cx))
            .child(snippet(0, "mcp.forDesktop", config_text(&program), cx))
            .child(note(i18n::t("mcp.where"), cx))
            .child(snippet(1, "mcp.forCode", command_text(&program), cx))
            .child(note(i18n::t("mcp.logged"), cx));

        columns(v_flex().gap_4().child(shared).child(privacy), setup)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` would come with it.
    use super::{command_text, config_text};
    use std::path::Path;

    #[test]
    fn a_windows_path_survives_both_ways_of_adding() {
        let program = Path::new(r"C:\Program Files\FlashDB\flashdb.exe");
        let config: serde_json::Value = serde_json::from_str(&config_text(program)).unwrap();
        let server = &config["mcpServers"]["flashdb"];
        assert_eq!(server["command"], r"C:\Program Files\FlashDB\flashdb.exe");
        assert_eq!(server["args"], serde_json::json!(["mcp"]));
        assert!(
            command_text(program).ends_with(r#"-- "C:\Program Files\FlashDB\flashdb.exe" mcp"#)
        );
    }
}
