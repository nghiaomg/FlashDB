//! Copying a block of result cells as text: CSV, JSON, `INSERT` statements or
//! an `IN (…)` list.

use crate::core::model::driver::Driver;
use crate::core::sql::quote::quote_ident;
use crate::core::sql::sql_builders::value_to_sql_literal;
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
    Insert,
    InList,
}

/// The text of a block: its column names, and the values of each row in the
/// same order. `target` is the table an `INSERT` writes to, already quoted.
pub fn block_text(
    format: Format,
    driver: Driver,
    target: &str,
    columns: &[String],
    rows: &[Vec<Value>],
) -> String {
    match format {
        Format::Csv => csv(columns, rows),
        Format::Json => json(columns, rows),
        Format::Insert => insert(driver, target, columns, rows),
        Format::InList => in_list(driver, rows),
    }
}

/// RFC 4180 quoting, with `\n` between lines: what spreadsheets and editors
/// paste back as cells. Text that starts like a formula gets the same guard as
/// a file export, since a spreadsheet would run it when the cells are pasted.
fn csv(columns: &[String], rows: &[Vec<Value>]) -> String {
    let cell = |value: &Value| -> String {
        let text = match value {
            Value::Null => return String::new(),
            Value::String(text) => crate::core::export::guard_formula(text).into_owned(),
            other => other.to_string(),
        };
        if text.contains(['"', ',', '\r', '\n']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text
        }
    };
    let header = columns
        .iter()
        .map(|name| cell(&Value::String(name.clone())))
        .collect::<Vec<_>>()
        .join(",");
    let mut lines = vec![header];
    lines.extend(
        rows.iter()
            .map(|row| row.iter().map(cell).collect::<Vec<_>>().join(",")),
    );
    lines.join("\n")
}

/// An array of objects keyed by column name, pretty-printed.
fn json(columns: &[String], rows: &[Vec<Value>]) -> String {
    let objects: Vec<Value> = rows
        .iter()
        .map(|row| {
            let object: Map<String, Value> =
                columns.iter().cloned().zip(row.iter().cloned()).collect();
            Value::Object(object)
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(objects)).unwrap_or_else(|_| "[]".to_string())
}

fn insert(driver: Driver, target: &str, columns: &[String], rows: &[Vec<Value>]) -> String {
    if rows.is_empty() || columns.is_empty() {
        return String::new();
    }
    let names = columns
        .iter()
        .map(|name| quote_ident(driver, name))
        .collect::<Vec<_>>()
        .join(", ");
    let values = rows
        .iter()
        .map(|row| {
            let literals = row
                .iter()
                .map(|value| value_to_sql_literal(driver, value, None))
                .collect::<Vec<_>>()
                .join(", ");
            format!("  ({literals})")
        })
        .collect::<Vec<_>>()
        .join(",\n");
    format!("INSERT INTO {target} ({names}) VALUES\n{values};")
}

/// The values of the first column, for `WHERE column IN (…)`.
fn in_list(driver: Driver, rows: &[Vec<Value>]) -> String {
    let literals: Vec<String> = rows
        .iter()
        .filter_map(|row| row.first())
        .map(|value| value_to_sql_literal(driver, value, None))
        .collect();
    if literals.is_empty() {
        return String::new();
    }
    format!("({})", literals.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn csv_quotes_only_what_needs_it() {
        let text = block_text(
            Format::Csv,
            Driver::Postgres,
            "",
            &names(&["id", "note"]),
            &[
                vec![json!(1), json!("plain")],
                vec![json!(2), json!("a, \"b\"\nc")],
                vec![json!(3), Value::Null],
            ],
        );
        assert_eq!(text, "id,note\n1,plain\n2,\"a, \"\"b\"\"\nc\"\n3,");
    }

    #[test]
    fn csv_guards_formulas_as_a_file_export_does() {
        let text = block_text(
            Format::Csv,
            Driver::Postgres,
            "",
            &names(&["v", "n"]),
            &[vec![json!("=1+1"), json!("=2")]],
        );
        // Every text cell is guarded, and a number is left alone.
        assert_eq!(text, "v,n\n'=1+1,'=2");
    }

    #[test]
    fn json_is_an_array_of_the_selected_columns() {
        let text = block_text(
            Format::Json,
            Driver::Postgres,
            "",
            &names(&["id", "tags"]),
            &[vec![json!(7), json!({"a": true})]],
        );
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, json!([{ "id": 7, "tags": { "a": true } }]));
    }

    #[test]
    fn insert_quotes_names_and_values_for_the_driver() {
        let text = block_text(
            Format::Insert,
            Driver::Postgres,
            "\"public\".\"orders\"",
            &names(&["id", "note"]),
            &[vec![json!(1), json!("it's")], vec![json!(2), Value::Null]],
        );
        assert_eq!(
            text,
            "INSERT INTO \"public\".\"orders\" (\"id\", \"note\") VALUES\n  (1, 'it''s'),\n  (2, NULL);"
        );
    }

    #[test]
    fn in_list_takes_the_first_column_only() {
        let text = block_text(
            Format::InList,
            Driver::Postgres,
            "",
            &names(&["id", "name"]),
            &[vec![json!(1), json!("x")], vec![json!(5), json!("y")]],
        );
        assert_eq!(text, "(1, 5)");
    }

    #[test]
    fn nothing_selected_copies_nothing_for_statements() {
        assert_eq!(
            block_text(Format::Insert, Driver::Postgres, "t", &[], &[]),
            ""
        );
        assert_eq!(
            block_text(Format::InList, Driver::Postgres, "", &names(&["a"]), &[]),
            ""
        );
    }
}
