//! Persisted workspace records: snippets, query/delete/rename history, and UI
//! preferences. The JSON layout matches what the Electron/Tauri builds wrote,
//! so an existing settings file keeps working.

use crate::i18n::Language;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub sql: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryHistoryEntry {
    pub id: String,
    pub sql: String,
    pub ts: i64,
    pub connection_id: String,
    /// Kept when the history is trimmed or cleared.
    #[serde(default)]
    pub pinned: bool,
    /// The last run ended in an error.
    #[serde(default)]
    pub failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteHistoryEntry {
    pub id: String,
    pub schema: String,
    pub table: String,
    pub row: serde_json::Map<String, serde_json::Value>,
    pub primary_keys: Vec<String>,
    /// Column types of `row`, so a rollback can write each value back in its
    /// column's own syntax.
    #[serde(default)]
    pub fields: Vec<crate::backend::db::Field>,
    pub deleted_at: i64,
    pub connection_id: String,
    pub sql_used: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RenameKind {
    #[default]
    Table,
    Column,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameHistoryEntry {
    pub id: String,
    pub kind: RenameKind,
    pub schema: String,
    pub table: String,
    pub old_name: String,
    pub new_name: String,
    pub renamed_at: i64,
    /// Connection the rename was made on. Entries written by the Tauri build
    /// have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

impl ColorScheme {
    pub fn toggled(self) -> ColorScheme {
        match self {
            ColorScheme::Light => ColorScheme::Dark,
            ColorScheme::Dark => ColorScheme::Light,
        }
    }
}

/// Language as persisted in preferences (`"en"` / `"vi"`).
pub fn language_code(language: Language) -> &'static str {
    language.code()
}

pub fn language_from_code(code: &str) -> Language {
    Language::from_code(code)
}

/// Keep the most recent `limit` entries; `items` is already newest-first.
pub fn cap<T>(mut items: Vec<T>, limit: usize) -> Vec<T> {
    items.truncate(limit);
    items
}

pub const HISTORY_LIMIT: usize = 100;
pub const DEFAULT_SIDEBAR_WIDTH: u32 = 280;
pub const DEFAULT_SIDEBAR_HEIGHT: u32 = 220;

/// Milliseconds since the Unix epoch, used for history timestamps.
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Puts a run at the top: one entry per SQL text, a pin outliving reruns, and
/// only unpinned entries dropped past `limit`.
pub fn record_run(
    history: &mut Vec<QueryHistoryEntry>,
    mut entry: QueryHistoryEntry,
    limit: usize,
) {
    if let Some(index) = history.iter().position(|old| old.sql == entry.sql) {
        entry.pinned |= history.remove(index).pinned;
    }
    history.insert(0, entry);
    let mut over = history.len().saturating_sub(limit);
    for index in (1..history.len()).rev() {
        if over == 0 {
            break;
        }
        if !history[index].pinned {
            history.remove(index);
            over -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{QueryHistoryEntry, record_run};

    #[test]
    fn pins_survive_reruns_and_trimming() {
        let run = |sql: &str, pinned| QueryHistoryEntry {
            id: sql.to_string(),
            sql: sql.to_string(),
            ts: 0,
            connection_id: "c".to_string(),
            pinned,
            failed: false,
            duration_ms: None,
        };
        let mut history = Vec::new();
        record_run(&mut history, run("keep", true), 2);
        record_run(&mut history, run("a", false), 2);
        record_run(&mut history, run("b", false), 2);
        let texts: Vec<&str> = history.iter().map(|e| e.sql.as_str()).collect();
        assert_eq!(texts, ["b", "keep"]);
        record_run(&mut history, run("keep", false), 2);
        assert!(history[0].pinned);
    }
}
