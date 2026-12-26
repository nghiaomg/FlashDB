//! Which model the chat mode talks to.

use super::AppView;
use crate::backend::prefs;
use crate::domain::llm::{Config, Provider};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;

struct SettingsForm {
    app: WeakEntity<AppView>,
    provider: Provider,
    base_url: Entity<InputState>,
    model: Entity<InputState>,
    api_key: Entity<InputState>,
}

impl SettingsForm {
    fn config(&self, cx: &App) -> Config {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        Config {
            provider: self.provider,
            base_url: value(&self.base_url),
            model: value(&self.model),
            api_key: value(&self.api_key),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = self.config(cx);
        let _ = self.app.update(cx, |app, cx| {
            prefs::set_llm(&app.backend.store, &config);
            app.chat.config = config;
            app.chat.error = None;
            cx.notify();
        });
        window.close_dialog(cx);
    }

    fn set_provider(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider != provider {
            self.provider = provider;
            // The other server has other names and another key.
            for input in [&self.base_url, &self.model, &self.api_key] {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
            cx.notify();
        }
    }
}

impl Render for SettingsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let config = self.config(cx);
        let field = |label: &str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(i18n::t(label)))
                .child(Input::new(input))
        };
        let provider = |id: &'static str, label: &str, value: Provider| {
            Button::new(id)
                .outline()
                .small()
                .selected(self.provider == value)
                .label(label.to_string())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_provider(value, window, cx)),
                )
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(provider("anthropic", "Anthropic", Provider::Anthropic))
                    .child(provider(
                        "openai",
                        &i18n::t("chat.openAiCompatible"),
                        Provider::OpenAi,
                    )),
            )
            .child(field("chat.apiKey", &self.api_key))
            .child(field("chat.model", &self.model))
            .child(field("chat.baseUrl", &self.base_url))
            .child(div().text_xs().text_color(muted).child(i18n::tv(
                "chat.defaultUrl",
                &[("url", self.provider.default_base_url().to_string())],
            )))
            .children(config.leaks_key().then(|| {
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(i18n::t("chat.plainHttp"))
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::t("chat.privacy")),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("save-llm")
                        .primary()
                        .label(i18n::t("chat.save"))
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
}

impl AppView {
    pub fn open_chat_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = self.chat.config.clone();
        let app = cx.entity().downgrade();
        let form = cx.new(|cx| {
            let mut input = |value: &str, masked: bool| {
                let value = value.to_string();
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(masked)
                        .default_value(value)
                })
            };
            SettingsForm {
                app,
                provider: config.provider,
                base_url: input(&config.base_url, false),
                model: input(config.model(), false),
                api_key: input(&config.api_key, true),
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("chat.settings"))
                .width(px(520.))
                .child(form.clone())
        });
    }
}
