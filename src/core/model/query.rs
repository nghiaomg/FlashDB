//! What a statement returns, whichever engine ran it.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(rename = "dataTypeID")]
    pub data_type_id: i32,
}

#[derive(Debug, Clone, Default)]
pub struct QueryOutput {
    pub fields: Vec<Field>,
    pub rows: Vec<Map<String, Value>>,
    pub affected: u64,
    pub command: String,
}

impl QueryOutput {
    pub fn last_row_output(outputs: Vec<QueryOutput>) -> QueryOutput {
        let mut fallback = QueryOutput::default();
        let mut found: Option<QueryOutput> = None;
        for out in outputs {
            if !out.fields.is_empty() || !out.rows.is_empty() {
                found = Some(out.clone());
            }
            fallback = out;
        }
        found.unwrap_or(fallback)
    }
}
