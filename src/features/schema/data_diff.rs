//! Compares two row sets by primary key and writes the SQL turning the target
//! rows into the source rows. Port of `src/lib/dataDiff.ts`.

use crate::core::model::driver::Driver;
use crate::core::sql::dialect::{quote_ident, quote_qualified};
use crate::core::sql::sql_builders::value_to_sql_literal;
use crate::features::schema::schema_diff::Step;
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Row = Map<String, Value>;

#[derive(Clone, Debug, Default)]
pub struct DataDiff {
    pub steps: Vec<Step>,
    /// Message keys under `diff.`.
    pub warnings: Vec<&'static str>,
}

/// Milliseconds for ISO dates and timestamps, so `...Z` and `+00:00` match.
fn instant(text: &str) -> Option<i64> {
    let text = text.trim().replacen(' ', "T", 1);
    if let Ok(stamp) = DateTime::parse_from_rfc3339(&text) {
        return Some(stamp.timestamp_millis());
    }
    let plain = NaiveDateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })?;
    Some(plain.and_utc().timestamp_millis())
}

fn same(source: &Value, target: &Value) -> bool {
    match (source, target) {
        (Value::String(a), Value::String(b)) => {
            a == b || matches!((instant(a), instant(b)), (Some(x), Some(y)) if x == y)
        }
        // `1` and `1.0` are one number; big integers compare exactly.
        (Value::Number(a), Value::Number(b)) => {
            a == b || ((a.is_f64() || b.is_f64()) && a.as_f64() == b.as_f64())
        }
        _ => source == target,
    }
}

fn key_of(row: &Row, keys: &[String]) -> String {
    let values: Vec<&Value> = keys.iter().map(|key| &row[key.as_str()]).collect();
    serde_json::to_string(&values).unwrap_or_default()
}

/// `schema` may be empty. Rows only in `target` are deleted when
/// `include_deletes` is set. An error is a message key under `diff.`.
pub fn diff_rows(
    driver: Driver,
    schema: &str,
    table: &str,
    keys: &[String],
    source: &[Row],
    target: &[Row],
    include_deletes: bool,
) -> Result<DataDiff, &'static str> {
    if keys.is_empty() {
        return Err("keysRequired");
    }
    if table.is_empty() {
        return Err("tableRequired");
    }
    if source
        .iter()
        .chain(target)
        .any(|row| keys.iter().any(|key| !row.contains_key(key)))
    {
        return Err("missingKey");
    }
    let mut diff = DataDiff::default();
    let index = |rows: &[Row]| -> BTreeMap<String, Row> {
        rows.iter()
            .map(|row| (key_of(row, keys), row.clone()))
            .collect()
    };
    let source_rows = index(source);
    let target_rows = index(target);
    if source_rows.len() < source.len() || target_rows.len() < target.len() {
        diff.warnings.push("duplicateKey");
    }

    let target_name = if schema.is_empty() {
        quote_ident(driver, table)
    } else {
        quote_qualified(driver, schema, table)
    };
    let literal = |value: &Value| value_to_sql_literal(driver, value, None);
    let predicate = |row: &Row| {
        keys.iter()
            .map(|key| {
                let name = quote_ident(driver, key);
                match &row[key.as_str()] {
                    Value::Null => format!("{name} IS NULL"),
                    value => format!("{name} = {}", literal(value)),
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let columns: BTreeSet<&String> = source.iter().chain(target).flat_map(Row::keys).collect();

    let mut updates = Vec::new();
    for (key, row) in &source_rows {
        let Some(existing) = target_rows.get(key) else {
            let present: Vec<&&String> = columns
                .iter()
                .filter(|column| row.contains_key(column.as_str()))
                .collect();
            let names: Vec<String> = present.iter().map(|c| quote_ident(driver, c)).collect();
            let values: Vec<String> = present.iter().map(|c| literal(&row[c.as_str()])).collect();
            diff.steps.push(Step {
                sql: format!(
                    "INSERT INTO {target_name} ({}) VALUES ({});",
                    names.join(", "),
                    values.join(", ")
                ),
                destructive: false,
            });
            continue;
        };
        let changed: Vec<String> = columns
            .iter()
            .filter(|column| !keys.contains(column))
            .filter_map(|column| {
                let new = row.get(column.as_str()).unwrap_or(&Value::Null);
                let old = existing.get(column.as_str()).unwrap_or(&Value::Null);
                (!same(new, old))
                    .then(|| format!("{} = {}", quote_ident(driver, column), literal(new)))
            })
            .collect();
        if !changed.is_empty() {
            updates.push(Step {
                sql: format!(
                    "UPDATE {target_name} SET {} WHERE {};",
                    changed.join(", "),
                    predicate(row)
                ),
                destructive: false,
            });
        }
    }
    diff.steps.append(&mut updates);

    for (key, row) in &target_rows {
        if source_rows.contains_key(key) {
            continue;
        }
        if include_deletes {
            diff.steps.push(Step {
                sql: format!("DELETE FROM {target_name} WHERE {};", predicate(row)),
                destructive: true,
            });
        } else if !diff.warnings.contains(&"deletesSkipped") {
            diff.warnings.push("deletesSkipped");
        }
    }
    Ok(diff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(value: Value) -> Vec<Row> {
        serde_json::from_value(value).expect("rows")
    }

    #[test]
    fn inserts_updates_and_deletes_by_key() {
        let source = rows(json!([
            {"id": 1, "n": 1.0, "at": "2026-01-01T00:00:00Z"},
            {"id": 2, "n": 5},
            {"id": 3, "n": "it's"}
        ]));
        let target = rows(json!([
            {"id": 1, "n": 1, "at": "2026-01-01 00:00:00+00:00"},
            {"id": 2, "n": 4},
            {"id": 9, "n": 0}
        ]));
        let keys = ["id".to_string()];
        let diff = diff_rows(Driver::Postgres, "", "t", &keys, &source, &target, true).unwrap();
        let sql: Vec<&str> = diff.steps.iter().map(|step| step.sql.as_str()).collect();
        assert_eq!(
            sql,
            [
                r#"INSERT INTO "t" ("id", "n") VALUES (3, 'it''s');"#,
                r#"UPDATE "t" SET "n" = 5 WHERE "id" = 2;"#,
                r#"DELETE FROM "t" WHERE "id" = 9;"#,
            ]
        );
        let kept = diff_rows(Driver::Postgres, "", "t", &keys, &source, &target, false).unwrap();
        assert_eq!(kept.warnings, ["deletesSkipped"]);
    }

    #[test]
    fn refuses_rows_without_the_key() {
        let keys = ["id".to_string()];
        let bad = rows(json!([{"n": 1}]));
        assert_eq!(
            diff_rows(Driver::MySql, "", "t", &keys, &bad, &[], false).unwrap_err(),
            "missingKey"
        );
    }
}
