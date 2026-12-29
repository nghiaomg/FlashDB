//! Typed access to the persisted settings file. Port of `src/lib/store.ts`:
//! the same dotted keys (`connections`, `preferences.queryHistory`, …) are
//! read and written through the JSON [`Store`].

use crate::core::backup;
use crate::core::llm::Config;
use crate::core::model::activity::{self, Entry};
use crate::core::model::ai_access::AiAccess;
use crate::core::model::conversation::Conversation;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::mcp::McpAccess;
use crate::core::model::profile::Profile;
use crate::core::model::session::SavedSession;
use crate::core::model::theme as palettes;
use crate::core::model::workspace::{
    DeleteHistoryEntry, HISTORY_LIMIT, QueryHistoryEntry, RenameHistoryEntry, Snippet, cap,
    language_code, language_from_code, now_millis, record_run,
};
use crate::core::storage::store::Store;
use crate::core::storage::vault::MARK;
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
    if let Ok(json) = serde_json::to_value(value)
        && let Err(error) = store.set(key, json)
    {
        eprintln!("failed to save {key}: {error}");
    }
}

/// The fields of a connection that are secrets, by their name in the vault.
fn secret_fields(config: &mut ConnectionConfig) -> [(&'static str, &mut String); 3] {
    [
        ("password", &mut config.password),
        ("sshPassword", &mut config.ssh_password),
        ("sshPassphrase", &mut config.ssh_passphrase),
    ]
}

const LLM_KEY: &str = "llm/apiKey";

/// The warning of the last secret the keychain refused, until a screen takes it
/// with [`take_storage_notice`] to show the user.
static STORAGE_NOTICE: Mutex<Option<String>> = Mutex::new(None);

fn keep_notice(warning: Option<String>) {
    if let Some(warning) = warning {
        *STORAGE_NOTICE
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(warning);
    }
}

/// The warning left by a save that the system keychain refused, given once. A
/// secret it refused stays in the settings file in plain text. The status line
/// must call this after a save; until it does, the allow below applies.
pub fn take_storage_notice() -> Option<String> {
    STORAGE_NOTICE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
}

fn secret_key(id: &str, field: &str) -> String {
    format!("conn/{id}/{field}")
}

pub fn connections(store: &Store) -> Vec<Profile> {
    let mut profiles: Vec<Profile> = load_or_default(store, "connections");
    if let Some(vault) = store.vault() {
        for profile in &mut profiles {
            let id = profile.config.id.clone();
            for (field, value) in secret_fields(&mut profile.config) {
                vault.reveal(&secret_key(&id, field), value);
            }
        }
    }
    profiles
}

pub fn set_connections(store: &Store, profiles: &[Profile]) {
    let mut profiles = profiles.to_vec();
    if let Some(vault) = store.vault() {
        let mut stored: Vec<Profile> = load_or_default(store, "connections");
        for profile in &mut profiles {
            let id = profile.config.id.clone();
            let mut before = stored
                .iter()
                .find(|item| item.config.id == id)
                .map(|item| item.config.clone())
                .unwrap_or_default();
            let before = secret_fields(&mut before).map(|(_, value)| value.clone());
            for ((field, value), before) in
                secret_fields(&mut profile.config).into_iter().zip(before)
            {
                keep_notice(vault.conceal(&secret_key(&id, field), value, &before));
            }
        }
        // Deleted connections take their secrets with them.
        stored.retain(|item| profiles.iter().all(|p| p.config.id != item.config.id));
        for mut gone in stored {
            let id = gone.config.id.clone();
            for (field, value) in secret_fields(&mut gone.config) {
                if value == MARK {
                    vault.forget(&secret_key(&id, field));
                }
            }
        }
    }
    save(store, "connections", &profiles);
}

/// Moves the secrets an earlier version left in the file into the vault.
pub fn migrate_secrets(store: &Store) {
    if store.vault().is_some() {
        set_connections(store, &connections(store));
        set_llm(store, &llm(store));
    }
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

/// The chosen theme's id; an old or unknown value gives the default.
/// The text size in pixels, between 12 and 20. Fifteen by default.
pub fn font_size(store: &Store) -> f32 {
    match store.get("preferences.fontSize") {
        Value::Number(size) => size.as_f64().unwrap_or(15.0).clamp(12.0, 20.0) as f32,
        _ => 15.0,
    }
}

pub fn set_font_size(store: &Store, size: f32) {
    save(store, "preferences.fontSize", &serde_json::json!(size));
}

pub fn theme(store: &Store) -> String {
    match store.get("preferences.theme") {
        Value::String(id) => palettes::known(&id).to_string(),
        _ => palettes::DEFAULT.to_string(),
    }
}

pub fn set_theme(store: &Store, id: &str) {
    save(store, "preferences.theme", &id);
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

/// How many backups are kept; the oldest go, and their files with them.
pub const BACKUP_LIMIT: usize = 200;

/// The backup list as stored. An entry that cannot be read is kept as it is,
/// so that saving the list never drops it.
fn backup_values(store: &Store) -> Result<Vec<Value>, String> {
    match store.get("preferences.backups") {
        Value::Null => Ok(Vec::new()),
        Value::Array(values) => Ok(values),
        _ => Err("The backup list in the settings file can't be read, so nothing can be backed up until it is fixed".to_string()),
    }
}

fn read_backup(value: &Value) -> Option<backup::Entry> {
    serde_json::from_value(value.clone()).ok()
}

/// Serialises every write to the backup list, which is read and written whole.
fn backups_writing() -> std::sync::MutexGuard<'static, ()> {
    static WRITING: Mutex<()> = Mutex::new(());
    WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The backups taken before writes, newest first. Their rows are in files.
/// An entry that cannot be read is skipped.
pub fn backups(store: &Store) -> Vec<backup::Entry> {
    let values = backup_values(store).unwrap_or_default();
    let unreadable = values
        .iter()
        .filter(|value| read_backup(value).is_none())
        .count();
    if unreadable > 0 {
        eprintln!("{unreadable} backup entries can't be read and are skipped");
    }
    values.iter().filter_map(read_backup).collect()
}

/// Records a backup and returns the older ones it pushed out, so that their
/// files can go too. Nothing is recorded when this fails.
pub fn push_backup(store: &Store, entry: backup::Entry) -> Result<Vec<backup::Entry>, String> {
    let _guard = backups_writing();
    let mut values = backup_values(store)?;
    let new = serde_json::to_value(&entry).map_err(|error| error.to_string())?;
    values.insert(0, new);
    let readable: Vec<usize> = values
        .iter()
        .enumerate()
        .filter(|(_, value)| read_backup(value).is_some())
        .map(|(index, _)| index)
        .collect();
    let mut dropped = Vec::new();
    for index in readable.into_iter().skip(BACKUP_LIMIT).rev() {
        dropped.extend(read_backup(&values.remove(index)));
    }
    store.set("preferences.backups", Value::Array(values))?;
    Ok(dropped)
}

pub fn remove_backup(store: &Store, id: &str) -> Result<(), String> {
    let _guard = backups_writing();
    let mut values = backup_values(store)?;
    values.retain(|value| read_backup(value).is_none_or(|entry| entry.id != id));
    store.set("preferences.backups", Value::Array(values))
}

/// Marks a backup as restored, so that it is not restored a second time. Fails
/// when it already is. Undo it with [`release_restore`] if the restore fails.
pub fn claim_restore(store: &Store, id: &str) -> Result<(), String> {
    set_restored(store, id, true)
}

pub fn release_restore(store: &Store, id: &str) -> Result<(), String> {
    set_restored(store, id, false)
}

fn set_restored(store: &Store, id: &str, restored: bool) -> Result<(), String> {
    let _guard = backups_writing();
    let mut values = backup_values(store)?;
    let value = values
        .iter_mut()
        .find(|value| read_backup(value).is_some_and(|entry| entry.id == id))
        .ok_or("That backup is gone")?;
    if restored && read_backup(value).is_some_and(|entry| entry.restored) {
        return Err("That backup has already been restored".to_string());
    }
    value["restored"] = Value::Bool(restored);
    store.set("preferences.backups", Value::Array(values))
}

pub fn delete_history(store: &Store) -> Vec<DeleteHistoryEntry> {
    load_or_default(store, "preferences.deleteHistory")
}

/// Newest first. A deleted row that holds a password is not kept, as with the
/// query history: its values are written to the settings file as they are.
pub fn push_delete_history(store: &Store, entry: DeleteHistoryEntry) {
    let names_password = entry
        .row
        .keys()
        .any(|name| activity::holds_password(&format!("{name} = 'x'")));
    if names_password || activity::holds_password(&entry.sql_used) {
        return;
    }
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

pub fn mcp(store: &Store) -> McpAccess {
    load_or_default(store, "preferences.mcp")
}

pub fn set_mcp(store: &Store, access: &McpAccess) {
    save(store, "preferences.mcp", access);
}

pub fn llm(store: &Store) -> Config {
    let mut config: Config = load_or_default(store, "preferences.llm");
    if let Some(vault) = store.vault() {
        vault.reveal(LLM_KEY, &mut config.api_key);
    }
    config
}

pub fn set_llm(store: &Store, config: &Config) {
    let mut config = config.clone();
    if let Some(vault) = store.vault() {
        let stored: Config = load_or_default(store, "preferences.llm");
        keep_notice(vault.conceal(LLM_KEY, &mut config.api_key, &stored.api_key));
    }
    save(store, "preferences.llm", &config);
}

pub fn chats(store: &Store) -> Vec<Conversation> {
    load_or_default(store, "chats")
}

pub fn set_chats(store: &Store, chats: &[Conversation]) {
    save(store, "chats", &chats);
}

/// The tables pinned to the top of the chat's table list, by connection id,
/// each as "schema.table".
pub fn pinned_tables(store: &Store) -> std::collections::HashMap<String, Vec<String>> {
    load_or_default(store, "preferences.pinnedTables")
}

pub fn set_pinned_tables(store: &Store, pins: &std::collections::HashMap<String, Vec<String>>) {
    save(store, "preferences.pinnedTables", pins);
}

pub fn session(store: &Store) -> SavedSession {
    load_or_default(store, "preferences.session")
}

pub fn set_session(store: &Store, session: &SavedSession) {
    save(store, "preferences.session", session);
}

pub fn flag(store: &Store, key: &str) -> bool {
    load_or_default(store, key)
}

pub fn set_flag(store: &Store, key: &str, on: bool) {
    save(store, key, &on);
}

/// The chat's access for the AI. Before it was one setting, the auto-run flag
/// alone said that reads may run unasked, and that is kept.
pub fn chat_access(store: &Store) -> AiAccess {
    match store.get("preferences.chatAccess") {
        Value::String(key) => AiAccess::from_key(&key).unwrap_or_default(),
        _ if flag(store, "preferences.chatAutoRun") => AiAccess::Reads,
        _ => AiAccess::default(),
    }
}

pub fn set_chat_access(store: &Store, access: AiAccess) {
    save(store, "preferences.chatAccess", &access.key());
}

/// Whether the app opens in Classic mode. It does until the user picks Chat,
/// and that choice is kept.
pub fn classic_mode(store: &Store) -> bool {
    match store.get("preferences.classicMode") {
        Value::Bool(on) => on,
        _ => true,
    }
}

#[cfg(test)]
mod secret_tests {
    use super::*;
    use crate::core::storage::vault::tests::MemoryVault;
    use std::sync::atomic::Ordering;

    fn profile(id: &str, password: &str) -> Profile {
        let mut profile = Profile::default();
        profile.config.id = id.into();
        profile.config.password = password.into();
        profile
    }

    #[test]
    fn secrets_live_in_the_vault_not_in_the_file() {
        let path = std::env::temp_dir().join(format!("flashdb-vault-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // A file written by an earlier version.
        set_connections(
            &Store::open(path.clone()).unwrap(),
            &[profile("a", "hunter2")],
        );
        let vault = MemoryVault::default();
        let open = || {
            Store::open(path.clone())
                .unwrap()
                .with_vault(Box::new(vault.clone()))
        };
        let file = || std::fs::read_to_string(&path).unwrap();

        migrate_secrets(&open());
        assert!(!file().contains("hunter2"), "{}", file());
        assert_eq!(connections(&open())[0].config.password, "hunter2");

        let mut key = llm(&open());
        key.api_key = "sk-test-123".into();
        set_llm(&open(), &key);
        assert!(!file().contains("sk-test-123"));
        assert_eq!(llm(&open()).api_key, "sk-test-123");

        // A locked keychain must not cost the saved password.
        vault.broken.store(true, Ordering::Relaxed);
        let store = open();
        let loaded = connections(&store);
        assert_eq!(loaded[0].config.password, MARK);
        set_connections(&store, &loaded);
        vault.broken.store(false, Ordering::Relaxed);
        assert_eq!(connections(&open())[0].config.password, "hunter2");

        // A refused keychain is reported, and the secret kept in the file.
        vault.broken.store(true, Ordering::Relaxed);
        let mut key = llm(&open());
        key.api_key = "sk-locked-456".into();
        set_llm(&open(), &key);
        vault.broken.store(false, Ordering::Relaxed);
        assert!(file().contains("sk-locked-456"));
        assert!(take_storage_notice().is_some_and(|text| text.contains("plain text")));
        assert!(take_storage_notice().is_none());

        // Deleting the connection deletes its secret.
        set_connections(&open(), &[]);
        assert_eq!(vault.entries.lock().unwrap().len(), 1);
        let _ = std::fs::remove_file(path);
    }
}
