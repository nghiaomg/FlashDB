//! The statements that put the rows of a backup back.
//!
//! An update is undone by writing each row's old values back, found by its
//! primary key. A delete is undone by inserting the rows again, many to a
//! statement. Rows are turned into statements a batch at a time, so the whole
//! backup is never held in memory.

use super::{Entry, Kind};
use crate::core::model::driver::Driver;
use crate::core::sql::quote::{quote_ident, quote_qualified, string_literal};
use serde_json::{Map, Value};

/// Rows inserted by one statement, for a restored delete.
pub const INSERT_BATCH: usize = 500;

/// The table, as the statements write it.
fn table_name(driver: Driver, entry: &Entry) -> String {
    match &entry.schema {
        Some(schema) => quote_qualified(driver, &[schema.as_str(), entry.table.as_str()]),
        None => quote_ident(driver, &entry.table),
    }
}

fn literal(driver: Driver, value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => string_literal(driver, text),
        other => string_literal(driver, &other.to_string()),
    }
}

/// The condition that picks the row an update is undone on.
fn key_condition(
    driver: Driver,
    entry: &Entry,
    row: &Map<String, Value>,
) -> Result<String, String> {
    let mut parts = Vec::new();
    for key in &entry.primary_key {
        let value = row
            .get(key)
            .ok_or_else(|| format!("The backup has no value for the key column {key}"))?;
        let column = quote_ident(driver, key);
        parts.push(match value {
            Value::Null => format!("{column} IS NULL"),
            other => format!("{column} = {}", literal(driver, other)),
        });
    }
    Ok(parts.join(" AND "))
}

/// Whether an update's restore sets `column` back. Only the columns the
/// statement assigned are set, so that later changes to other columns survive.
/// A backup without the list sets every column, as it always did.
fn restores(entry: &Entry, column: &str) -> bool {
    entry.changed.is_empty() || entry.changed.iter().any(|c| c.eq_ignore_ascii_case(column))
}

/// The statements that undo one batch of backed-up rows, in order. A delete
/// gives one `INSERT` for the batch; an update gives one `UPDATE` per row.
pub fn statements(
    driver: Driver,
    entry: &Entry,
    rows: &[Map<String, Value>],
) -> Result<Vec<String>, String> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let table = table_name(driver, entry);
    match entry.kind {
        Kind::Delete => {
            let columns: Vec<&String> = rows[0].keys().collect();
            let names: Vec<String> = columns
                .iter()
                .map(|name| quote_ident(driver, name))
                .collect();
            let mut tuples = Vec::with_capacity(rows.len());
            for row in rows {
                let values: Vec<String> = columns
                    .iter()
                    .map(|name| literal(driver, row.get(*name).unwrap_or(&Value::Null)))
                    .collect();
                tuples.push(format!("({})", values.join(", ")));
            }
            Ok(vec![format!(
                "INSERT INTO {table} ({}) VALUES {}",
                names.join(", "),
                tuples.join(", ")
            )])
        }
        Kind::Update => {
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let sets: Vec<String> = row
                    .iter()
                    .filter(|(name, _)| !entry.primary_key.contains(name) && restores(entry, name))
                    .map(|(name, value)| {
                        format!("{} = {}", quote_ident(driver, name), literal(driver, value))
                    })
                    .collect();
                if sets.is_empty() {
                    continue;
                }
                out.push(format!(
                    "UPDATE {table} SET {} WHERE {}",
                    sets.join(", "),
                    key_condition(driver, entry, row)?
                ));
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::backup::{Entry, Kind};
    use serde_json::json;

    fn entry(kind: Kind, key: &[&str]) -> Entry {
        Entry {
            id: "1".into(),
            connection_id: "c".into(),
            driver: Driver::Postgres,
            sql: String::new(),
            kind,
            database: "shop".into(),
            schema: Some("public".into()),
            table: "orders".into(),
            primary_key: key.iter().map(|k| k.to_string()).collect(),
            changed: Vec::new(),
            rows: 0,
            bytes: 0,
            created_ms: 0,
            restored: false,
        }
    }

    #[test]
    fn an_update_sets_back_only_the_columns_it_assigned() {
        let mut only_status = entry(Kind::Update, &["id"]);
        only_status.changed = vec!["STATUS".into()];
        let rows = vec![row(json!({"id": 1, "status": "open", "note": "x"}))];
        let sql = statements(Driver::Postgres, &only_status, &rows).unwrap();
        assert_eq!(
            sql,
            [r#"UPDATE "public"."orders" SET "status" = 'open' WHERE "id" = 1"#]
        );
    }

    fn row(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn an_update_is_undone_row_by_row_on_its_key() {
        let rows = vec![
            row(json!({"id": 1, "status": "open", "note": null})),
            row(json!({"id": 2, "status": "it's shut", "note": "x"})),
        ];
        let sql = statements(Driver::Postgres, &entry(Kind::Update, &["id"]), &rows).unwrap();
        assert_eq!(
            sql,
            [
                r#"UPDATE "public"."orders" SET "status" = 'open', "note" = NULL WHERE "id" = 1"#,
                r#"UPDATE "public"."orders" SET "status" = 'it''s shut', "note" = 'x' WHERE "id" = 2"#,
            ]
        );
    }

    #[test]
    fn a_composite_key_and_a_null_key_part_are_matched() {
        let rows = vec![row(json!({"a": 1, "b": null, "v": true}))];
        let sql = statements(Driver::MySql, &entry(Kind::Update, &["a", "b"]), &rows).unwrap();
        assert_eq!(
            sql,
            ["UPDATE `public`.`orders` SET `v` = TRUE WHERE `a` = 1 AND `b` IS NULL"]
        );
    }

    #[test]
    fn a_delete_is_inserted_many_rows_to_a_statement() {
        let rows = vec![
            row(json!({"id": 1, "total": 9.5})),
            row(json!({"id": 2, "total": "12.00"})),
        ];
        let sql = statements(Driver::Postgres, &entry(Kind::Delete, &[]), &rows).unwrap();
        assert_eq!(
            sql,
            [r#"INSERT INTO "public"."orders" ("id", "total") VALUES (1, 9.5), (2, '12.00')"#]
        );
    }

    #[test]
    fn an_empty_batch_makes_no_statement() {
        assert!(
            statements(Driver::Postgres, &entry(Kind::Delete, &[]), &[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_update_without_its_key_column_is_refused() {
        let rows = vec![row(json!({"status": "open"}))];
        assert!(statements(Driver::Postgres, &entry(Kind::Update, &["id"]), &rows).is_err());
    }
}
