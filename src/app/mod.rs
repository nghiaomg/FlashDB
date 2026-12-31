//! Application shell: the root view that owns the backend, the saved
//! connections, the open tabs and the status line, and lays out the window.
//! The features it shows live in `crate::features`, each adding its own
//! `impl AppView` block.

pub mod palette_rank;

pub mod crash;
pub mod explorer;
mod home;
mod palette;
mod session;
mod sidebar;
#[cfg(test)]
mod tests;

use crate::core::model::driver::Driver;
use crate::core::model::profile::Profile;
use crate::core::model::workspace::Snippet;
use crate::core::service::{self, Backend};
use crate::core::storage::prefs;
use crate::core::storage::store::Store;
use crate::core::storage::vault::SystemVault;
use crate::features::admin::diagnostics::DiagnosticsTab;
use crate::features::chat::session as chat;
use crate::features::connections::connection_fix::{ConnectionFix, FixSource};
use crate::features::connections::local;
use crate::features::debugger::DebuggerTab;
use crate::features::query::completion;
use crate::features::query::query_tab::QueryTab;
use crate::features::schema::schema_tools::ErTab;
use crate::features::settings::page;
use crate::features::settings::page::Section;
use crate::features::table::table_tab::TableTab;
use crate::features::update::view::UpdateState;
use crate::i18n::{self, Language};
use crate::ui;
use explorer::Explorer;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, ShowCompletions};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Set once the user has picked a language themselves.
const LANGUAGE_PICKED: &str = "preferences.languagePicked";

actions!(
    flashdb,
    [
        NewQuery,
        RunQuery,
        RunAll,
        CloseTab,
        OpenPalette,
        OpenSettings,
        NextTab,
        PreviousTab,
        SwitchMode,
        ToggleTheme,
        NewConnection,
        OpenErDiagram,
        ToggleSnippets,
        RefreshExplorer
    ]
);

/// A window shortcut: its keystroke on macOS and elsewhere, and the name that
/// Settings shows for it. The bindings and Settings both read `SHORTCUTS`, so
/// the list cannot drift from what the keys do.
pub struct Shortcut {
    pub label: &'static str,
    mac: &'static str,
    other: &'static str,
}

impl Shortcut {
    /// The keystroke for this platform, as GPUI reads it.
    pub fn keys(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            self.mac
        } else {
            self.other
        }
    }
}

// GPUI's `secondary-` alias needs the operating system at parse time, which
// `KeyBinding::new` does not have, so each platform's modifier is spelled out.
pub const NEW_QUERY: Shortcut = Shortcut {
    label: "settings.shortcutNew",
    mac: "cmd-t",
    other: "ctrl-t",
};
pub const RUN_QUERY: Shortcut = Shortcut {
    label: "settings.shortcutRun",
    mac: "cmd-enter",
    other: "ctrl-enter",
};
pub const RUN_ALL: Shortcut = Shortcut {
    label: "settings.shortcutRunAll",
    mac: "cmd-shift-enter",
    other: "ctrl-shift-enter",
};
pub const CLOSE_TAB: Shortcut = Shortcut {
    label: "settings.shortcutClose",
    mac: "cmd-w",
    other: "ctrl-w",
};
pub const OPEN_PALETTE: Shortcut = Shortcut {
    label: "settings.shortcutPalette",
    mac: "cmd-k",
    other: "ctrl-k",
};
pub const OPEN_SETTINGS: Shortcut = Shortcut {
    label: "settings.shortcutSettings",
    mac: "cmd-,",
    other: "ctrl-,",
};
pub const NEXT_TAB: Shortcut = Shortcut {
    label: "settings.shortcutNextTab",
    mac: "ctrl-tab",
    other: "ctrl-tab",
};
pub const PREVIOUS_TAB: Shortcut = Shortcut {
    label: "settings.shortcutPreviousTab",
    mac: "ctrl-shift-tab",
    other: "ctrl-shift-tab",
};
pub const SWITCH_MODE: Shortcut = Shortcut {
    label: "settings.shortcutMode",
    mac: "cmd-shift-m",
    other: "ctrl-shift-m",
};
pub const TOGGLE_THEME: Shortcut = Shortcut {
    label: "settings.shortcutTheme",
    mac: "cmd-shift-d",
    other: "ctrl-shift-d",
};
pub const NEW_CONNECTION: Shortcut = Shortcut {
    label: "settings.shortcutNewConnection",
    mac: "cmd-shift-n",
    other: "ctrl-shift-n",
};
pub const OPEN_ER_DIAGRAM: Shortcut = Shortcut {
    label: "settings.shortcutEr",
    mac: "cmd-shift-e",
    other: "ctrl-shift-e",
};
pub const TOGGLE_SNIPPETS: Shortcut = Shortcut {
    label: "settings.shortcutSnippets",
    mac: "cmd-shift-s",
    other: "ctrl-shift-s",
};
pub const REFRESH_EXPLORER: Shortcut = Shortcut {
    label: "settings.shortcutRefresh",
    mac: "f5",
    other: "f5",
};

/// Lists the SQL suggestions at the caret. Tab takes the highlighted one; that
/// key belongs to the editor, so it is not a window shortcut.
pub const SHOW_SUGGESTIONS: Shortcut = Shortcut {
    label: "settings.shortcutSuggest",
    mac: "ctrl-space",
    other: "ctrl-space",
};

/// Every shortcut, in the order Settings lists them.
pub const SHORTCUTS: [Shortcut; 15] = [
    NEW_QUERY,
    RUN_QUERY,
    RUN_ALL,
    CLOSE_TAB,
    OPEN_PALETTE,
    OPEN_SETTINGS,
    NEXT_TAB,
    PREVIOUS_TAB,
    SWITCH_MODE,
    TOGGLE_THEME,
    NEW_CONNECTION,
    OPEN_ER_DIAGRAM,
    TOGGLE_SNIPPETS,
    REFRESH_EXPLORER,
    SHOW_SUGGESTIONS,
];

/// Writes a keystroke the way Settings shows it: "ctrl-shift-d" is
/// "Ctrl + Shift + D".
pub fn describe_keys(keys: &str) -> String {
    keys.split('-')
        .map(|part| match part {
            "cmd" => "Cmd".to_string(),
            "ctrl" => "Ctrl".to_string(),
            "shift" => "Shift".to_string(),
            "enter" => "Enter".to_string(),
            "tab" => "Tab".to_string(),
            "space" => "Space".to_string(),
            "f5" => "F5".to_string(),
            key => key.to_uppercase(),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

pub use crate::ui::load_fonts;

/// Key bindings for the window-level actions.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(NEW_QUERY.keys(), NewQuery, Some("FlashDB")),
        KeyBinding::new(RUN_QUERY.keys(), RunQuery, Some("FlashDB")),
        KeyBinding::new(RUN_ALL.keys(), RunAll, Some("FlashDB")),
        KeyBinding::new(CLOSE_TAB.keys(), CloseTab, Some("FlashDB")),
        KeyBinding::new(OPEN_PALETTE.keys(), OpenPalette, Some("FlashDB")),
        KeyBinding::new(OPEN_SETTINGS.keys(), OpenSettings, Some("FlashDB")),
        KeyBinding::new(NEXT_TAB.keys(), NextTab, Some("FlashDB")),
        KeyBinding::new(PREVIOUS_TAB.keys(), PreviousTab, Some("FlashDB")),
        KeyBinding::new(SWITCH_MODE.keys(), SwitchMode, Some("FlashDB")),
        KeyBinding::new(TOGGLE_THEME.keys(), ToggleTheme, Some("FlashDB")),
        KeyBinding::new(NEW_CONNECTION.keys(), NewConnection, Some("FlashDB")),
        KeyBinding::new(OPEN_ER_DIAGRAM.keys(), OpenErDiagram, Some("FlashDB")),
        KeyBinding::new(TOGGLE_SNIPPETS.keys(), ToggleSnippets, Some("FlashDB")),
        KeyBinding::new(REFRESH_EXPLORER.keys(), RefreshExplorer, Some("FlashDB")),
        KeyBinding::new(
            SHOW_SUGGESTIONS.keys(),
            ShowCompletions,
            Some("Input && mode == editor"),
        ),
    ]);
}

/// The tokio runtime that runs the database drivers. GPUI's own executor
/// drives the UI; database futures are blocked on this runtime from a
/// background thread so a slow query never stalls rendering.
pub fn backend_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("start the database runtime")
    })
}

/// Runs a backend call off the UI thread and hands its result to `apply` on
/// the entity's context once it completes.
pub fn run_backend<E, T, Fut, Make, Apply>(
    cx: &mut Context<E>,
    backend: Arc<Backend>,
    make: Make,
    apply: Apply,
) where
    E: 'static,
    T: Send + 'static,
    Fut: Future<Output = T> + Send + 'static,
    Make: FnOnce(Arc<Backend>) -> Fut + Send + 'static,
    Apply: FnOnce(&mut E, T, &mut Context<E>) + 'static,
{
    cx.spawn(async move |this, cx| {
        let value = cx
            .background_executor()
            .spawn(async move { backend_runtime().block_on(make(backend)) })
            .await;
        let _ = this.update(cx, |this, cx| apply(this, value, cx));
    })
    .detach();
}

/// Where the settings file lives: the same folder the Tauri build used.
pub(crate) fn settings_file() -> PathBuf {
    let root = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    root.join("dev.flashdb.app").join("flashdb.json")
}

/// [`settings_file`], with what an earlier version left brought over.
fn settings_path() -> PathBuf {
    let path = settings_file();
    let root = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    adopt_old_settings(&root.join("dev.flashpostgre.app/flashpostgre.json"), &path);
    path
}

/// The app was renamed from FlashPostgre: copy the old settings over once. The old file is kept.
fn adopt_old_settings(old: &std::path::Path, new: &std::path::Path) {
    if new.exists() || !old.exists() {
        return;
    }
    let copied = new
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(old, new));
    if let Err(error) = copied {
        eprintln!("failed to copy the old settings file: {error}");
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    /// Ask in plain words.
    #[default]
    Chat,
    /// The explorer, query tabs and table grids.
    Classic,
}

pub enum TabBody {
    Query(QueryTab),
    Table(TableTab),
    Diagnostics(DiagnosticsTab),
    ErDiagram(ErTab),
    Debugger(DebuggerTab),
}

pub struct Tab {
    pub id: u64,
    pub title: SharedString,
    pub body: TabBody,
}

pub struct AppView {
    pub mode: Mode,
    /// The settings page, while it covers the window.
    pub settings: Option<page::SettingsPage>,
    pub update: UpdateState,
    pub chat: chat::ChatState,
    pub backend: Arc<Backend>,
    pub profiles: Vec<Profile>,
    /// Database servers found running on this computer.
    pub local_servers: Vec<Driver>,
    pub connected: BTreeSet<String>,
    /// Connections with a transaction left open.
    pub transactions: BTreeSet<String>,
    /// The session as the file has it, and whether a save is on its way.
    saved_session: crate::core::model::session::SavedSession,
    session_pending: bool,
    /// The connection of the last run, while it is being opened again.
    reconnecting: Option<String>,
    pub active_connection: Option<String>,
    /// The id of the colour theme in use.
    pub theme: String,
    pub language: Language,
    pub explorer: Explorer,
    pub snippets: Vec<Snippet>,
    pub show_snippets: bool,
    pub tabs: Vec<Tab>,
    pub active_tab: Option<u64>,
    pub next_tab_id: u64,
    pub status: SharedString,
    /// The export under way, or the last one until its note is closed.
    pub export: Option<crate::features::export::ExportJob>,
    pub(crate) export_runs: u64,
    /// Fixes asked of the model, to tell their replies apart.
    pub(crate) fix_asked: u64,
    /// A failed connection, with the offer to ask the assistant about it.
    pub(crate) connection_fix: Option<ConnectionFix>,
    /// Table and column names per connection, for editor completion.
    pub(crate) schemas: std::collections::HashMap<String, completion::SharedSchema>,
    filter: Entity<InputState>,
    /// The key pattern typed in the sidebar box; Redis keys are listed by it.
    key_filter: Entity<InputState>,
    /// The pattern the sidebar last listed Redis keys with; empty lists every key.
    key_pattern: String,
    pub(crate) snippet_search: Entity<InputState>,
    /// Snippet folders the user has collapsed.
    pub(crate) closed_folders: std::collections::HashSet<String>,
    /// Held while no input has focus, so that shortcuts still reach the window.
    pub(crate) focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = Store::open(settings_path())
            .unwrap_or_else(|error| panic!("cannot open the settings file: {error}"));
        let store = match SystemVault::open() {
            Some(vault) => store.with_vault(Box::new(vault)),
            None => store,
        };
        prefs::migrate_secrets(&store);
        // A newcomer gets the computer's language, until one is picked. Not in
        // `with_store`: the tests read the English texts.
        if !prefs::flag(&store, LANGUAGE_PICKED)
            && prefs::connections(&store).is_empty()
            && let Some(locale) = sys_locale::get_locale()
        {
            prefs::set_language(&store, Language::from_locale(&locale));
        }
        let mut view = Self::with_store(store, window, cx);
        // Not in `with_store`, which the tests use: they stay off the network.
        if view.checks_for_updates() {
            view.check_for_updates(false, cx);
        }
        view.find_local_servers(cx);
        view
    }

    fn find_local_servers(&mut self, cx: &mut Context<Self>) {
        run_backend(
            cx,
            self.backend.clone(),
            |_| async { tokio::task::spawn_blocking(local::running).await },
            |this, found, cx| {
                this.local_servers = found.unwrap_or_default();
                cx.notify();
            },
        );
    }

    /// Builds the window over a given settings file.
    pub fn with_store(store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend = Arc::new(Backend::new(store));
        let language = prefs::language(&backend.store);
        i18n::set_language(language);
        let theme = prefs::theme(&backend.store);
        ui::set_font_size(prefs::font_size(&backend.store));
        ui::theme::apply(&theme, cx);
        ui::tune_theme(cx);
        let profiles = prefs::connections(&backend.store);
        let snippets = prefs::snippets(&backend.store);

        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n::t("connectionList.filterPlaceholder"))
        });
        let snippet_search = cx
            .new(|cx| InputState::new(window, cx).placeholder(i18n::t("common.searchPlaceholder")));
        let search_events = cx.subscribe(&snippet_search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let filter_events = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        let key_filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n::t("redis.keyPatternPlaceholder"))
        });
        let key_filter_events = cx.subscribe(&key_filter, |this, _, event: &InputEvent, cx| {
            match event {
                InputEvent::PressEnter { .. } => this.apply_key_pattern(cx),
                // Clearing the box lists every key again.
                InputEvent::Change if this.key_filter.read(cx).value().is_empty() => {
                    this.apply_key_pattern(cx)
                }
                _ => {}
            }
        });

        let (chat, chat_events) = chat::ChatState::new(&backend.store, window, cx);
        let mode = if prefs::classic_mode(&backend.store) {
            Mode::Classic
        } else {
            Mode::Chat
        };

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Closing a tab or a dialog can remove whatever had focus.
        let focus_lost = cx.on_focus_lost(window, |this: &mut Self, window, cx| {
            window.focus(&this.focus, cx);
        });

        // What changed since the last timed save.
        let quit = cx.on_app_quit(|this, cx| {
            this.save_session(cx);
            async {}
        });

        let mut view = Self {
            mode,
            settings: None,
            update: UpdateState::new(),
            chat,
            backend,
            profiles,
            local_servers: Vec::new(),
            connected: BTreeSet::new(),
            transactions: BTreeSet::new(),
            saved_session: Default::default(),
            session_pending: false,
            reconnecting: None,
            active_connection: None,
            theme,
            language,
            explorer: Explorer::default(),
            snippets,
            show_snippets: false,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            schemas: Default::default(),
            // The right end of the bar already says when nothing is connected.
            status: SharedString::default(),
            export: None,
            export_runs: 0,
            fix_asked: 0,
            connection_fix: None,
            filter,
            key_filter,
            key_pattern: String::new(),
            snippet_search,
            closed_folders: Default::default(),
            focus,
            _subscriptions: vec![
                filter_events,
                key_filter_events,
                search_events,
                focus_lost,
                chat_events,
                quit,
            ],
        };
        view.restore_session(window, cx);
        Self::start_keepalive(cx);
        view
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.settings = None;
        prefs::set_flag(
            &self.backend.store,
            "preferences.classicMode",
            mode == Mode::Classic,
        );
        match mode {
            Mode::Chat => self
                .chat
                .input
                .update(cx, |input, cx| input.focus(window, cx)),
            Mode::Classic => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub(crate) fn table_driver(&self, connection_id: &str) -> Driver {
        self.profile(connection_id)
            .map(|profile| profile.config.driver)
            .unwrap_or(Driver::Postgres)
    }

    /// Connection that a tab (query or table) runs against.
    pub fn tab_connection(&self, tab_id: u64) -> Option<String> {
        self.tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| match &tab.body {
                TabBody::Query(query) => Some(query.connection_id.clone()),
                TabBody::Table(table) => Some(table.connection_id.clone()),
                TabBody::Diagnostics(diag) => diag.connection_id.clone(),
                TabBody::ErDiagram(diagram) => Some(diagram.connection_id.clone()),
                TabBody::Debugger(debugger) => Some(debugger.connection_id.clone()),
            })
    }

    pub fn tab_sql(&self, tab_id: u64, cx: &App) -> String {
        match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Query(query)) => query.editor_text(cx),
            _ => String::new(),
        }
    }

    pub fn set_status(&mut self, text: impl Into<SharedString>) {
        self.status = text.into();
    }

    /// Reply error text, translated when the backend sent a known sentence.
    pub fn reply_error(reply: &Value) -> String {
        let message = reply["error"].as_str().unwrap_or("");
        i18n::translate_error(message)
    }

    pub fn filter_text(&self, cx: &App) -> String {
        self.filter
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase()
            .to_string()
    }

    pub fn save_profiles(&mut self) {
        prefs::set_connections(&self.backend.store, &self.profiles);
        if let Some(text) = prefs::take_storage_notice() {
            self.set_status(text);
        }
    }

    /// Asks for a connections file of another tool or of this app, and adds
    /// the connections it holds. Passwords that the file lacks are typed later.
    pub fn import_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, _window, cx| {
                let found = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| crate::features::connections::import::read(&text));
                let message = match found {
                    Some(found) => {
                        let imported = found.profiles.len();
                        let without = found.without_passwords();
                        let skipped = found.skipped.len();
                        this.profiles.extend(found.profiles);
                        this.save_profiles();
                        let mut parts = vec![i18n::tv(
                            "connections.imported",
                            &[("count", imported.to_string())],
                        )];
                        if without > 0 {
                            parts.push(i18n::tv(
                                "connections.withoutPasswords",
                                &[("count", without.to_string())],
                            ));
                        }
                        if skipped > 0 {
                            parts.push(i18n::tv(
                                "connections.skipped",
                                &[("count", skipped.to_string())],
                            ));
                        }
                        parts.join(" · ")
                    }
                    None => i18n::t("connections.importFailed"),
                };
                this.set_status(message);
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves every connection to a file for a team, with no passwords in it.
    pub fn export_connections(&mut self, cx: &mut Context<Self>) {
        let content = crate::features::connections::import::team_file(&self.profiles);
        self.save_text_file("flashdb-connections.json", content, cx);
    }

    /// Adds a profile, or replaces the one with the same id, then persists.
    pub fn upsert_profile(&mut self, profile: Profile, cx: &mut Context<Self>) {
        match self
            .profiles
            .iter()
            .position(|item| item.config.id == profile.config.id)
        {
            // The session was opened with the old setting: drop it.
            Some(index)
                if self.profiles[index].is_read_only() != profile.is_read_only()
                    && self.connected.contains(&profile.config.id) =>
            {
                self.disconnect(profile.config.id.clone(), cx);
                self.profiles[index] = profile;
            }
            Some(index) => self.profiles[index] = profile,
            None => self.profiles.push(profile),
        }
        self.save_profiles();
        cx.notify();
    }

    pub fn delete_profile(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.connected.contains(id) {
            self.disconnect(id.to_string(), cx);
        }
        self.profiles.retain(|item| item.config.id != id);
        self.save_profiles();
        cx.notify();
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|item| item.config.id == id)
    }

    pub fn connect(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(name) = self.profile(&id).map(|p| p.config.name.clone()) else {
            return;
        };
        self.set_status(format!("{} {name}…", i18n::t("connectionList.connecting")));
        cx.notify();
        let target = id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::connection_connect(&backend, &target).await },
            move |this, reply, cx| {
                if this.reconnecting.as_ref() == Some(&id) {
                    this.reconnecting = None;
                }
                if reply["ok"].as_bool() == Some(true) {
                    this.drop_connection_fix(FixSource::List);
                    this.connected.insert(id.clone());
                    this.load_tables_of(&id, cx);
                    this.active_connection = Some(id.clone());
                    this.follow_active_connection(cx);
                    // Without the build notes some servers append.
                    let version = reply["serverVersion"].as_str().unwrap_or("");
                    let version = version.split(" (").next().unwrap_or("").to_string();
                    let latency = reply["latencyMs"].as_u64().unwrap_or(0);
                    this.set_status(format!("{name} · {version} · {latency} ms"));
                    this.reload_schema_cache(&id, cx);
                    // The start page lists the tables.
                    this.schema_cache(&id, cx);
                    let sql_server =
                        matches!(this.table_driver(&id), Driver::Postgres | Driver::MySql);
                    if sql_server {
                        this.load_databases(id.clone(), cx);
                    }
                    this.load_schemas(id, cx);
                } else {
                    let message = Self::reply_error(&reply);
                    this.set_status(format!(
                        "{}: {message}",
                        i18n::t("connectionList.connectionFailed")
                    ));
                    if let Some(config) = this.profile(&id).map(|profile| profile.config.clone()) {
                        this.offer_connection_fix(FixSource::List, &config, message, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    pub fn disconnect(&mut self, id: String, cx: &mut Context<Self>) {
        let target = id.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::connection_disconnect(&backend, &target).await },
            move |this, _, cx| {
                this.forget_connection(&id, cx);
                this.set_status(i18n::t("statusbar.disconnected"));
                cx.notify();
            },
        );
    }

    /// Takes a connection off the open ones, with the sessions it had.
    fn forget_connection(&mut self, id: &str, cx: &mut Context<Self>) {
        self.connected.remove(id);
        self.transactions
            .retain(|session| service::connection_of(session) != id);
        if self.active_connection.as_deref() == Some(id) {
            self.active_connection = None;
            self.explorer = Explorer::default();
        }
        self.follow_active_connection(cx);
    }

    /// Checks the open connections every 30 seconds. One that stopped
    /// answering (a sleeping laptop, a dropped VPN) is reopened, or taken off
    /// the open ones when it cannot be, instead of staying "connected".
    fn start_keepalive(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(30))
                    .await;
                let Ok((backend, ids)) = this.update(cx, |this, _| {
                    (
                        this.backend.clone(),
                        this.connected.iter().cloned().collect::<Vec<_>>(),
                    )
                }) else {
                    break;
                };
                if ids.is_empty() {
                    continue;
                }
                let replies = cx
                    .background_executor()
                    .spawn(async move {
                        backend_runtime().block_on(async {
                            let mut replies = Vec::new();
                            for id in ids {
                                let reply = service::connection_keepalive(&backend, &id).await;
                                replies.push((id, reply));
                            }
                            replies
                        })
                    })
                    .await;
                if this
                    .update(cx, |this, cx| this.apply_keepalive(replies, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn apply_keepalive(&mut self, replies: Vec<(String, Value)>, cx: &mut Context<Self>) {
        for (id, reply) in replies {
            if !self.connected.contains(&id) {
                continue;
            }
            let name = self
                .profile(&id)
                .map(|profile| profile.config.name.clone())
                .unwrap_or_default();
            if reply["alive"].as_bool() != Some(true) {
                self.forget_connection(&id, cx);
                self.set_status(i18n::tv("statusbar.connectionLost", &[("name", name)]));
            } else if reply["reopened"].as_bool() == Some(true) {
                self.set_status(i18n::tv("statusbar.reconnected", &[("name", name)]));
            }
        }
        cx.notify();
    }

    pub fn toggle_snippets(&mut self, cx: &mut Context<Self>) {
        self.show_snippets = !self.show_snippets;
        cx.notify();
    }

    /// Switches between the light and the dark theme.
    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let next = if crate::core::model::theme::is_dark(&self.theme) {
            crate::core::model::theme::LIGHT
        } else {
            crate::core::model::theme::DARK
        };
        self.set_theme(next, cx);
    }

    /// Makes `id` the theme in use, and keeps it for the next start.
    pub fn set_theme(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = crate::core::model::theme::known(id).to_string();
        ui::theme::apply(&id, cx);
        ui::tune_theme(cx);
        prefs::set_theme(&self.backend.store, &id);
        self.theme = id;
        cx.notify();
    }

    pub fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.language = match self.language {
            Language::English => Language::Vietnamese,
            Language::Vietnamese => Language::English,
        };
        i18n::set_language(self.language);
        prefs::set_language(&self.backend.store, self.language);
        prefs::set_flag(&self.backend.store, LANGUAGE_PICKED, true);
        cx.notify();
    }

    pub(crate) fn next_id(&mut self) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        id
    }

    pub fn activate_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.active_tab = Some(id);
        cx.notify();
    }

    /// Moves to the next (`step` 1) or the previous (`step` -1) tab, wrapping
    /// round. Only Classic has tabs.
    pub fn step_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.mode != Mode::Classic || self.settings.is_some() || self.tabs.is_empty() {
            return;
        }
        let current = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active_tab)
            .unwrap_or(0);
        let next = (current as isize + step).rem_euclid(self.tabs.len() as isize) as usize;
        let id = self.tabs[next].id;
        self.activate_tab(id, cx);
    }

    pub fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        // A tab with its own session lets that session go.
        let own = match self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Query(query)) => Some(self.session_for_tab(id, &query.connection_id)),
            _ => None,
        }
        .filter(|session| service::connection_of(session) != session.as_str());
        // Closing the tab would end its session and roll back the open
        // transaction, so the user commits or rolls back first.
        if own
            .as_ref()
            .is_some_and(|session| self.transactions.contains(session))
        {
            self.set_status(i18n::t("messages.openTransaction"));
            cx.notify();
            return;
        }
        if let Some(session) = own {
            self.transactions.remove(&session);
            run_backend(
                cx,
                self.backend.clone(),
                move |backend| async move { service::tab_session_close(&backend, &session).await },
                |_, _, _| {},
            );
        }
        // A debugger that is still stopped ends with its tab.
        let debugging = match self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Debugger(debugger)) => debugger.run(),
            _ => None,
        };
        if let Some(run) = debugging {
            run_backend(
                cx,
                self.backend.clone(),
                move |backend| async move { crate::core::service::debugger::stop(&backend, run).await },
                |_, _: Result<(), String>, _| {},
            );
        }
        self.tabs.retain(|tab| tab.id != id);
        if self.active_tab == Some(id) {
            self.active_tab = self.tabs.last().map(|tab| tab.id);
        }
        cx.notify();
    }

    /// Opens a new query tab on the active connection, seeded with `sql`.
    pub fn new_query_tab(
        &mut self,
        sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection_id) = self.active_connection.clone() else {
            self.set_status(i18n::t("messages.noActiveConnection"));
            cx.notify();
            return;
        };
        self.new_query_tab_on(connection_id, sql, window, cx);
    }

    /// Opens a new query tab on a given connection, whichever one is active.
    ///
    /// SQL generated from a table tab, a dialog or a history entry must open
    /// here with the connection it was generated for: the active connection
    /// may have changed since, and Run would then hit the wrong database.
    pub fn new_query_tab_on(
        &mut self,
        connection_id: String,
        sql: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_mode(Mode::Classic, window, cx);
        let number = self
            .tabs
            .iter()
            .filter(|tab| matches!(tab.body, TabBody::Query(_)))
            .count()
            + 1;
        let id = self.next_id();
        let title = i18n::tv("tabs.queryTitle", &[("n", number.to_string())]);
        let driver = self.table_driver(&connection_id);
        let mut body = QueryTab::new(connection_id.clone(), driver, sql, window, cx);
        if driver.is_sql() {
            let cache = self.schema_cache(&connection_id, cx);
            body.editor.update(cx, |editor, _| {
                editor.lsp_mut().completion_provider =
                    Some(std::rc::Rc::new(completion::SqlCompletion(cache)));
            });
            let changes = cx.subscribe(&body.editor, move |this, editor, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let sql = editor.read(cx).value().to_string();
                    this.load_mentioned_columns(&connection_id, &sql, cx);
                }
            });
            body._editor_changes = Some(changes);
        }
        // Ready to type, after whatever the editor starts with.
        body.editor.update(cx, |editor, cx| {
            let end = editor.value().len();
            editor.set_selected_range(end..end, cx);
            editor.focus(window, cx);
        });
        cx.subscribe(&body.editor, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.touch_session(cx);
            }
        })
        .detach();
        self.tabs.push(Tab {
            id,
            title: title.into(),
            body: TabBody::Query(body),
        });
        self.active_tab = Some(id);
        cx.notify();
    }

    /// Opens the data preview of a table (or reuses its open tab).
    pub fn open_table(
        &mut self,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection_id) = self.active_connection.clone() else {
            return;
        };
        self.open_table_on(connection_id, schema, table, window, cx);
    }

    /// [`Self::open_table`] on a given connection, whichever one is active.
    pub fn open_table_on(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_mode(Mode::Classic, window, cx);
        let existing = self.tabs.iter().find_map(|tab| match &tab.body {
            TabBody::Table(view)
                if view.schema == schema
                    && view.table == table
                    && view.connection_id == connection_id =>
            {
                Some(tab.id)
            }
            _ => None,
        });
        if let Some(id) = existing {
            self.active_tab = Some(id);
            cx.notify();
            return;
        }
        self.add_table_tab(connection_id, schema, table, window, cx);
        if let Some(id) = self.active_tab {
            self.load_table(id, cx);
        }
        cx.notify();
    }

    /// A tab for a table, with nothing loaded into it yet.
    pub(super) fn add_table_tab(
        &mut self,
        connection_id: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_id();
        let driver = self.table_driver(&connection_id);
        let body = TableTab::new(id, connection_id, schema, table.clone(), driver, window, cx);
        self.tabs.push(Tab {
            id,
            title: table.into(),
            body: TabBody::Table(body),
        });
        self.active_tab = Some(id);
    }

    /// Writes text to a file the user picks in the native save dialog.
    /// Sets the text size, keeps it for the next start, and redraws.
    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        prefs::set_font_size(&self.backend.store, size);
        ui::set_font_size(size);
        ui::tune_theme(cx);
        cx.refresh_windows();
        cx.notify();
    }

    pub fn save_text_file(&mut self, suggested: &str, content: String, cx: &mut Context<Self>) {
        self.save_file(suggested, content.into_bytes(), cx);
    }

    /// Asks where to save, then writes the file.
    pub fn save_file(&mut self, suggested: &str, content: Vec<u8>, cx: &mut Context<Self>) {
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&directory, Some(suggested));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = picked.await {
                let result = crate::core::security::files::write_private(&path, &content);
                let _ = this.update(cx, |this, cx| {
                    let message = match result {
                        Ok(()) => format!("{} {}", i18n::t("result.copied"), path.display()),
                        Err(error) => error.to_string(),
                    };
                    this.set_status(message);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Ctrl+Enter: the selection, or else the statement the cursor is in.
    fn run_active_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_active(true, window, cx);
    }

    /// Ctrl+Shift+Enter: the whole script in the editor.
    fn run_active_query_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_active(false, window, cx);
    }

    fn run_active(&mut self, current: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .active_tab
            .filter(|_| self.mode == Mode::Classic && self.settings.is_none())
        else {
            return;
        };
        let sql = match self
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Query(query)) if current => query.statement_to_run(cx),
            Some(TabBody::Query(query)) => query.editor_text(cx),
            _ => return,
        };
        self.request_run(id, sql, false, window, cx);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = cx.theme().primary;
        h_flex()
            .h(px(32.))
            .flex_shrink_0()
            .px_2()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child("FlashDB"),
            )
            .child(div().flex_1())
            .children((!self.is_first_run()).then(|| self.render_mode_switch(cx)))
            .child(div().flex_1())
            // Classic mode keeps Activity and Snippets at the foot of the sidebar.
            .children((self.mode == Mode::Chat && !self.is_first_run()).then(|| {
                Button::new("toolbar-activity")
                    .ghost()
                    .small()
                    .label(i18n::t("activity.title"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_activity(window, cx)))
            }))
            // Classic mode puts Settings at the foot of the left sidebar; chat and
            // the first-run screen have no sidebar, so they keep it here.
            .children((self.mode == Mode::Chat || self.is_first_run()).then(|| {
                Button::new("toolbar-settings")
                    .ghost()
                    .small()
                    .selected(self.settings.is_some())
                    .label(i18n::t("settings.title"))
                    .on_click(cx.listener(|this, _, window, cx| match this.settings {
                        Some(_) => this.close_settings(window, cx),
                        None => this.open_settings(Section::General, window, cx),
                    }))
            }))
    }

    fn render_mode_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let option = |id: &'static str, label: &str, mode: Mode| {
            Button::new(id)
                .ghost()
                .small()
                .selected(self.mode == mode)
                .label(i18n::t(label))
                .on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
        };
        h_flex()
            .gap_1()
            .p(px(2.))
            .rounded_lg()
            .bg(cx.theme().muted)
            .child(option("mode-chat", "chat.modeChat", Mode::Chat))
            .child(option("mode-classic", "chat.modeClassic", Mode::Classic))
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_connection = self.active_connection.is_some();
        let muted = cx.theme().muted_foreground;
        h_flex()
            .h(px(38.))
            .flex_shrink_0()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            // The tabs scroll sideways; the "+" stays in view beside them.
            .child(
                h_flex()
                    .id("tab-strip")
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .overflow_x_scroll()
                    .children(self.tabs.iter().map(|tab| {
                        let id = tab.id;
                        let active = self.active_tab == Some(id);
                        let kind = match tab.body {
                            TabBody::Query(_) => IconName::SquareTerminal,
                            TabBody::Table(_) => IconName::Table2,
                            TabBody::Diagnostics(_) => IconName::Activity,
                            TabBody::Debugger(_) => IconName::Play,
                            TabBody::ErDiagram(_) => IconName::Network,
                        };
                        h_flex()
                            .id(("tab", id))
                            .h_full()
                            .max_w(px(220.))
                            .flex_shrink_0()
                            .px_3()
                            .gap_2()
                            .items_center()
                            .border_r_1()
                            .border_color(cx.theme().border)
                            .cursor_pointer()
                            .map(|tab| {
                                if active {
                                    tab.bg(cx.theme().background)
                                } else {
                                    tab.text_color(muted)
                                }
                            })
                            .child(ui::icon(kind))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(tab.title.clone()),
                            )
                            .child(
                                Button::new(("close-tab", id))
                                    .ghost()
                                    .xsmall()
                                    .icon(ui::icon(IconName::X))
                                    .tooltip(i18n::t("tabs.closeTab"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(id, cx);
                                    })),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.activate_tab(id, cx)))
                    })),
            )
            .child(
                div().px_1().flex_shrink_0().child(
                    Button::new("new-query")
                        .ghost()
                        .small()
                        .icon(ui::icon(IconName::Plus))
                        .tooltip(i18n::t("tabs.newQuery"))
                        .disabled(!has_connection)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_query_tab(None, window, cx)),
                        ),
                ),
            )
    }

    fn render_main(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active_tab;
        let body = match active.and_then(|id| self.tabs.iter().position(|tab| tab.id == id)) {
            Some(index) => {
                let id = self.tabs[index].id;
                match &self.tabs[index].body {
                    TabBody::Query(query) => {
                        let read_only = self
                            .profile(&query.connection_id)
                            .is_some_and(|profile| profile.is_read_only());
                        let open = self
                            .transactions
                            .contains(&self.session_for_tab(id, &query.connection_id));
                        let model = self.chat.config.model();
                        query
                            .render(id, open, read_only, model, cx)
                            .into_any_element()
                    }
                    TabBody::Table(table) => table.render(id, cx).into_any_element(),
                    TabBody::ErDiagram(diagram) => diagram.render(),
                    TabBody::Debugger(debugger) => debugger.render(id, cx),
                    TabBody::Diagnostics(diag) => {
                        let is_postgres = diag.connection_id.as_deref().is_some_and(|connection| {
                            self.table_driver(connection) == Driver::Postgres
                        });
                        diag.render(id, is_postgres, cx)
                    }
                }
            }
            None => self.render_home(cx).into_any_element(),
        };
        v_flex()
            .flex_1()
            // The row around it centers its children; fill the height instead.
            .h_full()
            .min_w_0()
            .min_h_0()
            .child(self.render_tab_bar(cx))
            .child(div().flex_1().min_h_0().min_w_0().child(body))
    }

    /// Names the connection the visible tab runs against, which can differ from
    /// the one active in the sidebar. Without a tab it names the active one.
    fn connection_label(&self) -> String {
        let disconnected = i18n::t("statusbar.disconnected");
        let Some(profile) = self
            .active_tab
            .and_then(|id| self.tab_connection(id))
            .or_else(|| self.active_connection.clone())
            .and_then(|id| self.profile(&id))
        else {
            return disconnected;
        };
        let mut label = format!("{} · {}", profile.config.name, profile.env_name());
        if profile.is_read_only() {
            label = format!("{label} · {}", i18n::t("statusbar.readOnly"));
        }
        if self.connected.contains(&profile.config.id) {
            label
        } else {
            format!("{label} · {disconnected}")
        }
    }

    fn render_statusbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let connection = self.connection_label();
        h_flex()
            .h(px(24.))
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    // A server error runs over several lines; the bar has one.
                    .child(SharedString::from(self.status.replace('\n', " "))),
            )
            .child(div().whitespace_nowrap().child(connection))
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Opening, closing and picking a tab all redraw the window.
        self.touch_session(cx);
        v_flex()
            .key_context("FlashDB")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .on_action(
                cx.listener(|this, _: &NewQuery, window, cx| match this.mode {
                    Mode::Chat => this.new_chat(window, cx),
                    Mode::Classic => this.new_query_tab(None, window, cx),
                }),
            )
            .on_action(
                cx.listener(|this, _: &RunQuery, window, cx| this.run_active_query(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &RunAll, window, cx| this.run_active_query_all(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings(Section::General, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.settings.is_some() {
                    this.close_settings(window, cx);
                } else if let (Mode::Classic, Some(id)) = (this.mode, this.active_tab) {
                    this.close_tab(id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.step_tab(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.step_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &SwitchMode, window, cx| {
                let mode = match this.mode {
                    Mode::Chat => Mode::Classic,
                    Mode::Classic => Mode::Chat,
                };
                this.set_mode(mode, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| this.toggle_theme(cx)))
            .on_action(cx.listener(|this, _: &NewConnection, window, cx| {
                this.open_connection_dialog(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenErDiagram, window, cx| {
                this.open_er_diagram(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSnippets, _, cx| {
                if this.mode == Mode::Classic {
                    this.toggle_snippets(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RefreshExplorer, _, cx| {
                this.refresh_explorer(cx);
            }))
            .child(self.render_toolbar(cx))
            .children(self.render_update_banner(cx))
            .children(self.render_export_banner(cx))
            .map(|window| match self.mode {
                _ if self.settings.is_some() => window.children(
                    self.settings
                        .as_ref()
                        .map(|page| self.render_settings(page, cx)),
                ),
                _ if self.is_first_run() => window.child(self.render_start(cx)),
                Mode::Chat => window.child(self.render_chat(_window, cx)),
                Mode::Classic => window
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_sidebar(cx))
                            .child(self.render_main(cx)),
                    )
                    .children(self.connection_list_card(cx))
                    .child(self.render_statusbar(cx)),
            })
    }
}

/// Accent colour `0xRRGGBB` parsed from a profile's `#rrggbb` value.
pub fn parse_hex_color(value: &str) -> u32 {
    let digits = value.trim().trim_start_matches('#');
    u32::from_str_radix(digits, 16).unwrap_or(0x8b8d98)
}
