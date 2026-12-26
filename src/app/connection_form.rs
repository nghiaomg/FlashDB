//! Connection dialog: create or edit a profile, either field by field or from
//! a connection string, with a test button. Port of `ConnectionDialog.svelte`.

use super::{AppView, run_backend};
use crate::backend::db::{ConnectionConfig, Driver, SslSetting};
use crate::backend::service::{self, Backend};
use crate::domain::connection_url::{format_connection_url, url_to_profile};
use crate::domain::dialect::driver_label;
use crate::domain::profile::{Environment, Profile, new_profile_id};
use crate::i18n;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::sync::Arc;

const DRIVERS: [Driver; 5] = [
    Driver::Postgres,
    Driver::MySql,
    Driver::DuckDb,
    Driver::MongoDb,
    Driver::Redis,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SslChoice {
    Off,
    Prefer,
    Require,
}

impl SslChoice {
    fn setting(self) -> Option<SslSetting> {
        match self {
            SslChoice::Off => None,
            SslChoice::Prefer => Some(SslSetting::Mode("prefer".to_string())),
            SslChoice::Require => Some(SslSetting::Mode("require".to_string())),
        }
    }

    fn from_setting(setting: &Option<SslSetting>) -> SslChoice {
        match setting {
            None => SslChoice::Off,
            Some(SslSetting::Bool(false)) => SslChoice::Off,
            Some(SslSetting::Bool(true)) => SslChoice::Prefer,
            Some(SslSetting::Mode(mode)) => match mode.to_ascii_lowercase().as_str() {
                "require" => SslChoice::Require,
                "prefer" => SslChoice::Prefer,
                _ => SslChoice::Off,
            },
        }
    }
}

pub struct ConnectionForm {
    app: WeakEntity<AppView>,
    backend: Arc<Backend>,
    base: Profile,
    driver: Driver,
    env: Environment,
    ssl: SslChoice,
    url_mode: bool,
    testing: bool,
    message: Option<(bool, SharedString)>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    url: Entity<InputState>,
}

fn text_input(
    value: &str,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<ConnectionForm>,
) -> Entity<InputState> {
    let value = value.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(value)
            .masked(masked)
    })
}

impl ConnectionForm {
    pub fn new(
        app: WeakEntity<AppView>,
        backend: Arc<Backend>,
        existing: Option<Profile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = existing.unwrap_or_else(|| {
            let mut profile = Profile::default();
            profile.config = ConnectionConfig {
                id: new_profile_id(),
                database: "postgres".to_string(),
                user: "postgres".to_string(),
                connection_timeout_millis: Some(5000),
                statement_timeout: Some(30000),
                ..ConnectionConfig::default()
            };
            profile
        });
        let config = base.config.clone();
        Self {
            app,
            backend,
            driver: config.driver,
            env: base.env,
            ssl: SslChoice::from_setting(&config.ssl),
            url_mode: false,
            testing: false,
            message: None,
            name: text_input(&config.name, false, window, cx),
            host: text_input(&config.host, false, window, cx),
            port: text_input(&config.port.to_string(), false, window, cx),
            database: text_input(&config.database, false, window, cx),
            user: text_input(&config.user, false, window, cx),
            password: text_input(&config.password, true, window, cx),
            url: text_input(&format_connection_url(&config, false), false, window, cx),
            base,
        }
    }

    fn read(&self, input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    /// Builds the profile from the field values, or parses the URL box.
    fn collect(&self, cx: &mut Context<Self>) -> Result<Profile, String> {
        let name = self.read(&self.name, cx);
        if name.is_empty() {
            return Err(i18n::t("connectionDialog.nameRequired"));
        }
        let mut profile = if self.url_mode {
            let url = self.read(&self.url, cx);
            let import =
                url_to_profile(&url, Some(&self.base)).map_err(|error| url_error_text(&error))?;
            import.profile
        } else {
            let mut profile = self.base.clone();
            let port_text = self.read(&self.port, cx);
            let port: u16 = if port_text.is_empty() {
                self.driver.default_port()
            } else {
                port_text
                    .parse()
                    .map_err(|_| i18n::t("connectionDialog.portInvalid"))?
            };
            profile.config.driver = self.driver;
            profile.config.host = self.read(&self.host, cx);
            profile.config.port = port;
            profile.config.database = self.read(&self.database, cx);
            profile.config.user = self.read(&self.user, cx);
            profile.config.password = self.password.read(cx).value().to_string();
            profile.config.ssl = self.ssl.setting();
            profile
        };
        profile.config.id = self.base.config.id.clone();
        profile.config.name = name;
        profile.env = self.env;
        Ok(profile)
    }

    fn set_driver(&mut self, driver: Driver, window: &mut Window, cx: &mut Context<Self>) {
        if driver == self.driver {
            return;
        }
        let previous_default = self.driver.default_port();
        self.driver = driver;
        let port_text = self.read(&self.port, cx);
        if port_text.is_empty() || port_text == previous_default.to_string() {
            let port = driver.default_port().to_string();
            self.port
                .update(cx, |input, cx| input.set_value(port, window, cx));
        }
        if driver == Driver::DuckDb {
            self.ssl = SslChoice::Off;
            self.database
                .update(cx, |input, cx| input.set_value(":memory:", window, cx));
        }
        self.message = None;
        cx.notify();
    }

    fn toggle_url_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.url_mode {
            match self.collect(cx) {
                Ok(profile) => {
                    self.load_profile(&profile, window, cx);
                    self.url_mode = false;
                    self.message = None;
                }
                Err(error) => self.message = Some((false, error.into())),
            }
        } else {
            let profile = self.base.clone();
            let mut draft = profile;
            draft.config.driver = self.driver;
            draft.config.ssl = self.ssl.setting();
            draft.config.host = self.read(&self.host, cx);
            draft.config.port = self
                .read(&self.port, cx)
                .parse()
                .unwrap_or(self.driver.default_port());
            draft.config.database = self.read(&self.database, cx);
            draft.config.user = self.read(&self.user, cx);
            draft.config.password = self.password.read(cx).value().to_string();
            let url = format_connection_url(&draft.config, false);
            self.url
                .update(cx, |input, cx| input.set_value(url, window, cx));
            self.url_mode = true;
            self.message = None;
        }
        cx.notify();
    }

    fn load_profile(&mut self, profile: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        let config = &profile.config;
        self.driver = config.driver;
        self.ssl = SslChoice::from_setting(&config.ssl);
        self.env = profile.env;
        self.base = profile.clone();
        let fields = [
            (&self.name, config.name.clone()),
            (&self.host, config.host.clone()),
            (&self.port, config.port.to_string()),
            (&self.database, config.database.clone()),
            (&self.user, config.user.clone()),
            (&self.password, config.password.clone()),
        ];
        for (input, value) in fields {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn test(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let profile = match self.collect(cx) {
            Ok(profile) => profile,
            Err(error) => {
                self.message = Some((false, error.into()));
                cx.notify();
                return;
            }
        };
        self.testing = true;
        self.message = None;
        cx.notify();
        let backend = self.backend.clone();
        let config = profile.config.clone();
        run_backend(
            cx,
            backend,
            move |_| async move { service::connection_test(config).await },
            move |this, reply, cx| {
                this.testing = false;
                this.message = Some(if reply["ok"].as_bool() == Some(true) {
                    let version = reply["serverVersion"].as_str().unwrap_or("").to_string();
                    (
                        true,
                        format!(
                            "{} · {version}",
                            i18n::t("connectionDialog.connectionSuccessful")
                        )
                        .into(),
                    )
                } else {
                    (false, AppView::reply_error(&reply).into())
                });
                cx.notify();
            },
        );
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.collect(cx) {
            Ok(profile) => {
                if let Some(app) = self.app.upgrade() {
                    app.update(cx, |app, cx| app.upsert_profile(profile, cx));
                }
                window.close_dialog(cx);
            }
            Err(error) => {
                self.message = Some((false, error.into()));
                cx.notify();
            }
        }
    }

    fn field_row(
        &self,
        label: String,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(Input::new(input).small())
    }

    fn choice_button(
        &self,
        id: usize,
        label: String,
        selected: bool,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        let button = Button::new(("choice", id)).small().label(label);
        let button = if selected {
            button.primary()
        } else {
            button.ghost()
        };
        button.on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }
}

fn url_error_text(error: &crate::domain::connection_url::UrlParseError) -> String {
    use crate::domain::connection_url::UrlErrorCode;
    match error.code {
        UrlErrorCode::Empty => i18n::t("connectionUrl.empty"),
        UrlErrorCode::Scheme => i18n::t("connectionUrl.scheme"),
        UrlErrorCode::Invalid => i18n::t("connectionUrl.invalid"),
    }
}

impl Render for ConnectionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode_row = h_flex()
            .gap_2()
            .child(self.choice_button(
                0,
                i18n::t("connectionDialog.formTab"),
                !self.url_mode,
                |this, window, cx| {
                    if this.url_mode {
                        this.toggle_url_mode(window, cx);
                    }
                },
                cx,
            ))
            .child(self.choice_button(
                1,
                i18n::t("connectionDialog.urlTab"),
                self.url_mode,
                |this, window, cx| {
                    if !this.url_mode {
                        this.toggle_url_mode(window, cx);
                    }
                },
                cx,
            ));

        let driver_row = h_flex()
            .gap_1()
            .flex_wrap()
            .children(DRIVERS.iter().enumerate().map(|(index, driver)| {
                let driver = *driver;
                self.choice_button(
                    10 + index,
                    driver_label(driver).to_string(),
                    self.driver == driver,
                    move |this, window, cx| {
                        this.set_driver(driver, window, cx);
                    },
                    cx,
                )
            }));

        let env_row =
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(Environment::ORDER.iter().enumerate().map(|(index, env)| {
                    let env = *env;
                    self.choice_button(
                        30 + index,
                        env.label(),
                        self.env == env,
                        move |this, _, cx| {
                            this.env = env;
                            cx.notify();
                        },
                        cx,
                    )
                }));

        let ssl_row = h_flex().gap_1().children(
            [
                (SslChoice::Off, i18n::t("connectionDialog.sslDisabled")),
                (SslChoice::Prefer, i18n::t("connectionDialog.sslPrefer")),
                (SslChoice::Require, i18n::t("connectionDialog.sslRequire")),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (choice, label))| {
                self.choice_button(
                    50 + index,
                    label,
                    self.ssl == choice,
                    move |this, _, cx| {
                        this.ssl = choice;
                        cx.notify();
                    },
                    cx,
                )
            }),
        );

        let body = if self.url_mode {
            let ignored: Vec<String> = url_to_profile(&self.read(&self.url, cx), Some(&self.base))
                .map(|import| import.warnings)
                .unwrap_or_default();
            v_flex()
                .gap_2()
                .child(self.field_row(i18n::t("connectionDialog.urlLabel"), &self.url, cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(i18n::t("connectionDialog.urlHint")),
                )
                .children(ignored.into_iter().map(|name| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(i18n::tv(
                            "connectionDialog.ignoredOption",
                            &[("name", name)],
                        ))
                }))
                .into_any_element()
        } else {
            v_flex()
                .gap_3()
                .child(driver_row)
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.field_row(i18n::t("connectionDialog.host"), &self.host, cx))
                        .child(div().w(px(120.)).child(self.field_row(
                            i18n::t("connectionDialog.port"),
                            &self.port,
                            cx,
                        ))),
                )
                .child(self.field_row(i18n::t("connectionDialog.database"), &self.database, cx))
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.field_row(i18n::t("connectionDialog.user"), &self.user, cx))
                        .child(self.field_row(
                            i18n::t("connectionDialog.password"),
                            &self.password,
                            cx,
                        )),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(i18n::t("connectionDialog.ssl")),
                        )
                        .child(ssl_row),
                )
                .into_any_element()
        };

        let message = self.message.as_ref().map(|(ok, text)| {
            div()
                .text_color(if *ok {
                    cx.theme().success
                } else {
                    cx.theme().danger
                })
                .child(text.clone())
                .into_any_element()
        });

        v_flex()
            .gap_3()
            .p_1()
            .child(mode_row)
            .child(self.field_row(i18n::t("connectionDialog.name"), &self.name, cx))
            .child(body)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(i18n::t("connectionDialog.environment")),
                    )
                    .child(env_row),
            )
            .children(message)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("connection-test")
                            .outline()
                            .label(i18n::t("connectionDialog.testConnection"))
                            .loading(self.testing)
                            .on_click(cx.listener(|this, _, window, cx| this.test(window, cx))),
                    )
                    .child(
                        Button::new("connection-save")
                            .primary()
                            .label(i18n::t("connectionDialog.save"))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

impl AppView {
    /// Opens the connection dialog for a new profile, or for `existing` to edit it.
    pub fn open_connection_dialog(
        &mut self,
        existing: Option<Profile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if existing.is_some() {
            i18n::t("connectionDialog.editTitle")
        } else {
            i18n::t("connectionDialog.newTitle")
        };
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| ConnectionForm::new(app, backend, existing, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(640.))
                .child(form.clone())
        });
    }
}
