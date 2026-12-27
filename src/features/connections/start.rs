//! The first screen, while nothing is set up: try the sample data, or say which
//! database there is to connect to.

use crate::app::{AppView, Mode, run_backend};
use crate::core::engine::sample;
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::model::profile::Profile;
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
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

    pub(crate) fn render_start(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, border, soft) = (theme.muted_foreground, theme.border, theme.secondary);
        let sample = h_flex()
            .gap_4()
            .p_4()
            .items_center()
            .rounded_xl()
            .border_1()
            .border_color(border)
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
            (Driver::MongoDb, "MongoDB".to_string()),
            (Driver::Redis, "Redis".to_string()),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (driver, label))| {
            Button::new(("start-kind", index))
                .outline()
                .flex_1()
                .h(px(52.))
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_new_connection(driver, false, window, cx)
                }))
        })
        .collect::<Vec<_>>();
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
            .child(sample)
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(i18n::t("start.ownTitle")),
                    )
                    .child(h_flex().gap_2().children(kinds))
                    .child(
                        h_flex().child(
                            Button::new("start-url")
                                .ghost()
                                .small()
                                .icon(ui::icon(IconName::Link))
                                .label(i18n::t("start.url"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_connection(Driver::Postgres, true, window, cx)
                                })),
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
