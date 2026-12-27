//! Connection dialog: create or edit a profile, either field by field or from
//! a connection string, with a test button. Port of `ConnectionDialog.svelte`.

use crate::app::{AppView, run_backend};
use crate::core::engine::ssh_tunnel::KnownHosts;
use crate::core::engine::types::SshTunnelSettings;
use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
use crate::core::model::profile::{Environment, Profile, new_profile_id};
use crate::core::service::Backend;
use crate::core::sql::dialect::driver_label;
use crate::features::connections::connection_hint::hint;
use crate::features::connections::connection_url::{format_connection_url, url_to_profile};
use crate::features::connections::diagnose;
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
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
    VerifyCa,
    VerifyFull,
}

impl SslChoice {
    /// The `sslMode` value stored with the profile; empty when TLS is off.
    fn mode(self) -> &'static str {
        match self {
            SslChoice::Off => "",
            SslChoice::Prefer => "prefer",
            SslChoice::Require => "require",
            SslChoice::VerifyCa => "verify-ca",
            SslChoice::VerifyFull => "verify-full",
        }
    }

    fn from_mode(mode: &str) -> SslChoice {
        match mode.to_ascii_lowercase().as_str() {
            "prefer" => SslChoice::Prefer,
            "require" => SslChoice::Require,
            "verify-ca" => SslChoice::VerifyCa,
            "verify-full" => SslChoice::VerifyFull,
            _ => SslChoice::Off,
        }
    }

    /// Writes both TLS fields, so a stale `sslMode` cannot turn TLS back on.
    fn apply(self, config: &mut ConnectionConfig) {
        config.ssl = (self != SslChoice::Off).then(|| SslSetting::Mode(self.mode().to_string()));
        config.ssl_mode = self.mode().to_string();
    }

    fn from_config(config: &ConnectionConfig) -> SslChoice {
        match SslChoice::from_mode(&config.ssl_mode) {
            SslChoice::Off => match &config.ssl {
                None => SslChoice::Off,
                Some(SslSetting::Bool(enabled)) if *enabled => SslChoice::Prefer,
                Some(SslSetting::Bool(_)) => SslChoice::Off,
                Some(SslSetting::Mode(mode)) => SslChoice::from_mode(mode),
            },
            choice => choice,
        }
    }
}

pub struct ConnectionForm {
    app: WeakEntity<AppView>,
    backend: Arc<Backend>,
    base: Profile,
    driver: Driver,
    env: Environment,
    /// Unset follows the environment.
    read_only: Option<bool>,
    ssl: SslChoice,
    url_mode: bool,
    ssh_enabled: bool,
    ssh_key_auth: bool,
    testing: bool,
    message: Option<(bool, SharedString)>,
    /// A profile not saved yet: it is tried before it is kept.
    is_new: bool,
    /// The last try to connect a new profile failed.
    failed: bool,
    /// Whether TLS, SSH and the environment are on show.
    advanced: bool,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    url: Entity<InputState>,
    ssh_host: Entity<InputState>,
    ssh_port: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_password: Entity<InputState>,
    ssh_key_path: Entity<InputState>,
    ssh_passphrase: Entity<InputState>,
    ca_cert: Entity<InputState>,
    client_cert: Entity<InputState>,
    client_key: Entity<InputState>,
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
        let is_new = existing.is_none();
        let base = existing.unwrap_or_else(|| {
            let mut profile = Profile::default();
            let (user, database) = defaults(Driver::Postgres);
            profile.config = ConnectionConfig {
                id: new_profile_id(),
                database: database.to_string(),
                user: user.to_string(),
                connection_timeout_millis: Some(5000),
                statement_timeout: Some(30000),
                ..ConnectionConfig::default()
            };
            profile
        });
        let config = base.config.clone();
        // What was set away from the usual is not hidden.
        let advanced = SslChoice::from_config(&config) != SslChoice::Off
            || config.ssh_enabled
            || base.env != Environment::default()
            || base.read_only.is_some();
        Self {
            app,
            backend,
            driver: config.driver,
            env: base.env,
            read_only: base.read_only,
            ssl: SslChoice::from_config(&config),
            url_mode: false,
            ssh_enabled: config.ssh_enabled,
            ssh_key_auth: uses_key(&config),
            testing: false,
            message: None,
            is_new,
            failed: false,
            advanced,
            name: text_input(&config.name, false, window, cx),
            host: text_input(&config.host, false, window, cx),
            port: text_input(&config.port.to_string(), false, window, cx),
            database: text_input(&config.database, false, window, cx),
            user: text_input(&config.user, false, window, cx),
            password: text_input(&config.password, true, window, cx),
            url: text_input(&format_connection_url(&config, false), false, window, cx),
            ssh_host: text_input(&config.ssh_host, false, window, cx),
            ssh_port: text_input(&config.ssh_port.to_string(), false, window, cx),
            ssh_user: text_input(&config.ssh_user, false, window, cx),
            ssh_password: text_input(&config.ssh_password, true, window, cx),
            ssh_key_path: text_input(&config.ssh_private_key_path, false, window, cx),
            ssh_passphrase: text_input(&config.ssh_passphrase, true, window, cx),
            ca_cert: text_input(&config.ca_cert_path, false, window, cx),
            client_cert: text_input(&config.client_cert_path, false, window, cx),
            client_key: text_input(&config.client_key_path, false, window, cx),
            base,
        }
    }

    /// Opens on `driver`, or on an empty box to paste a connection URL into.
    fn start_as(
        &mut self,
        driver: Driver,
        url_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_driver(driver, window, cx);
        if url_mode {
            self.url
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.url_mode = true;
        }
    }

    /// Asks for the DuckDB file to open, or with `new`, where to make one.
    fn pick_file(&mut self, new: bool, window: &mut Window, cx: &mut Context<Self>) {
        let existing = (!new).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        let created = new.then(|| {
            let folder = dirs::document_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default();
            cx.prompt_for_new_path(&folder, Some("data.duckdb"))
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = match (existing, created) {
                (Some(picked), _) => match picked.await {
                    Ok(Ok(Some(paths))) => paths.into_iter().next(),
                    _ => None,
                },
                (_, Some(picked)) => picked.await.ok().and_then(Result::ok).flatten(),
                _ => None,
            };
            let Some(path) = path else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.database.update(cx, |input, cx| {
                    input.set_value(path.display().to_string(), window, cx)
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn read(&self, input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    /// The key saved for the SSH server typed in, and the way to forget it
    /// after the server's key was really changed.
    fn saved_host_key(&self, cx: &mut Context<Self>) -> Option<Div> {
        let host = self.read(&self.ssh_host, cx);
        let port = self.read(&self.ssh_port, cx).parse().unwrap_or(22);
        let fingerprint = KnownHosts::standard().saved(&host, port)?;
        Some(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(i18n::tv(
                            "connectionDialog.sshHostKey",
                            &[("key", fingerprint)],
                        )),
                )
                .child(
                    Button::new("ssh-forget-key")
                        .ghost()
                        .small()
                        .label(i18n::t("connectionDialog.sshForgetKey"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if let Err(error) = KnownHosts::standard().forget(&host, port) {
                                eprintln!("{error}");
                            }
                            cx.notify();
                        })),
                ),
        )
    }

    /// Builds the profile from the field values, or parses the URL box.
    fn collect(&self, cx: &mut Context<Self>) -> Result<Profile, String> {
        let name = self.read(&self.name, cx);
        let mut profile = if self.url_mode {
            let url = self.read(&self.url, cx);
            let import =
                url_to_profile(&url, Some(&self.base)).map_err(|error| url_error_text(&error))?;
            let mut profile = import.profile;
            // The URL decides whether TLS is on; keep a stricter stored mode only while it is.
            if !profile
                .config
                .ssl
                .as_ref()
                .is_some_and(SslSetting::is_enabled)
            {
                profile.config.ssl_mode.clear();
            }
            profile
        } else {
            let port_text = self.read(&self.port, cx);
            let port: u16 = if port_text.is_empty() {
                self.driver.default_port()
            } else {
                port_text
                    .parse()
                    .map_err(|_| i18n::t("connectionDialog.portInvalid"))?
            };
            self.form_profile(port, cx)
        };
        profile.config.id = self.base.config.id.clone();
        profile.config.name = if name.is_empty() {
            default_name(&profile.config)
        } else {
            name
        };
        profile.env = self.env;
        profile.read_only = self.read_only;
        Ok(profile)
    }

    fn form_profile(&self, port: u16, cx: &App) -> Profile {
        let secret = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let mut profile = self.base.clone();
        let config = &mut profile.config;
        config.driver = self.driver;
        config.host = self.read(&self.host, cx);
        config.port = port;
        config.database = self.read(&self.database, cx);
        config.user = self.read(&self.user, cx);
        config.password = secret(&self.password);
        self.ssl.apply(config);
        config.ssh_enabled = self.ssh_enabled && self.driver != Driver::DuckDb;
        config.ssh_host = self.read(&self.ssh_host, cx);
        config.ssh_port = self.read(&self.ssh_port, cx).parse().unwrap_or(22);
        config.ssh_user = self.read(&self.ssh_user, cx);
        config.ssh_auth_method = if self.ssh_key_auth { "key" } else { "password" }.to_string();
        config.ssh_password = secret(&self.ssh_password);
        config.ssh_private_key_path = self.read(&self.ssh_key_path, cx);
        config.ssh_passphrase = secret(&self.ssh_passphrase);
        config.ca_cert_path = self.read(&self.ca_cert, cx);
        config.client_cert_path = self.read(&self.client_cert, cx);
        config.client_key_path = self.read(&self.client_key, cx);
        // A file has no server: what the hidden fields hold is not kept.
        if self.driver == Driver::DuckDb {
            config.host.clear();
            config.port = 0;
            config.user.clear();
            config.password.clear();
            if config.database.is_empty() {
                config.database = ":memory:".to_string();
            }
        }
        profile
    }

    fn set_driver(&mut self, driver: Driver, window: &mut Window, cx: &mut Context<Self>) {
        if driver == self.driver {
            return;
        }
        let previous = self.driver;
        let previous_default = previous.default_port();
        self.driver = driver;
        let port_text = self.read(&self.port, cx);
        if port_text.is_empty() || port_text == previous_default.to_string() {
            let port = driver.default_port().to_string();
            self.port
                .update(cx, |input, cx| input.set_value(port, window, cx));
        }
        if driver == Driver::DuckDb {
            self.ssl = SslChoice::Off;
        }
        // Replace what the other driver filled in, not what was typed.
        let (old_user, old_database) = defaults(previous);
        let (user, database) = defaults(driver);
        for (input, old, new) in [
            (&self.user, old_user, user),
            (&self.database, old_database, database),
        ] {
            let text = self.read(input, cx);
            if text == old || (previous == Driver::DuckDb && text == ":memory:") {
                input.update(cx, |input, cx| input.set_value(new, window, cx));
            }
        }
        if driver != Driver::DuckDb && self.read(&self.host, cx).is_empty() {
            self.host
                .update(cx, |input, cx| input.set_value("localhost", window, cx));
        }
        self.failed = false;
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
            let port = self
                .read(&self.port, cx)
                .parse()
                .unwrap_or(self.driver.default_port());
            let draft = self.form_profile(port, cx);
            // The URL has no room for SSH or certificate fields: keep them in the base.
            self.base = draft.clone();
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
        self.ssl = SslChoice::from_config(config);
        self.ssh_enabled = config.ssh_enabled;
        self.ssh_key_auth = uses_key(config);
        self.env = profile.env;
        self.read_only = profile.read_only;
        self.base = profile.clone();
        let fields = [
            (&self.name, config.name.clone()),
            (&self.host, config.host.clone()),
            (&self.port, config.port.to_string()),
            (&self.database, config.database.clone()),
            (&self.user, config.user.clone()),
            (&self.password, config.password.clone()),
            (&self.ssh_host, config.ssh_host.clone()),
            (&self.ssh_port, config.ssh_port.to_string()),
            (&self.ssh_user, config.ssh_user.clone()),
            (&self.ssh_password, config.ssh_password.clone()),
            (&self.ssh_key_path, config.ssh_private_key_path.clone()),
            (&self.ssh_passphrase, config.ssh_passphrase.clone()),
            (&self.ca_cert, config.ca_cert_path.clone()),
            (&self.client_cert, config.client_cert_path.clone()),
            (&self.client_key, config.client_key_path.clone()),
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
            move |_| async move { diagnose::connection_test(config).await },
            move |this, reply, cx| {
                this.testing = false;
                this.message = Some(test_report(&reply));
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

    /// Tries a new profile and keeps it only once it answers, so that what is
    /// wrong is said where it can be put right.
    fn connect_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let dialog = window.window_handle();
        let config = profile.config.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |_| async move { diagnose::connection_test(config).await },
            move |this, reply, cx| {
                this.testing = false;
                if reply["ok"].as_bool() != Some(true) {
                    this.failed = true;
                    this.message = Some(test_report(&reply));
                    cx.notify();
                    return;
                }
                if let Some(app) = this.app.upgrade() {
                    let id = profile.config.id.clone();
                    app.update(cx, |app, cx| {
                        app.upsert_profile(profile, cx);
                        app.connect(id, cx);
                    });
                }
                let _ = dialog.update(cx, |_, window, cx| window.close_dialog(cx));
            },
        );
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

fn uses_key(config: &ConnectionConfig) -> bool {
    SshTunnelSettings::from_config(config).uses_private_key()
}

fn url_error_text(error: &crate::features::connections::connection_url::UrlParseError) -> String {
    use crate::features::connections::connection_url::UrlErrorCode;
    match error.code {
        UrlErrorCode::Empty => i18n::t("connectionUrl.empty"),
        UrlErrorCode::Scheme => i18n::t("connectionUrl.scheme"),
        UrlErrorCode::Invalid => i18n::t("connectionUrl.invalid"),
    }
}

/// Each step of a connection test on its own line, then the outcome.
fn test_report(reply: &Value) -> (bool, SharedString) {
    let ok = reply["ok"].as_bool() == Some(true);
    let mut lines: Vec<String> = reply["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|step| {
            let mark = if step["error"].is_null() {
                "✓"
            } else {
                "✗"
            };
            let name = step["name"].as_str().unwrap_or("");
            let name = i18n::t(&format!("diagnose.{name}"));
            format!("{mark} {name} · {} ms", step["ms"].as_u64().unwrap_or(0))
        })
        .collect();
    if ok {
        let version = reply["serverVersion"].as_str().unwrap_or("");
        // Without the build notes some servers append.
        let version = version.split(" (").next().unwrap_or("");
        let done = i18n::t("connectionDialog.connectionSuccessful");
        lines.push(format!("{done} · {version}"));
    } else {
        lines.push(AppView::reply_error(reply));
        if let Some(cause) = hint(reply["error"].as_str().unwrap_or("")) {
            lines.push(i18n::t(&format!("diagnose.hint.{cause}")));
        }
    }
    (ok, lines.join("\n").into())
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

        let read_only = self.read_only.unwrap_or(self.env == Environment::Prod);
        let read_only_row = Checkbox::new("connection-read-only")
            .label(i18n::t("connectionDialog.readOnly"))
            .checked(read_only)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.read_only = Some(*checked);
                cx.notify();
            }));

        let ssl_row = h_flex().gap_1().children(
            [
                (SslChoice::Off, i18n::t("connectionDialog.sslDisabled")),
                (SslChoice::Prefer, i18n::t("connectionDialog.sslPrefer")),
                (SslChoice::Require, i18n::t("connectionDialog.sslRequire")),
                (SslChoice::VerifyCa, i18n::t("connectionDialog.sslVerifyCa")),
                (
                    SslChoice::VerifyFull,
                    i18n::t("connectionDialog.sslVerifyFull"),
                ),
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

        let certificates = (self.ssl != SslChoice::Off).then(|| {
            v_flex()
                .gap_2()
                .child(self.field_row(i18n::t("connectionDialog.caCert"), &self.ca_cert, cx))
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.field_row(
                            i18n::t("connectionDialog.clientCert"),
                            &self.client_cert,
                            cx,
                        ))
                        .child(self.field_row(
                            i18n::t("connectionDialog.clientKey"),
                            &self.client_key,
                            cx,
                        )),
                )
        });

        let ssh_toggle = self.choice_button(
            70,
            i18n::t("connectionDialog.sshTunnel"),
            self.ssh_enabled,
            |this, _, cx| {
                this.ssh_enabled = !this.ssh_enabled;
                cx.notify();
            },
            cx,
        );
        let ssh_fields = self.ssh_enabled.then(|| {
            let auth_row = h_flex().gap_1().children(
                [
                    (false, "connectionDialog.password"),
                    (true, "connectionDialog.sshKey"),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (key_auth, label))| {
                    self.choice_button(
                        71 + index,
                        i18n::t(label),
                        self.ssh_key_auth == key_auth,
                        move |this, _, cx| {
                            this.ssh_key_auth = key_auth;
                            cx.notify();
                        },
                        cx,
                    )
                }),
            );
            let secrets = if self.ssh_key_auth {
                h_flex()
                    .gap_2()
                    .child(self.field_row(
                        i18n::t("connectionDialog.sshKeyPath"),
                        &self.ssh_key_path,
                        cx,
                    ))
                    .child(self.field_row(
                        i18n::t("connectionDialog.sshPassphrase"),
                        &self.ssh_passphrase,
                        cx,
                    ))
            } else {
                h_flex().child(self.field_row(
                    i18n::t("connectionDialog.password"),
                    &self.ssh_password,
                    cx,
                ))
            };
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.field_row(i18n::t("connectionDialog.host"), &self.ssh_host, cx))
                        .child(div().w(px(120.)).child(self.field_row(
                            i18n::t("connectionDialog.port"),
                            &self.ssh_port,
                            cx,
                        ))),
                )
                .child(self.field_row(i18n::t("connectionDialog.user"), &self.ssh_user, cx))
                .child(auth_row)
                .child(secrets)
                .children(self.saved_host_key(cx))
        });

        let duck = self.driver == Driver::DuckDb;
        let optional = |key: &str| {
            format!(
                "{} ({})",
                i18n::t(key),
                i18n::t("connectionDialog.optional")
            )
        };
        let note = |text: String, cx: &mut Context<Self>| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };

        let body = if self.url_mode {
            let ignored: Vec<String> = url_to_profile(&self.read(&self.url, cx), Some(&self.base))
                .map(|import| import.warnings)
                .unwrap_or_default();
            v_flex()
                .gap_2()
                .child(self.field_row(i18n::t("connectionDialog.urlLabel"), &self.url, cx))
                .child(note(i18n::t("connectionDialog.urlHint"), cx))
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
        } else if duck {
            v_flex()
                .gap_3()
                .child(driver_row)
                .child(
                    h_flex()
                        .gap_2()
                        .items_end()
                        .child(self.field_row(i18n::t("connectionDialog.file"), &self.database, cx))
                        .child(
                            Button::new("duckdb-open")
                                .outline()
                                .small()
                                .label(i18n::t("connectionDialog.openFile"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_file(false, window, cx)
                                })),
                        )
                        .child(
                            Button::new("duckdb-new")
                                .outline()
                                .small()
                                .label(i18n::t("connectionDialog.newFile"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_file(true, window, cx)
                                })),
                        ),
                )
                .child(note(i18n::t("connectionDialog.fileHint"), cx))
                .into_any_element()
        } else {
            // Redis numbers its databases; only PostgreSQL needs one named.
            let database = match self.driver {
                Driver::Postgres => i18n::t("connectionDialog.database"),
                Driver::Redis => optional("connectionDialog.databaseNumber"),
                _ => optional("connectionDialog.database"),
            };
            let (user, password) = match self.driver {
                Driver::MongoDb | Driver::Redis => (
                    optional("connectionDialog.user"),
                    optional("connectionDialog.password"),
                ),
                _ => (
                    i18n::t("connectionDialog.user"),
                    i18n::t("connectionDialog.password"),
                ),
            };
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
                .child(
                    h_flex()
                        .gap_2()
                        .child(self.field_row(user, &self.user, cx))
                        .child(self.field_row(password, &self.password, cx)),
                )
                .child(self.field_row(database, &self.database, cx))
                .into_any_element()
        };

        let advanced_toggle = h_flex().child(
            Button::new("connection-advanced")
                .ghost()
                .small()
                .icon(ui::icon(if self.advanced {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                }))
                .label(i18n::t("connectionDialog.advanced"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.advanced = !this.advanced;
                    cx.notify();
                })),
        );
        let advanced = self.advanced.then(|| {
            // A URL says for itself how it connects, and a file needs no TLS.
            let server = (!self.url_mode && !duck).then(|| {
                v_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(note(i18n::t("connectionDialog.ssl"), cx))
                            .child(ssl_row),
                    )
                    .children(certificates)
                    .child(h_flex().child(ssh_toggle))
                    .children(ssh_fields)
            });
            v_flex().gap_3().children(server).child(
                v_flex()
                    .gap_1()
                    .child(note(i18n::t("connectionDialog.environment"), cx))
                    .child(env_row)
                    .child(h_flex().child(read_only_row)),
            )
        });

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

        let test = Button::new("connection-test")
            .outline()
            .label(i18n::t("connectionDialog.testConnection"))
            .loading(self.testing && !self.is_new)
            .on_click(cx.listener(|this, _, window, cx| this.test(window, cx)));
        let buttons = h_flex().gap_2().justify_end();
        let buttons = if self.is_new {
            buttons
                .children(self.failed.then(|| {
                    Button::new("connection-save-anyway")
                        .ghost()
                        .label(i18n::t("connectionDialog.saveAnyway"))
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                }))
                .child(test)
                .child(
                    Button::new("connection-connect")
                        .primary()
                        .label(i18n::t("connectionDialog.connect"))
                        .loading(self.testing)
                        .on_click(cx.listener(|this, _, window, cx| this.connect_new(window, cx))),
                )
        } else {
            buttons.child(test).child(
                Button::new("connection-save")
                    .primary()
                    .label(i18n::t("connectionDialog.save"))
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
        };

        v_flex()
            .gap_3()
            .p_1()
            .child(mode_row)
            .child(body)
            .child(self.field_row(optional("connectionDialog.name"), &self.name, cx))
            .child(advanced_toggle)
            .children(advanced)
            .children(message)
            .child(buttons)
    }
}

/// What a new connection of `driver` starts with: the user and the database.
fn defaults(driver: Driver) -> (&'static str, &'static str) {
    match driver {
        Driver::Postgres => ("postgres", "postgres"),
        Driver::MySql => ("root", ""),
        Driver::DuckDb | Driver::MongoDb | Driver::Redis => ("", ""),
    }
}

/// The name of a connection given none: its file, or its server.
fn default_name(config: &ConnectionConfig) -> String {
    let kind = driver_label(config.driver);
    let place = match config.driver {
        Driver::DuckDb => std::path::Path::new(&config.database)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .filter(|stem| stem != ":memory:")
            .unwrap_or_default(),
        _ => config.host.clone(),
    };
    if place.is_empty() {
        kind.to_string()
    } else {
        format!("{place} · {kind}")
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
        Self::show_connection_form(title, form, window, cx);
    }

    /// Opens the dialog for a new connection, already set to `driver`, or with
    /// `url_mode` to the box for a connection URL.
    pub fn open_new_connection(
        &mut self,
        driver: Driver,
        url_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        let form = cx.new(|cx| {
            let mut form = ConnectionForm::new(app, backend, None, window, cx);
            form.start_as(driver, url_mode, window, cx);
            form
        });
        let title = i18n::t("connectionDialog.newTitle");
        Self::show_connection_form(title, form, window, cx);
    }

    fn show_connection_form(
        title: String,
        form: Entity<ConnectionForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(640.))
                .child(form.clone())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionForm, SslChoice};
    use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
    use crate::core::model::profile::Profile;
    use crate::core::service::Backend;
    use crate::core::storage::store::Store;
    use gpui_kit::{AppContext as _, Context, TestAppContext, WeakEntity, WindowOptions};
    use std::sync::Arc;

    #[gpui_kit::test]
    async fn ssh_and_tls_settings_survive_editing_and_url_mode(cx: &mut TestAppContext) {
        let directory =
            std::env::temp_dir().join(format!("flashdb-form-test-{}", std::process::id()));
        let store = Store::open(directory.join("flashdb.json")).expect("test store");
        let existing = Profile {
            config: ConnectionConfig {
                id: "c1".to_string(),
                name: "behind bastion".to_string(),
                ssl: Some(SslSetting::Mode("verify-ca".to_string())),
                ssl_mode: "verify-ca".to_string(),
                ca_cert_path: "/certs/ca.pem".to_string(),
                ssh_enabled: true,
                ssh_host: "bastion".to_string(),
                ssh_port: 2222,
                ssh_user: "jump".to_string(),
                ssh_auth_method: "key".to_string(),
                ssh_private_key_path: "/keys/id".to_string(),
                ssh_passphrase: " keep spaces ".to_string(),
                ..ConnectionConfig::default()
            },
            ..Profile::default()
        };
        let expected = existing.config.clone();
        let backend = Arc::new(Backend::new(store));
        let opened = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    ConnectionForm::new(
                        WeakEntity::new_invalid(),
                        backend,
                        Some(existing),
                        window,
                        cx,
                    )
                })
            })
        });
        let (window, form) = opened.await.expect("open the test window");

        cx.update_window(window, |_, window, cx| {
            form.update(cx, |form, cx| {
                assert_eq!(form.collect(cx).expect("form").config, expected);

                form.toggle_url_mode(window, cx);
                let saved = form.collect(cx).expect("url").config;
                assert!(saved.ssh_enabled);
                assert_eq!(saved.ssh_passphrase, expected.ssh_passphrase);
                assert_eq!(saved.ca_cert_path, expected.ca_cert_path);

                form.toggle_url_mode(window, cx);
                form.ssl = SslChoice::Off;
                let off = form.collect(cx).expect("form").config;
                assert_eq!(off.ssl, None);
                assert_eq!(off.ssl_mode, "");
            });
        })
        .expect("the test window is open");
        let _ = std::fs::remove_dir_all(directory);
    }

    #[gpui_kit::test]
    async fn a_new_connection_fills_in_what_a_newcomer_would_not_know(cx: &mut TestAppContext) {
        let directory =
            std::env::temp_dir().join(format!("flashdb-new-form-test-{}", std::process::id()));
        let store = Store::open(directory.join("flashdb.json")).expect("test store");
        let backend = Arc::new(Backend::new(store));
        let opened = cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| {
                    ConnectionForm::new(WeakEntity::new_invalid(), backend, None, window, cx)
                })
            })
        });
        let (window, form) = opened.await.expect("open the test window");

        cx.update_window(window, |_, window, cx| {
            form.update(cx, |form, cx| {
                let config = |form: &mut ConnectionForm, cx: &mut Context<ConnectionForm>| {
                    form.collect(cx).expect("form").config
                };
                // No name is asked for.
                assert_eq!(config(form, cx).name, "localhost · PostgreSQL");

                // Another kind of database does not inherit `postgres`.
                form.set_driver(Driver::MySql, window, cx);
                let mysql = config(form, cx);
                assert_eq!((mysql.user.as_str(), mysql.database.as_str()), ("root", ""));

                // A file has no server, and no file means memory.
                form.set_driver(Driver::DuckDb, window, cx);
                let duck = config(form, cx);
                assert_eq!((duck.host.as_str(), duck.port), ("", 0));
                assert_eq!(
                    (duck.user.as_str(), duck.database.as_str()),
                    ("", ":memory:")
                );
                assert_eq!(duck.name, "DuckDB");

                // Back to a server, the address is there again. What was typed
                // stays.
                form.user
                    .update(cx, |input, cx| input.set_value("anna", window, cx));
                form.set_driver(Driver::Postgres, window, cx);
                let back = config(form, cx);
                assert_eq!((back.host.as_str(), back.port), ("localhost", 5432));
                assert_eq!(
                    (back.user.as_str(), back.database.as_str()),
                    ("anna", "postgres")
                );
            });
        })
        .expect("the test window is open");
        let _ = std::fs::remove_dir_all(directory);
    }
}
