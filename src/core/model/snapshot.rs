//! The tables of a SQL database: columns, keys, indexes and row estimates.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignKey {
    pub column: String,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_column: String,
}

#[derive(Clone, Debug, Default)]
pub struct TableInfo {
    pub schema: String,
    pub name: String,
    /// `(name, data type)` in table order.
    pub columns: Vec<(String, String)>,
    pub primary_key: Vec<String>,
    /// The first column of every index.
    pub indexed: Vec<String>,
    pub foreign_keys: Vec<ForeignKey>,
    /// The engine's estimate; `None` when the table was never analyzed.
    pub rows: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Snapshot {
    pub tables: Vec<TableInfo>,
    /// Set when there were more tables than asked for.
    pub truncated: bool,
}
