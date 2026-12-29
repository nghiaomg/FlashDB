//! Connection dialog: create or edit a profile, either field by field or from
//! a connection string, with a test button. Port of `ConnectionDialog.svelte`.

use crate::app::{AppView, run_backend};
use crate::core::engine::ssh_tunnel::KnownHosts;
use crate::core::engine::types::SshTunnelSettings;
use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
use crate::core::model::profile::{Environment, Profile, new_profile_id};
use crate::core::service::Backend;
use crate::core::sql::dialect::driver_label;
use crate::features::connections::connection_fix::{FixSource, card};
use crate::features::connections::connection_hint::hint;
use crate::features::connections::connection_url::{format_connection_url, url_to_profile};
use crate::features::connections::diagnose;
use crate::i18n;
use crate::ui;
use crate::ui::logo::driver_card;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;

const DRIVERS: [Driver; 7] = [
    Driver::Postgres,
    Driver::MySql,
    Driver::DuckDb,
    Driver::Sqlite,
    Driver::ClickHouse,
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
    /// Sign in with the keys of the SSH agent, with no password or key file.
    ssh_agent: bool,
    testing: bool,
    message: Option<(bool, SharedString)>,
    /// The first click on "forget the saved key" was made; the next one forgets it.
    forget_armed: bool,
    /// A profile not saved yet: it is tried before it is kept.
    is_new: bool,
    /// The last try to connect a new profile failed.
    failed: bool,
    /// Whether TLS, SSH and the environment are on show.
    advanced: bool,
    /// A line about what the dialog did for the user.
    notice: Option<SharedString>,
    /// The fields were filled from the clipboard and can be emptied again.
    from_clipboard: bool,
    /// The host box as it was, to see what was pasted into it.
    host_text: String,
    _subscriptions: Vec<Subscription>,
    name: Entity<InputState>,
    notes: Entity<TextareaState>,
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
    /// The jump hosts before the bastion, as an OpenSSH ProxyJump list.
    ssh_jump: Entity<InputState>,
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
        let base = existing.unwrap_or_else(|| Profile {
            config: ConnectionConfig {
                id: new_profile_id(),
                connection_timeout_millis: Some(5000),
                statement_timeout: Some(30000),
                ..ConnectionConfig::default()
            },
            ..Profile::default()
        });
        let config = base.config.clone();
        // What was set away from the usual is not hidden.
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(i18n::t("connectionDialog.notesHint"))
                .default_value(base.notes.clone())
        });
        let advanced = SslChoice::from_config(&config) != SslChoice::Off
            || config.ssh_enabled
            || base.env != Environment::default()
            || base.read_only.is_some();
        let host = text_input(if is_new { "" } else { &config.host }, false, window, cx);
        let port = if is_new {
            String::new()
        } else {
            config.port.to_string()
        };
        let port = text_input(&port, false, window, cx);
        let url = if is_new {
            String::new()
        } else {
            format_connection_url(&config, false)
        };
        let url = text_input(&url, false, window, cx);
        url.update(cx, |input, cx| {
            input.set_placeholder("postgres://user:password@host:5432/database", window, cx)
        });
        let mut subscriptions = vec![cx.subscribe_in(&host, window, Self::on_host)];
        // The offer about a failed test lives in the window: redraw when it changes.
        if let Some(app) = app.upgrade() {
            subscriptions.push(cx.observe(&app, |_, _, cx| cx.notify()));
        }
        let mut form = Self {
            app,
            backend,
            driver: config.driver,
            env: base.env,
            read_only: base.read_only,
            ssl: SslChoice::from_config(&config),
            url_mode: false,
            ssh_enabled: config.ssh_enabled,
            ssh_key_auth: uses_key(&config),
            ssh_agent: config.ssh_auth_method == "agent",
            testing: false,
            message: None,
            forget_armed: false,
            is_new,
            failed: false,
            advanced,
            notice: None,
            from_clipboard: false,
            host_text: String::new(),
            _subscriptions: subscriptions,
            name: text_input(&config.name, false, window, cx),
            notes,
            host,
            port,
            database: text_input(&config.database, false, window, cx),
            user: text_input(&config.user, false, window, cx),
            password: text_input(&config.password, true, window, cx),
            url,
            ssh_host: text_input(&config.ssh_host, false, window, cx),
            ssh_port: text_input(&config.ssh_port.to_string(), false, window, cx),
            ssh_user: text_input(&config.ssh_user, false, window, cx),
            ssh_password: text_input(&config.ssh_password, true, window, cx),
            ssh_key_path: text_input(&config.ssh_private_key_path, false, window, cx),
            ssh_jump: text_input(&config.ssh_jump, false, window, cx),
            ssh_passphrase: text_input(&config.ssh_passphrase, true, window, cx),
            ca_cert: text_input(&config.ca_cert_path, false, window, cx),
            client_cert: text_input(&config.client_cert_path, false, window, cx),
            client_key: text_input(&config.client_key_path, false, window, cx),
            base,
        };
        form.show_defaults(window, cx);
        // Editing the SSH section disarms "Click again to forget".
        for input in [
            form.ssh_host.clone(),
            form.ssh_port.clone(),
            form.ssh_user.clone(),
            form.ssh_password.clone(),
            form.ssh_key_path.clone(),
            form.ssh_jump.clone(),
            form.ssh_passphrase.clone(),
        ] {
            let subscription = cx.subscribe_in(&input, window, Self::on_ssh_edit);
            form._subscriptions.push(subscription);
        }
        form
    }

    /// Any change to an SSH field starts the forget button over at its first click.
    fn on_ssh_edit(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) && self.forget_armed {
            self.forget_armed = false;
            cx.notify();
        }
    }

    /// Greys into the empty boxes what will be used when they are left so.
    fn show_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (user, database) = defaults(self.driver);
        let port = self.driver.default_port().to_string();
        for (input, text) in [
            (&self.host, "localhost".to_string()),
            (&self.port, port),
            (&self.user, user.to_string()),
            (&self.database, database.to_string()),
        ] {
            input.update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
    }

    /// A connection URL pasted into the host box fills in every field.
    fn on_host(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let value = input.read(cx).value().to_string();
        let added = inserted(&self.host_text, &value).to_string();
        self.host_text = value;
        // Typing comes a letter at a time and is left alone.
        if added.len() > 8 {
            self.fill_from_url(&added, window, cx);
        }
    }

    /// Fills the fields from `text` if it is a connection URL.
    fn fill_from_url(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = text.trim();
        if !text.contains("://") || text.contains(char::is_whitespace) {
            return false;
        }
        let Ok(import) = url_to_profile(text, Some(&self.base)) else {
            return false;
        };
        self.load_profile(&import.profile, window, cx);
        self.url_mode = false;
        self.advanced |= self.ssl != SslChoice::Off;
        self.failed = false;
        self.message = None;
        self.show_defaults(window, cx);
        cx.notify();
        true
    }

    /// Fills a new connection from a URL the user has copied. With `only`, a
    /// URL for another kind of database is left alone. Nothing connects until
    /// the user says so.
    fn fill_from_clipboard(
        &mut self,
        only: Option<Driver>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let other = only.is_some_and(|driver| {
            url_to_profile(text.trim(), None)
                .is_ok_and(|import| import.profile.config.driver != driver)
        });
        if !other && self.fill_from_url(&text, window, cx) {
            let host = self.read(&self.host, cx);
            self.notice =
                Some(i18n::tv("connectionDialog.fromClipboard", &[("host", host)]).into());
            self.from_clipboard = true;
        }
    }

    fn start_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let driver = self.driver;
        let mut base = self.base.clone();
        base.config = ConnectionConfig {
            id: self.base.config.id.clone(),
            driver,
            port: driver.default_port(),
            connection_timeout_millis: Some(5000),
            statement_timeout: Some(30000),
            ..ConnectionConfig::default()
        };
        self.load_profile(&base, window, cx);
        for input in [&self.host, &self.port] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.host_text.clear();
        self.notice = None;
        self.from_clipboard = false;
        self.focus_first(window, cx);
        cx.notify();
    }

    /// Puts the cursor where the one thing still missing is likely to go.
    fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = if self.url_mode {
            &self.url
        } else if self.driver.is_file() {
            &self.database
        } else {
            &self.password
        };
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// What Enter does.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.testing {
            return;
        }
        if self.is_new {
            self.connect_new(false, window, cx);
        } else {
            self.save(window, cx);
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
        self.url_mode = url_mode;
    }

    /// Asks for the DuckDB file to open, or with `new`, where to make one.
    /// With `then_connect`, picking it is all there is to do.
    fn pick_file(
        &mut self,
        new: bool,
        then_connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = (!new).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            })
        });
        let default_name = if self.driver == Driver::Sqlite {
            "data.db"
        } else {
            "data.duckdb"
        };
        let created = new.then(|| {
            let folder = dirs::document_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default();
            cx.prompt_for_new_path(&folder, Some(default_name))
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
                if then_connect {
                    this.connect_new(false, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fills the SSH fields from the `~/.ssh/config` entry the host box names.
    fn fill_from_ssh_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let alias = self.read(&self.ssh_host, cx);
        let text = dirs::home_dir()
            .map(|home| home.join(".ssh").join("config"))
            .and_then(|path| std::fs::read_to_string(path).ok());
        let Some(text) = text else {
            self.notice = Some(i18n::t("connectionDialog.sshConfigMissing").into());
            cx.notify();
            return;
        };
        let resolved = crate::core::engine::ssh_config::resolve(&text, &alias);
        if alias.is_empty() || resolved == Default::default() {
            self.notice =
                Some(i18n::tv("connectionDialog.sshConfigNoEntry", &[("alias", alias)]).into());
            cx.notify();
            return;
        }
        self.ssh_enabled = true;
        if let Some(host) = resolved.host_name {
            self.ssh_host
                .update(cx, |input, cx| input.set_value(host, window, cx));
        }
        if let Some(user) = resolved.user {
            self.ssh_user
                .update(cx, |input, cx| input.set_value(user, window, cx));
        }
        if let Some(port) = resolved.port {
            self.ssh_port.update(cx, |input, cx| {
                input.set_value(port.to_string(), window, cx)
            });
        }
        if let Some(jump) = resolved.proxy_jump {
            self.ssh_jump
                .update(cx, |input, cx| input.set_value(jump, window, cx));
        }
        if let Some(identity) = resolved.identity_files.first() {
            let path = expand_home(identity);
            self.ssh_key_path
                .update(cx, |input, cx| input.set_value(path, window, cx));
            self.ssh_agent = false;
            self.ssh_key_auth = true;
        }
        self.notice =
            Some(i18n::tv("connectionDialog.sshConfigFilled", &[("alias", alias)]).into());
        cx.notify();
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
                .child({
                    // Forgetting a key makes the next connection trust the server's new key,
                    // so the first click only asks for the second.
                    let button = Button::new("ssh-forget-key").small();
                    let button = if self.forget_armed {
                        button
                            .danger()
                            .label(i18n::t("connectionDialog.sshForgetConfirm"))
                    } else {
                        button
                            .ghost()
                            .label(i18n::t("connectionDialog.sshForgetKey"))
                    };
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        if !this.forget_armed {
                            this.forget_armed = true;
                            cx.notify();
                            return;
                        }
                        this.forget_armed = false;
                        this.message = match KnownHosts::standard().forget(&host, port) {
                            Ok(()) => None,
                            Err(error) => Some((false, error.to_string().into())),
                        };
                        cx.notify();
                    }))
                }),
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
        profile.notes = self.notes.read(cx).value().to_string();
        config.host = self.read(&self.host, cx);
        config.port = port;
        config.database = self.read(&self.database, cx);
        config.user = self.read(&self.user, cx);
        config.password = secret(&self.password);
        self.ssl.apply(config);
        config.ssh_enabled = self.ssh_enabled && !self.driver.is_file();
        config.ssh_host = self.read(&self.ssh_host, cx);
        config.ssh_port = self.read(&self.ssh_port, cx).parse().unwrap_or(22);
        config.ssh_user = self.read(&self.ssh_user, cx);
        config.ssh_auth_method = if self.ssh_agent {
            "agent"
        } else if self.ssh_key_auth {
            "key"
        } else {
            "password"
        }
        .to_string();
        config.ssh_jump = self.read(&self.ssh_jump, cx);
        config.ssh_password = secret(&self.ssh_password);
        config.ssh_private_key_path = self.read(&self.ssh_key_path, cx);
        config.ssh_passphrase = secret(&self.ssh_passphrase);
        config.ca_cert_path = self.read(&self.ca_cert, cx);
        config.client_cert_path = self.read(&self.client_cert, cx);
        config.client_key_path = self.read(&self.client_key, cx);
        if config.host.is_empty() {
            config.host = "localhost".to_string();
        }
        if self.is_new {
            let (user, database) = defaults(self.driver);
            if config.user.is_empty() {
                config.user = user.to_string();
            }
            if config.database.is_empty() {
                config.database = database.to_string();
            }
        }
        // A file has no server: what the hidden fields hold is not kept.
        if self.driver.is_file() {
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
        if driver.is_file() {
            self.ssl = SslChoice::Off;
        }
        // What the other driver had filled in gives way to this one's default,
        // which the empty box stands for.
        let (user, database) = defaults(previous);
        for (input, default) in [(&self.user, user), (&self.database, database)] {
            let text = self.read(input, cx);
            if (!default.is_empty() && text == default)
                || (previous.is_file() && text == ":memory:")
            {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        self.show_defaults(window, cx);
        self.failed = false;
        self.message = None;
        self.notice = None;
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
            // A form nothing was typed into leaves the box empty, to paste into.
            let untouched = self.is_new
                && self.read(&self.host, cx).is_empty()
                && self.read(&self.password, cx).is_empty();
            let url = if untouched {
                String::new()
            } else {
                format_connection_url(&draft.config, false)
            };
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
        self.ssh_agent = config.ssh_auth_method == "agent";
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
            (&self.ssh_jump, config.ssh_jump.clone()),
            (&self.ssh_passphrase, config.ssh_passphrase.clone()),
            (&self.ca_cert, config.ca_cert_path.clone()),
            (&self.client_cert, config.client_cert_path.clone()),
            (&self.client_key, config.client_key_path.clone()),
        ];
        for (input, value) in fields {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    /// Shows what a test said. A failure is also offered to the assistant.
    fn show_report(&mut self, reply: &Value, config: &ConnectionConfig, cx: &mut Context<Self>) {
        let (ok, text) = test_report(reply);
        self.message = Some((ok, text.clone()));
        if let Some(app) = self.app.upgrade() {
            let config = config.clone();
            app.update(cx, |app, cx| {
                if ok {
                    app.drop_connection_fix(FixSource::Form);
                } else {
                    app.offer_connection_fix(FixSource::Form, &config, text.to_string(), cx);
                }
            });
        }
    }

    /// Sends the failed test to the assistant.
    fn ask_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| app.ask_connection_fix(window, cx));
        }
    }

    /// Takes the offer away.
    fn close_fix(&mut self, cx: &mut Context<Self>) {
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| app.dismiss_connection_fix(cx));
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
        let shown = config.clone();
        run_backend(
            cx,
            backend,
            move |_| async move { diagnose::connection_test(config).await },
            move |this, reply, cx| {
                this.testing = false;
                this.show_report(&reply, &shown, cx);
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
    /// With `quick`, nothing has been typed yet, so a server asking for a
    /// password is no error.
    fn connect_new(&mut self, quick: bool, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.read(&self.host, cx);
        if typed.contains("://") {
            self.fill_from_url(&typed, window, cx);
        }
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
        self.notice = None;
        self.from_clipboard = false;
        cx.notify();
        let dialog = window.window_handle();
        let config = profile.config.clone();
        let shown = config.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |_| async move { diagnose::connection_test(config).await },
            move |this, reply, cx| {
                this.testing = false;
                if reply["ok"].as_bool() != Some(true) {
                    this.failed = true;
                    if quick && hint(reply["error"].as_str().unwrap_or("")) == Some("auth") {
                        this.notice = Some(i18n::t("connectionDialog.needsPassword").into());
                    } else {
                        this.show_report(&reply, &shown, cx);
                    }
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
        let cards = DRIVERS.iter().enumerate().map(|(index, driver)| {
            let driver = *driver;
            driver_card(
                ("driver", index),
                driver,
                driver_label(driver).to_string(),
                self.driver == driver,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_driver(driver, window, cx);
                this.focus_first(window, cx);
            }))
        });
        let driver_row = h_flex().gap_2().children(cards.collect::<Vec<_>>());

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
                this.forget_armed = false;
                cx.notify();
            },
            cx,
        );
        let ssh_fields = self.ssh_enabled.then(|| {
            let auth_row = h_flex().gap_1().children(
                [
                    (false, false, "connectionDialog.password"),
                    (true, false, "connectionDialog.sshKey"),
                    (false, true, "connectionDialog.sshAgent"),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (key_auth, agent, label))| {
                    self.choice_button(
                        71 + index,
                        i18n::t(label),
                        self.ssh_agent == agent && self.ssh_key_auth == key_auth,
                        move |this, _, cx| {
                            this.ssh_key_auth = key_auth;
                            this.ssh_agent = agent;
                            this.forget_armed = false;
                            cx.notify();
                        },
                        cx,
                    )
                }),
            );
            let secrets = if self.ssh_agent {
                h_flex()
            } else if self.ssh_key_auth {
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
                .child(
                    h_flex().child(
                        Button::new("ssh-from-config")
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Folder))
                            .label(i18n::t("connectionDialog.sshFromConfig"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.fill_from_ssh_config(window, cx)
                            })),
                    ),
                )
                .child(self.field_row(i18n::t("connectionDialog.sshJump"), &self.ssh_jump, cx))
                .child(auth_row)
                .child(secrets)
                .children(self.saved_host_key(cx))
        });

        let duck = self.driver.is_file();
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
                                    this.pick_file(false, false, window, cx)
                                })),
                        )
                        .child(
                            Button::new("duckdb-new")
                                .outline()
                                .small()
                                .label(i18n::t("connectionDialog.newFile"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_file(true, false, window, cx)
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
                .children(
                    self.is_new
                        .then(|| note(i18n::t("connectionDialog.emptyMeans"), cx)),
                )
                .into_any_element()
        };

        let switch_mode = Button::new("connection-mode")
            .ghost()
            .small()
            .icon(ui::icon(IconName::Link))
            .label(i18n::t(if self.url_mode {
                "connectionDialog.useForm"
            } else {
                "connectionDialog.useUrl"
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_url_mode(window, cx);
                this.focus_first(window, cx);
            }));
        let advanced_toggle = h_flex()
            .justify_between()
            .child(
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
            )
            .child(switch_mode);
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
            // A new connection is named after its server unless told otherwise.
            let name = self
                .is_new
                .then(|| self.field_row(optional("connectionDialog.name"), &self.name, cx));
            v_flex()
                .gap_3()
                .children(name)
                .children(server)
                .child(
                    v_flex()
                        .gap_1()
                        .child(note(i18n::t("connectionDialog.environment"), cx))
                        .child(env_row)
                        .child(h_flex().child(read_only_row)),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(note(i18n::t("connectionDialog.notes"), cx))
                        .child(Textarea::new(&self.notes)),
                )
        });

        let fix = self
            .app
            .upgrade()
            .and_then(|app| app.read(cx).connection_fix_view(FixSource::Form))
            .map(|view| {
                card(
                    &view,
                    1,
                    false,
                    cx,
                    |form: &mut Self, window, cx| form.ask_fix(window, cx),
                    |form: &mut Self, _, cx| form.close_fix(cx),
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
            .loading(self.testing)
            .on_click(cx.listener(|this, _, window, cx| this.test(window, cx)));
        let buttons = h_flex().gap_2().justify_end();
        // Connecting a new one tests it, so it needs no button of its own.
        let buttons = if self.is_new {
            buttons
                .children(self.failed.then(|| {
                    Button::new("connection-save-anyway")
                        .ghost()
                        .label(i18n::t("connectionDialog.saveAnyway"))
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                }))
                .child(
                    Button::new("connection-connect")
                        .primary()
                        .label(i18n::t("connectionDialog.connect"))
                        .loading(self.testing)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.connect_new(false, window, cx)),
                        ),
                )
        } else {
            buttons.child(test).child(
                Button::new("connection-save")
                    .primary()
                    .label(i18n::t("connectionDialog.save"))
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
        };

        let notice = self.notice.clone().map(|text| {
            let clear = self.from_clipboard.then(|| {
                Button::new("connection-start-empty")
                    .ghost()
                    .xsmall()
                    .label(i18n::t("connectionDialog.startEmpty"))
                    .on_click(cx.listener(|this, _, window, cx| this.start_empty(window, cx)))
            });
            h_flex()
                .gap_2()
                .px_3()
                .py_2()
                .items_center()
                .rounded_md()
                .bg(cx.theme().secondary)
                .child(div().flex_1().min_w_0().child(text))
                .children(clear)
        });

        v_flex()
            .gap_3()
            .p_1()
            .children(notice)
            .child(body)
            .children(
                (!self.is_new)
                    .then(|| self.field_row(optional("connectionDialog.name"), &self.name, cx)),
            )
            .child(advanced_toggle)
            .children(advanced)
            .children(message)
            .children(fix)
            .child(buttons)
    }
}

/// The part of `new` that `old` did not have: what one edit put in.
fn inserted<'a>(old: &str, new: &'a str) -> &'a str {
    let same = |(a, b): &(char, char)| a == b;
    let start: usize = old
        .chars()
        .zip(new.chars())
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    &new[start..new.len() - end]
}

/// What a new connection of `driver` starts with: the user and the database.
fn defaults(driver: Driver) -> (&'static str, &'static str) {
    match driver {
        Driver::Postgres => ("postgres", "postgres"),
        Driver::MySql => ("root", ""),
        Driver::ClickHouse => ("default", "default"),
        Driver::DuckDb | Driver::Sqlite | Driver::MongoDb | Driver::Redis => ("", ""),
    }
}

/// The name of a connection given none: its file, or its server.
fn default_name(config: &ConnectionConfig) -> String {
    let kind = driver_label(config.driver);
    let place = match config.driver {
        Driver::DuckDb | Driver::Sqlite => std::path::Path::new(&config.database)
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
        let is_new = existing.is_none();
        let title = if is_new {
            i18n::t("connectionDialog.newTitle")
        } else {
            i18n::t("connectionDialog.editTitle")
        };
        let form = self.connection_form(existing, window, cx);
        if is_new {
            form.update(cx, |form, cx| form.fill_from_clipboard(None, window, cx));
        }
        Self::show_connection_form(title, form, window, cx);
    }

    /// Opens the dialog for a new connection, already set to `driver`, or with
    /// `url_mode` for a connection URL. DuckDB goes straight to choosing the
    /// file.
    pub fn open_new_connection(
        &mut self,
        driver: Driver,
        url_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.connection_form(None, window, cx);
        form.update(cx, |form, cx| {
            form.start_as(driver, url_mode, window, cx);
            form.fill_from_clipboard((!url_mode).then_some(driver), window, cx);
        });
        let title = i18n::t("connectionDialog.newTitle");
        Self::show_connection_form(title, form.clone(), window, cx);
        if driver.is_file() && !url_mode {
            form.update(cx, |form, cx| form.pick_file(false, true, window, cx));
        }
    }

    /// Connects to the server of `driver` on this computer. The dialog stays
    /// only if there is something left to ask, a password as a rule.
    pub fn connect_local(&mut self, driver: Driver, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.connection_form(None, window, cx);
        form.update(cx, |form, cx| form.start_as(driver, false, window, cx));
        let title = i18n::t("connectionDialog.newTitle");
        Self::show_connection_form(title, form.clone(), window, cx);
        form.update(cx, |form, cx| form.connect_new(true, window, cx));
    }

    fn connection_form(
        &mut self,
        existing: Option<Profile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ConnectionForm> {
        // An offer left from an earlier dialog is not this one's.
        self.drop_connection_fix(FixSource::Form);
        let app = cx.weak_entity();
        let backend = self.backend.clone();
        cx.new(|cx| ConnectionForm::new(app, backend, existing, window, cx))
    }

    fn show_connection_form(
        title: String,
        form: Entity<ConnectionForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = form.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = shown.clone();
            dialog
                .title(title.clone())
                .width(px(640.))
                // Enter connects or saves; the form closes the dialog itself.
                .on_ok(move |_, window, cx| {
                    form.update(cx, |form, cx| form.submit(window, cx));
                    false
                })
                .child(shown.clone())
        });
        // After the dialog, which takes the focus as it opens.
        window.defer(cx, move |window, cx| {
            form.update(cx, |form, cx| form.focus_first(window, cx));
        });
    }
}

/// `~/` in a path becomes the home folder, as OpenSSH reads it.
fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).display().to_string(),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{ConnectionForm, SslChoice, inserted};
    use crate::core::model::driver::{ConnectionConfig, Driver, SslSetting};
    use crate::core::model::profile::Profile;
    use crate::core::service::Backend;
    use crate::core::storage::store::Store;
    use gpui_kit::{
        AppContext as _, ClipboardItem, Context, TestAppContext, WeakEntity, WindowOptions,
    };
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

    #[test]
    fn what_was_pasted_is_found_wherever_it_landed() {
        assert_eq!(inserted("", "abc"), "abc");
        assert_eq!(inserted("db", "dbmysql://h/x"), "mysql://h/x");
        assert_eq!(inserted("localhost", "localmysql://h/xhost"), "mysql://h/x");
        assert_eq!(inserted("abc", "ab"), "");
    }

    #[gpui_kit::test]
    async fn a_copied_url_fills_the_form_for_its_own_kind_only(cx: &mut TestAppContext) {
        let directory =
            std::env::temp_dir().join(format!("flashdb-paste-test-{}", std::process::id()));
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
            cx.write_to_clipboard(ClipboardItem::new_string(
                "mysql://anna:secret@db.example.com:3307/shop".to_string(),
            ));
            form.update(cx, |form, cx| {
                // PostgreSQL was chosen: a MySQL URL is left alone.
                form.fill_from_clipboard(Some(Driver::Postgres), window, cx);
                assert_eq!(form.collect(cx).expect("form").config.host, "localhost");

                form.fill_from_clipboard(None, window, cx);
                let config = form.collect(cx).expect("form").config;
                assert_eq!(
                    (config.driver, config.host.as_str(), config.port),
                    (Driver::MySql, "db.example.com", 3307)
                );
                assert_eq!(
                    (
                        config.user.as_str(),
                        config.password.as_str(),
                        config.database.as_str()
                    ),
                    ("anna", "secret", "shop")
                );

                form.start_empty(window, cx);
                let empty = form.collect(cx).expect("form").config;
                assert_eq!(
                    (empty.host.as_str(), empty.password.as_str()),
                    ("localhost", "")
                );

                assert!(!form.fill_from_url("see https://example.com", window, cx));
            });
        })
        .expect("the test window is open");
        let _ = std::fs::remove_dir_all(directory);
    }
}
