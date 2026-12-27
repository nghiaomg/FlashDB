//! SQL pretty-printing. Port of `src/lib/sqlFormat.ts`, which wrapped the
//! `sql-formatter` package; the Rust port uses the `sqlformat` crate, so the
//! exact line breaks differ slightly from the previous output.

use sqlformat::{FormatOptions, Indent, QueryParams, format};

/// Formats SQL text with the house style (upper-case keywords, two-space
/// indent, two blank lines between statements). Returns the input unchanged
/// when it is blank.
pub fn format_sql(input: &str) -> String {
    if input.trim().is_empty() {
        return input.to_string();
    }
    let options = FormatOptions {
        indent: Indent::Spaces(2),
        uppercase: Some(true),
        lines_between_queries: 2,
        ..FormatOptions::default()
    };
    format(input, &QueryParams::None, &options)
}
