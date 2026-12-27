//! What is kept of a working session between two runs of the app.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedTab {
    Query {
        connection: String,
        sql: String,
    },
    Table {
        connection: String,
        schema: String,
        table: String,
    },
    Diagram {
        connection: String,
    },
}

impl SavedTab {
    pub fn connection(&self) -> &str {
        match self {
            SavedTab::Query { connection, .. }
            | SavedTab::Table { connection, .. }
            | SavedTab::Diagram { connection } => connection,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSession {
    pub tabs: Vec<SavedTab>,
    /// Index into `tabs`.
    pub active: Option<usize>,
    pub connection: Option<String>,
}
