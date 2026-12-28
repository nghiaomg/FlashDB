//! The first screen, while nothing is set up: try the sample data, or say which
//! database there is to connect to.

use crate::app::{AppView, Mode, run_backend};
use crate::core::engine::sample;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::Profile;
use crate::core::sql::dialect::driver_label;
use crate::i18n;
use crate::ui;
use crate::ui::logo::{driver_card, driver_logo};
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// The id of the sample's connection, so that it is added once.
const SAMPLE: &str = "sample";

impl AppView {
    /// Nothing is set up yet, so there is nothing for the other views to show.
    pub(crate) fn is_first_run(&self) -> bool {
        self.profiles.is_empty() && self.chat.history.is_empty() && self.tabs.is_empty()
    }

    /// Servers found running here, each a click away.
    fn render_local_servers(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.local_servers.is_empty() {
            return None;
        }
        let servers = self
            .local_servers
            .clone()
            .into_iter()
            .enumerate()
            .map(|(index, driver)| {
                let theme = cx.theme();
                h_flex()
                    .flex_1()
                    .min_w(px(300.))
                    .gap_3()
                    .px_3()
                    .py_2()
                    .items_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .child(driver_logo(driver, px(28.), cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(driver_label(driver)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("localhost:{}", driver.default_port())),
                            ),
                    )
                    .child(
                        Button::new(("start-local", index))
                            .primary()
                            .small()
                            .label(i18n::t("connectionDialog.connect"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.connect_local(driver, window, cx)
                            })),
                    )
            })
            .collect::<Vec<_>>();
        Some(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(i18n::t("start.localTitle")),
                )
                .child(h_flex().flex_wrap().gap_2().children(servers)),
        )
    }

    pub(crate) fn render_start(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, soft) = (theme.muted_foreground, theme.secondary);
        // One frame: the tinted box itself, without a border on top of it.
        let sample = h_flex()
            .gap_4()
            .p_4()
            .items_center()
            .rounded_xl()
            .bg(soft)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i18n::t("start.sampleTitle")),
                    )
                    .child(div().text_color(muted).child(i18n::t("start.sampleText"))),
            )
            .child(
                Button::new("start-sample")
                    .primary()
                    .icon(ui::icon(IconName::Play))
                    .label(i18n::t("start.sampleButton"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_sample(window, cx))),
            );
        let kinds = [
            (Driver::Postgres, "PostgreSQL".to_string()),
            (Driver::MySql, "MySQL / MariaDB".to_string()),
            (Driver::DuckDb, i18n::t("start.duckFile")),
            (Driver::Sqlite, i18n::t("start.sqliteFile")),
            (Driver::MongoDb, "MongoDB".to_string()),
            (Driver::Redis, "Redis".to_string()),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (driver, label))| {
            driver_card(("start-kind", index), driver, label, false, cx).on_click(cx.listener(
                move |this, _, window, cx| this.open_new_connection(driver, false, window, cx),
            ))
        })
        .collect::<Vec<_>>();
        let local = self.render_local_servers(cx);
        let column = v_flex()
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .px_6()
            .py_8()
            .gap_6()
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i18n::t("start.title")),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_color(muted)
                            .child(i18n::t("start.subtitle")),
                    ),
            )
            .children(local)
            .child(sample)
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i18n::t("start.ownTitle")),
                    )
                    // Three to a row, so the cards keep their width as the window narrows.
                    .child(div().grid().grid_cols(3).gap_2().children(kinds))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("start-url")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon(IconName::Link))
                                    .label(i18n::t("start.url"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_connection(Driver::Postgres, true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("start-import")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon(IconName::Folder))
                                    .label(i18n::t("connections.import"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.import_connections(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("start-export")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon(IconName::Save))
                                    .label(i18n::t("connections.export"))
                                    .disabled(self.profiles.is_empty())
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.export_connections(cx)),
                                    ),
                            ),
                    ),
            );
        div()
            .id("start")
            .flex_1()
            .size_full()
            .overflow_y_scroll()
            .child(column)
    }

    /// Makes the sample database next to the settings file, if it is not there
    /// yet, and connects to it.
    pub(crate) fn open_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.backend.store.path().parent() else {
            return;
        };
        let path = folder.join("sample.duckdb");
        // Without a model to ask, the tables are what there is to see.
        if !self.chat.config.is_ready() {
            self.set_mode(Mode::Classic, window, cx);
        }
        self.set_status(i18n::t("connectionList.connecting"));
        let target = path.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |_| async move { sample::create(&target) },
            move |this, made, cx| {
                if let Err(error) = made {
                    this.set_status(i18n::tv("start.sampleFailed", &[("error", error)]));
                    cx.notify();
                    return;
                }
                if this.profile(SAMPLE).is_none() {
                    let profile = Profile {
                        config: ConnectionConfig {
                            id: SAMPLE.to_string(),
                            name: i18n::t("start.sampleName"),
                            driver: Driver::DuckDb,
                            host: String::new(),
                            port: 0,
                            database: path.display().to_string(),
                            ..ConnectionConfig::default()
                        },
                        ..Profile::default()
                    };
                    this.upsert_profile(profile, cx);
                }
                this.connect(SAMPLE.to_string(), cx);
            },
        );
    }
}
