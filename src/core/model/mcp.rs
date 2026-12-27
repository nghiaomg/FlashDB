//! What MCP apps, such as Claude or Cursor, may use of the saved connections.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct McpAccess {
    /// The profiles shared with MCP apps; none until the user picks them.
    pub connections: Vec<String>,
    /// Whether the apps get the values of result rows, not just the columns.
    pub share_rows: bool,
}
