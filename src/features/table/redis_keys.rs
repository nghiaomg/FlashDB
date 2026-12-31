//! Key-level actions on a Redis key shown as a table: setting or removing its
//! expiry, renaming it, and deleting it. Each action opens a dialog that says
//! what it will write, and runs one transaction through the same path as a grid
//! edit, so the server enforces the same allow-list and the query log records it.

use crate::app::{AppView, TabBody, run_backend};
use crate::core::engine::redis_driver::{self, KeyInfo};
use crate::core::engine::redis_edit;
use crate::core::model::driver::Driver;
use crate::core::service;
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

/// What a key action writes, with its values already read from the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyWrite {
    /// `EXPIRE`: the key expires after this many seconds.
    Expire(i64),
    /// `PERSIST`: the key loses its expiry and lives until it is deleted.
    Persist,
    /// `RENAMENX` to this name: it renames only when the name is free.
    Rename(String),
    /// `UNLINK`: the key is deleted.
    Delete,
}

impl KeyWrite {
    /// The command this write runs against `key`, or why it may not run.
    pub fn command(&self, key: &str) -> Result<String, String> {
        match self {
            KeyWrite::Expire(seconds) => redis_edit::expire_command(key, *seconds),
            KeyWrite::Persist => redis_edit::persist_command(key),
            KeyWrite::Rename(new_name) => redis_edit::rename_command(key, new_name),
            KeyWrite::Delete => redis_edit::unlink_command(key),
        }
    }
}

/// The dialog a key action opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDialog {
    Ttl,
    Rename,
    Delete,
}

/// The one-line summary of a key's type and expiry that the table header shows.
pub fn summary(info: &KeyInfo) -> String {
    let expiry = match info.ttl_ms {
        -2 => i18n::t("redis.keyMissing"),
        -1 => i18n::t("redis.noExpiry"),
        ms => i18n::tv(
            "redis.ttlLeft",
            &[("seconds", ((ms + 999) / 1000).to_string())],
        ),
    };
    format!("{} · {expiry}", info.key_type)
}

/// The dialog body: an input where the action needs a value, the reason a value
/// was refused, and the buttons that write or cancel.
pub struct KeyForm {
    app: WeakEntity<AppView>,
    tab_id: u64,
    dialog: KeyDialog,
    key: String,
    /// The expiry the key had when the dialog opened, in milliseconds.
    ttl_ms: i64,
    input: Option<Entity<InputState>>,
    error: Option<SharedString>,
}

impl KeyForm {
    fn new(
        app: WeakEntity<AppView>,
        tab_id: u64,
        dialog: KeyDialog,
        key: String,
        ttl_ms: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = match dialog {
            // The field starts at the seconds left, rounded up, so saving keeps the expiry.
            KeyDialog::Ttl if ttl_ms >= 0 => Some(((ttl_ms + 999) / 1000).to_string()),
            KeyDialog::Ttl => Some(String::new()),
            KeyDialog::Rename => Some(key.clone()),
            KeyDialog::Delete => None,
        };
        let input =
            initial.map(|text| cx.new(|cx| InputState::new(window, cx).default_value(text)));
        Self {
            app,
            tab_id,
            dialog,
            key,
            ttl_ms,
            input,
            error: None,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    /// Reads the form into a write and hands it to the app. A value that is
    /// refused stays in the dialog with the reason.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let write = match self.dialog {
            KeyDialog::Ttl => match redis_edit::parse_seconds(&typed) {
                Ok(seconds) => KeyWrite::Expire(seconds),
                Err(error) => return self.refuse(error, cx),
            },
            KeyDialog::Rename => KeyWrite::Rename(typed),
            KeyDialog::Delete => KeyWrite::Delete,
        };
        self.send(write, window, cx);
    }

    fn send(&mut self, write: KeyWrite, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = write.command(&self.key) {
            return self.refuse(error, cx);
        }
        let app = self.app.clone();
        let tab_id = self.tab_id;
        let _ = app.update(cx, |view, cx| view.apply_key_write(tab_id, write, cx));
        window.close_dialog(cx);
    }

    fn refuse(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }
}

impl Render for KeyForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (prompt, confirm, danger) = match self.dialog {
            KeyDialog::Ttl => (
                i18n::tv("redis.ttlPrompt", &[("key", self.key.clone())]),
                i18n::t("redis.setTtl"),
                false,
            ),
            KeyDialog::Rename => (
                i18n::tv("redis.renamePrompt", &[("key", self.key.clone())]),
                i18n::t("common.rename"),
                false,
            ),
            KeyDialog::Delete => (
                i18n::tv("redis.deletePrompt", &[("key", self.key.clone())]),
                i18n::t("redis.deleteKey"),
                true,
            ),
        };
        let mut body = v_flex().gap_3().child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(prompt),
        );
        if let Some(input) = &self.input {
            body = body.child(Input::new(input).small());
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        }
        // Removing the expiry is offered only when the key has one.
        let persist = self.dialog == KeyDialog::Ttl && self.ttl_ms >= 0;
        let confirm_button = if danger {
            Button::new("redis-confirm").danger()
        } else {
            Button::new("redis-confirm").primary()
        };
        body.child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(div().when(persist, |row| {
                    row.child(
                        Button::new("redis-persist")
                            .outline()
                            .label(i18n::t("redis.removeExpiry"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send(KeyWrite::Persist, window, cx)
                            })),
                    )
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("redis-cancel")
                                .ghost()
                                .label(i18n::t("common.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            confirm_button.label(confirm).on_click(
                                cx.listener(|this, _, window, cx| this.submit(window, cx)),
                            ),
                        ),
                ),
        )
    }
}

impl AppView {
    /// Opens a key action's dialog for the key the table in `tab_id` shows.
    /// Rename and delete wait until the table's pending grid edits are applied
    /// or reverted, since both change which key those edits belong to.
    pub fn open_key_dialog(
        &mut self,
        tab_id: u64,
        dialog: KeyDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (key, ttl_ms, pending) = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) if view.driver == Driver::Redis => (
                view.table.clone(),
                view.key_info.as_ref().map_or(-2, |info| info.ttl_ms),
                view.grid.read(cx).delegate().edits.len(),
            ),
            _ => return,
        };
        if dialog != KeyDialog::Ttl && pending > 0 {
            self.set_status(i18n::t("redis.applyFirst"));
            cx.notify();
            return;
        }
        let app = cx.weak_entity();
        let title = match dialog {
            KeyDialog::Ttl => i18n::t("redis.ttlTitle"),
            KeyDialog::Rename => i18n::t("redis.renameTitle"),
            KeyDialog::Delete => i18n::t("redis.deleteTitle"),
        };
        let form = cx.new(|cx| KeyForm::new(app, tab_id, dialog, key, ttl_ms, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(460.))
                .child(form.clone())
        });
    }

    /// Reads the type and expiry of the key `tab_id` shows, for its header.
    pub fn load_key_info(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some((connection_id, schema, key)) = self.key_target(tab_id) else {
            return;
        };
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::redis_key_info(&backend, &connection_id, &schema, &key).await
            },
            move |this, reply, cx| {
                if reply["ok"].as_bool() != Some(true) {
                    return;
                }
                let info = KeyInfo {
                    key_type: reply["type"].as_str().unwrap_or("none").to_string(),
                    ttl_ms: reply["ttlMs"].as_i64().unwrap_or(-2),
                };
                if let Some(TabBody::Table(view)) = this
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == tab_id)
                    .map(|tab| &mut tab.body)
                {
                    view.key_info = Some(info);
                }
                cx.notify();
            },
        );
    }

    /// Runs one key write as a transaction, then reports the result and updates
    /// the tab. The driver checks the write again before it is sent.
    pub fn apply_key_write(&mut self, tab_id: u64, write: KeyWrite, cx: &mut Context<Self>) {
        let Some((connection_id, schema, key)) = self.key_target(tab_id) else {
            return;
        };
        let statement = redis_driver::parse_schema(&schema).and_then(|db| {
            write
                .command(&key)
                .map(|command| redis_edit::statement(db, &[command]))
        });
        let statements = match statement {
            Ok(statement) => vec![statement],
            Err(error) => {
                self.set_status(error);
                cx.notify();
                return;
            }
        };
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::query_transaction(&backend, &connection_id, &statements).await
            },
            move |this, reply, cx| {
                if reply["ok"].as_bool() != Some(true) {
                    let message = Self::reply_error(&reply);
                    this.set_status(format!("{}: {message}", i18n::t("data.transactionFailed")));
                    cx.notify();
                    return;
                }
                let changed: u64 = reply["affectedCounts"]
                    .as_array()
                    .map(|counts| counts.iter().filter_map(Value::as_u64).sum())
                    .unwrap_or(0);
                this.finish_key_write(tab_id, write, changed, cx);
            },
        );
    }

    /// Shows the outcome of a key write. `changed` is the number of keys the
    /// command changed: 0 means it found nothing to do, such as a missing key.
    fn finish_key_write(
        &mut self,
        tab_id: u64,
        write: KeyWrite,
        changed: u64,
        cx: &mut Context<Self>,
    ) {
        match write {
            KeyWrite::Expire(_) => {
                let message = if changed == 1 {
                    i18n::t("redis.ttlSet")
                } else {
                    i18n::t("redis.keyMissing")
                };
                self.set_status(message);
                self.load_key_info(tab_id, cx);
            }
            KeyWrite::Persist => {
                let message = if changed == 1 {
                    i18n::t("redis.ttlRemoved")
                } else {
                    i18n::t("redis.noTtlToRemove")
                };
                self.set_status(message);
                self.load_key_info(tab_id, cx);
            }
            KeyWrite::Rename(new_name) => {
                if changed != 1 {
                    self.set_status(i18n::t("redis.renameExists"));
                    cx.notify();
                    return;
                }
                // The tab follows the key to its new name.
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    tab.title = new_name.clone().into();
                    if let TabBody::Table(view) = &mut tab.body {
                        view.table = new_name;
                    }
                }
                self.set_status(i18n::t("redis.renamed"));
                self.load_table(tab_id, cx);
                self.load_key_info(tab_id, cx);
                self.refresh_explorer(cx);
            }
            KeyWrite::Delete => {
                let message = if changed == 1 {
                    i18n::t("redis.keyDeleted")
                } else {
                    i18n::t("redis.keyMissing")
                };
                self.set_status(message);
                self.close_tab(tab_id, cx);
                self.refresh_explorer(cx);
            }
        }
        cx.notify();
    }

    /// The connection, database and key that the Redis table `tab_id` shows.
    fn key_target(&self, tab_id: u64) -> Option<(String, String, String)> {
        match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) if view.driver == Driver::Redis => Some((
                view.connection_id.clone(),
                view.schema.clone(),
                view.table.clone(),
            )),
            _ => None,
        }
    }
}
