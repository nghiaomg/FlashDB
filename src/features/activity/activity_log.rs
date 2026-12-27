//! The activity log: filter, search, export and clear what was run.

use crate::app::AppView;
use crate::core::model::activity::{Entry, Kind, to_csv};
use crate::core::storage::{mcp_log, prefs};
use crate::i18n;
use crate::ui;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

/// Rows drawn; the rest is reached by searching, and exports hold everything.
const SHOWN: usize = 200;

struct ActivityLog {
    app: WeakEntity<AppView>,
    entries: Vec<Entry>,
    kind: Kind,
    search: Entity<InputState>,
    /// A second click on "clear" empties the log.
    armed: bool,
    _search: Subscription,
}

impl ActivityLog {
    fn filtered(&self, cx: &App) -> Vec<&Entry> {
        let needle = self.search.read(cx).value();
        self.entries
            .iter()
            .filter(|entry| entry.matches(self.kind, &needle))
            .collect()
    }

    fn export(&mut self, csv: bool, cx: &mut Context<Self>) {
        let entries = self.filtered(cx);
        let (file, text) = if csv {
            ("flashdb-activity.csv", to_csv(&entries))
        } else {
            (
                "flashdb-activity.json",
                serde_json::to_string_pretty(&entries).unwrap_or_default(),
            )
        };
        let _ = self
            .app
            .update(cx, |app, cx| app.save_file(file, text.into_bytes(), cx));
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.armed {
            self.armed = true;
        } else {
            self.armed = false;
            self.entries.clear();
            let _ = self.app.update(cx, |app, _| {
                prefs::clear_activity(&app.backend.store);
                mcp_log::clear(&mcp_log::path(app.backend.store.path()));
            });
        }
        cx.notify();
    }
}

fn time(ts: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%d/%m %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

impl Render for ActivityLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kinds = [
            (Kind::All, "activity.all"),
            (Kind::Changes, "activity.changes"),
            (Kind::Errors, "activity.errors"),
        ];
        let tabs = kinds.iter().enumerate().map(|(index, (kind, key))| {
            let kind = *kind;
            Button::new(("activity-kind", index))
                .ghost()
                .small()
                .selected(kind == self.kind)
                .label(i18n::t(key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = kind;
                    cx.notify();
                }))
        });
        let bar = h_flex()
            .gap_2()
            .items_center()
            .children(tabs)
            .child(div().flex_1().child(Input::new(&self.search).small()))
            .child(
                Button::new("activity-csv")
                    .outline()
                    .small()
                    .label("CSV")
                    .on_click(cx.listener(|this, _, _, cx| this.export(true, cx))),
            )
            .child(
                Button::new("activity-json")
                    .outline()
                    .small()
                    .label("JSON")
                    .on_click(cx.listener(|this, _, _, cx| this.export(false, cx))),
            )
            .child(
                Button::new("activity-clear")
                    .small()
                    .with_variant(if self.armed {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Ghost
                    })
                    .label(i18n::t(if self.armed {
                        "activity.confirmClear"
                    } else {
                        "activity.clear"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            );
        let muted = cx.theme().muted_foreground;
        let mut rows: Vec<Div> =
            self.filtered(cx)
                .into_iter()
                .take(SHOWN)
                .map(|entry| {
                    let mut detail = vec![time(entry.ts), entry.connection.clone()];
                    detail.push(format!("{} ms", entry.duration_ms));
                    if let Some(count) = entry.rows {
                        detail.push(i18n::tv("activity.rows", &[("count", count.to_string())]));
                    }
                    v_flex()
                        .gap_1()
                        .px_2()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(detail.join("  ·  ")),
                        )
                        .child(
                            div()
                                .font_family(ui::MONO)
                                .text_xs()
                                .max_h(px(60.))
                                .overflow_hidden()
                                .child(entry.statement.clone()),
                        )
                        .children(entry.error.clone().map(|error| {
                            div().text_xs().text_color(cx.theme().danger).child(error)
                        }))
                })
                .collect();
        if rows.is_empty() {
            rows.push(
                div()
                    .p_3()
                    .text_color(muted)
                    .child(i18n::t("activity.empty")),
            );
        }
        v_flex().gap_3().child(bar).child(
            v_flex()
                .id("activity-list")
                .h(px(460.))
                .overflow_y_scroll()
                .children(rows),
        )
    }
}

impl AppView {
    pub fn open_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.weak_entity();
        // MCP apps run in processes of their own, with a log of their own.
        let mut entries = prefs::activity(&self.backend.store);
        entries.extend(mcp_log::read(&mcp_log::path(self.backend.store.path())));
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.ts));
        let form = cx.new(|cx| {
            let hint = i18n::t("activity.search");
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let subscription = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            ActivityLog {
                app,
                entries,
                kind: Kind::All,
                search,
                armed: false,
                _search: subscription,
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("activity.title"))
                .width(px(900.))
                .child(form.clone())
        });
    }
}
