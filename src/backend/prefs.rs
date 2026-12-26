//! Typed access to the persisted settings file. Port of `src/lib/store.ts`:
//! the same dotted keys (`connections`, `preferences.queryHistory`, …) are
//! read and written through the JSON [`Store`].

use crate::backend::store::Store;
use crate::domain::activity::{self, Entry};
use crate::domain::chat::Conversation;
use crate::domain::llm::Config;
use crate::domain::profile::Profile;
use crate::domain::workspace::{
    ColorScheme, DEFAULT_SIDEBAR_HEIGHT, DEFAULT_SIDEBAR_WIDTH, DeleteHistoryEntry, HISTORY_LIMIT,
    QueryHistoryEntry, RenameHistoryEntry, Snippet, cap, language_code, language_from_code,
    now_millis, record_run,
};
use crate::i18n::Language;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Mutex;

fn load<T: DeserializeOwned>(store: &Store, key: &str) -> Option<T> {
    serde_json::from_value(store.get(key)).ok()
}

fn load_or_default<T: DeserializeOwned + Default>(store: &Store, key: &str) -> T {
    load(store, key).unwrap_or_default()
}

fn save<T: Serialize>(store: &Store, key: &str, value: &T) {
    if let Ok(json) = serde_json::to_value(value) {
        if let Err(error) = store.set(key, json) {
            eprintln!("failed to save {key}: {error}");
        }
    }
}

pub fn connections(store: &Store) -> Vec<Profile> {
    load_or_default(store, "connections")
}

pub fn set_connections(store: &Store, profiles: &[Profile]) {
    save(store, "connections", &profiles);
}

pub fn active_connection_id(store: &Store) -> Option<String> {
    load(store, "activeConnectionId")
}

pub fn set_active_connection_id(store: &Store, id: Option<&str>) {
    save(store, "activeConnectionId", &id);
}

pub fn query_history(store: &Store) -> Vec<QueryHistoryEntry> {
    load_or_default(store, "preferences.queryHistory")
}

/// Newest first, one entry per SQL text, at most [`HISTORY_LIMIT`] entries.
/// A statement that spells out a password is not kept.
pub fn push_query_history(store: &Store, entry: QueryHistoryEntry) {
    if activity::holds_password(&entry.sql) {
        return;
    }
    let mut history = query_history(store);
    record_run(&mut history, entry, HISTORY_LIMIT);
    save(store, "preferences.queryHistory", &history);
}

pub fn toggle_history_pin(store: &Store, id: &str) {
    let mut history = query_history(store);
    if let Some(entry) = history.iter_mut().find(|entry| entry.id == id) {
        entry.pinned = !entry.pinned;
        save(store, "preferences.queryHistory", &history);
    }
}

/// Removes every entry that is not pinned.
pub fn clear_query_history(store: &Store) {
    let mut history = query_history(store);
    history.retain(|entry| entry.pinned);
    save(store, "preferences.queryHistory", &history);
}

pub fn delete_query_history(store: &Store, id: &str) {
    let mut history = query_history(store);
    history.retain(|entry| entry.id != id);
    save(store, "preferences.queryHistory", &history);
}

/// What was run, newest first.
pub fn activity(store: &Store) -> Vec<Entry> {
    load_or_default(store, "preferences.activityLog")
}

pub fn push_activity(store: &Store, entry: Entry) {
    // Queries finish on several threads; the list is read and written whole.
    static WRITING: Mutex<()> = Mutex::new(());
    let _guard = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut log = activity(store);
    log.insert(0, entry);
    log.truncate(activity::LIMIT);
    save(store, "preferences.activityLog", &log);
}

pub fn clear_activity(store: &Store) {
    save(store, "preferences.activityLog", &Vec::<Entry>::new());
}

pub fn snippets(store: &Store) -> Vec<Snippet> {
    load_or_default(store, "snippets")
}

/// Inserts a new snippet at the top, or replaces the one with the same id.
/// Stamps `updated_at` and returns the full list.
pub fn upsert_snippet(store: &Store, mut snippet: Snippet) -> Vec<Snippet> {
    snippet.updated_at = now_millis();
    let mut list = snippets(store);
    match list.iter().position(|existing| existing.id == snippet.id) {
        Some(index) => list[index] = snippet,
        None => list.insert(0, snippet),
    }
    save(store, "snippets", &list);
    list
}

pub fn delete_snippet(store: &Store, id: &str) -> Vec<Snippet> {
    let mut list = snippets(store);
    list.retain(|snippet| snippet.id != id);
    save(store, "snippets", &list);
    list
}

pub fn theme(store: &Store) -> ColorScheme {
    load_or_default(store, "preferences.theme")
}

pub fn set_theme(store: &Store, theme: ColorScheme) {
    save(store, "preferences.theme", &theme);
}

pub fn language(store: &Store) -> Language {
    match store.get("preferences.language") {
        Value::String(code) => language_from_code(&code),
        _ => language_from_code("en"),
    }
}

pub fn set_language(store: &Store, language: Language) {
    save(store, "preferences.language", &language_code(language));
}

pub fn delete_history(store: &Store) -> Vec<DeleteHistoryEntry> {
    load_or_default(store, "preferences.deleteHistory")
}

pub fn push_delete_history(store: &Store, entry: DeleteHistoryEntry) {
    let mut history = delete_history(store);
    history.insert(0, entry);
    save(
        store,
        "preferences.deleteHistory",
        &cap(history, HISTORY_LIMIT),
    );
}

pub fn delete_delete_history(store: &Store, id: &str) {
    let mut history = delete_history(store);
    history.retain(|entry| entry.id != id);
    save(store, "preferences.deleteHistory", &history);
}

pub fn delete_rename_history(store: &Store, id: &str) {
    let mut history = rename_history(store);
    history.retain(|entry| entry.id != id);
    save(store, "preferences.renameHistory", &history);
}

pub fn rename_history(store: &Store) -> Vec<RenameHistoryEntry> {
    load_or_default(store, "preferences.renameHistory")
}

pub fn push_rename_history(store: &Store, entry: RenameHistoryEntry) {
    let mut history = rename_history(store);
    history.insert(0, entry);
    save(
        store,
        "preferences.renameHistory",
        &cap(history, HISTORY_LIMIT),
    );
}

pub fn sidebar_width(store: &Store) -> u32 {
    load(store, "preferences.sidebarWidth").unwrap_or(DEFAULT_SIDEBAR_WIDTH)
}

pub fn set_sidebar_width(store: &Store, width: u32) {
    save(store, "preferences.sidebarWidth", &width);
}

pub fn sidebar_height(store: &Store) -> u32 {
    load(store, "preferences.sidebarHeight").unwrap_or(DEFAULT_SIDEBAR_HEIGHT)
}

pub fn set_sidebar_height(store: &Store, height: u32) {
    save(store, "preferences.sidebarHeight", &height);
}

pub fn llm(store: &Store) -> Config {
    load_or_default(store, "preferences.llm")
}

pub fn set_llm(store: &Store, config: &Config) {
    save(store, "preferences.llm", config);
}

pub fn chats(store: &Store) -> Vec<Conversation> {
    load_or_default(store, "chats")
}

pub fn set_chats(store: &Store, chats: &[Conversation]) {
    save(store, "chats", &chats);
}

pub fn flag(store: &Store, key: &str) -> bool {
    load_or_default(store, key)
}

pub fn set_flag(store: &Store, key: &str, on: bool) {
    save(store, key, &on);
}
