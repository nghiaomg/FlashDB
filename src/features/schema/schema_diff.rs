//! Compares two schema descriptions and writes the SQL turning the first into
//! the second. Port of `src/lib/schemaDiff.ts`.

use crate::core::model::driver::Driver;
use crate::core::sql::dialect::{quote_ident, quote_qualified, string_literal};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: Option<bool>,
    pub is_pk: bool,
    pub default_value: Option<Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DiffTable {
    pub schema: String,
    pub name: String,
    pub columns: Vec<DiffColumn>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub sql: String,
    pub destructive: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SchemaDiff {
    pub steps: Vec<Step>,
    /// Message keys under `diff.`, without duplicates.
    pub warnings: Vec<&'static str>,
}

/// `name`, `name(10)`, `name(10, 2)`, each optionally followed by `[]`.
fn safe_type(raw: &str) -> bool {
    let raw = raw.trim().trim_end_matches("[]");
    let (base, arguments) = match raw.split_once('(') {
        Some((base, rest)) => match rest.strip_suffix(')') {
            Some(arguments) => (base.trim_end(), Some(arguments)),
            None => return false,
        },
        None => (raw, None),
    };
    base.starts_with(|c: char| c.is_ascii_alphabetic())
        && base
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
        && arguments.is_none_or(|arguments| {
            arguments.split(',').count() <= 2
                && arguments
                    .split(',')
                    .all(|n| !n.trim().is_empty() && n.trim().bytes().all(|b| b.is_ascii_digit()))
        })
}

/// One spelling for each type, so `int4` and `integer` compare equal.
fn normalize_type(raw: &str) -> String {
    let raw = raw.trim().to_lowercase().replace(", ", ",");
    let (body, array) = match raw.strip_suffix("[]") {
        Some(body) => (body, "[]"),
        None => (raw.as_str(), ""),
    };
    let at = body.find('(').unwrap_or(body.len());
    let (base, arguments) = body.split_at(at);
    let base = match base.trim() {
        "int4" => "integer",
        "int2" => "smallint",
        "int8" => "bigint",
        "bool" => "boolean",
        "float4" => "real",
        "float8" => "double precision",
        "decimal" => "numeric",
        "character varying" => "varchar",
        "timestamp without time zone" => "timestamp",
        "timestamp with time zone" => "timestamptz",
        other => other,
    };
    format!("{base}{arguments}{array}")
}

fn default_key(value: &Option<Value>) -> Option<String> {
    let text = match value {
        None | Some(Value::Null) => return None,
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    };
    let text = text.trim().to_lowercase();
    (!text.is_empty()).then_some(text)
}

fn default_literal(driver: Driver, value: &Value) -> String {
    let raw = match value {
        Value::String(text) => text.trim().to_string(),
        other => other.to_string(),
    };
    let number = {
        let digits = raw.strip_prefix('-').unwrap_or(&raw);
        !digits.is_empty()
            && digits
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            && digits.split('.').count() <= 2
    };
    let keyword = ["true", "false", "null"]
        .iter()
        .any(|word| raw.eq_ignore_ascii_case(word));
    let call = raw.strip_suffix("()").is_some_and(|name| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    });
    if keyword {
        raw.to_uppercase()
    } else if number || call {
        raw
    } else {
        string_literal(driver, &raw)
    }
}

struct Writer {
    driver: Driver,
    diff: SchemaDiff,
}

impl Writer {
    fn warn(&mut self, key: &'static str) {
        if !self.diff.warnings.contains(&key) {
            self.diff.warnings.push(key);
        }
    }

    fn push(&mut self, sql: String, destructive: bool) {
        self.diff.steps.push(Step { sql, destructive });
    }

    fn column_type(&mut self, raw: &str) -> String {
        if safe_type(raw) {
            raw.trim().to_string()
        } else {
            self.warn("unknownType");
            "text".to_string()
        }
    }

    fn target(&self, table: &DiffTable) -> String {
        if table.schema.is_empty() {
            quote_ident(self.driver, &table.name)
        } else {
            quote_qualified(self.driver, &table.schema, &table.name)
        }
    }

    fn default_clause(&self, column: &DiffColumn) -> String {
        match (&column.default_value, default_key(&column.default_value)) {
            (Some(value), Some(_)) => format!(" DEFAULT {}", default_literal(self.driver, value)),
            _ => String::new(),
        }
    }

    fn create_table(&mut self, table: &DiffTable) {
        let mut parts = Vec::new();
        for column in &table.columns {
            let kind = self.column_type(&column.data_type);
            let not_null = if column.nullable == Some(false) {
                " NOT NULL"
            } else {
                ""
            };
            parts.push(format!(
                "{} {kind}{not_null}",
                quote_ident(self.driver, &column.name)
            ));
        }
        let keys: Vec<String> = table
            .columns
            .iter()
            .filter(|column| column.is_pk)
            .map(|column| quote_ident(self.driver, &column.name))
            .collect();
        if !keys.is_empty() {
            parts.push(format!("PRIMARY KEY ({})", keys.join(", ")));
        }
        let sql = format!(
            "CREATE TABLE {} ({});",
            self.target(table),
            parts.join(", ")
        );
        self.push(sql, false);
    }

    fn add_column(&mut self, table: &DiffTable, column: &DiffColumn) {
        let kind = self.column_type(&column.data_type);
        let not_null = if column.nullable == Some(false) {
            " NOT NULL"
        } else {
            ""
        };
        let sql = format!(
            "ALTER TABLE {} ADD COLUMN {} {kind}{not_null}{};",
            self.target(table),
            quote_ident(self.driver, &column.name),
            self.default_clause(column),
        );
        self.push(sql, false);
    }

    fn alter_column(&mut self, table: &DiffTable, before: &DiffColumn, after: &DiffColumn) {
        let typed = normalize_type(&before.data_type) != normalize_type(&after.data_type);
        let required = after.nullable == Some(false);
        let nullability = (before.nullable == Some(false)) != required;
        let defaulted = default_key(&before.default_value) != default_key(&after.default_value);
        if !(typed || nullability || defaulted) {
            return;
        }
        let target = self.target(table);
        let name = quote_ident(self.driver, &after.name);
        // MySQL restates the whole column in one clause.
        if self.driver == Driver::MySql {
            let kind = self.column_type(&after.data_type);
            let null = if required { " NOT NULL" } else { " NULL" };
            let default = self.default_clause(after);
            self.push(
                format!("ALTER TABLE {target} MODIFY COLUMN {name} {kind}{null}{default};"),
                false,
            );
            return;
        }
        let alter = format!("ALTER TABLE {target} ALTER COLUMN {name}");
        if typed {
            let kind = self.column_type(&after.data_type);
            self.push(format!("{alter} TYPE {kind};"), false);
        }
        if nullability {
            let verb = if required { "SET" } else { "DROP" };
            self.push(format!("{alter} {verb} NOT NULL;"), false);
        }
        if defaulted {
            let clause = self.default_clause(after);
            let sql = if clause.is_empty() {
                format!("{alter} DROP DEFAULT;")
            } else {
                format!("{alter} SET{clause};")
            };
            self.push(sql, false);
        }
    }
}

fn by_key(tables: &[DiffTable]) -> BTreeMap<(String, String), &DiffTable> {
    tables
        .iter()
        .map(|table| {
            let key = (
                table.schema.trim().to_string(),
                table.name.trim().to_string(),
            );
            (key, table)
        })
        .collect()
}

/// The statements turning `source` into `target`. Tables and columns only in
/// `source` are dropped when `include_drops` is set.
pub fn diff_schemas(
    driver: Driver,
    source: &[DiffTable],
    target: &[DiffTable],
    include_drops: bool,
) -> SchemaDiff {
    let mut writer = Writer {
        driver,
        diff: SchemaDiff::default(),
    };
    if source.is_empty() {
        writer.warn("emptySource");
    }
    if target.is_empty() {
        writer.warn("emptyTarget");
    }
    let before_tables = by_key(source);
    let after_tables = by_key(target);
    for (key, table) in &after_tables {
        let Some(existing) = before_tables.get(key) else {
            writer.create_table(table);
            continue;
        };
        let columns = |table: &DiffTable| -> BTreeMap<String, DiffColumn> {
            table
                .columns
                .iter()
                .map(|column| (column.name.trim().to_string(), column.clone()))
                .collect()
        };
        let before = columns(existing);
        let after = columns(table);
        for (name, column) in &after {
            match before.get(name) {
                Some(prior) => writer.alter_column(table, prior, column),
                None => writer.add_column(table, column),
            }
        }
        for (name, column) in &before {
            if after.contains_key(name) {
                continue;
            }
            if include_drops {
                let sql = format!(
                    "ALTER TABLE {} DROP COLUMN {};",
                    writer.target(table),
                    quote_ident(driver, &column.name)
                );
                writer.push(sql, true);
                writer.warn("destructive");
            } else {
                writer.warn("dropsExcluded");
            }
        }
    }
    for (key, table) in &before_tables {
        if after_tables.contains_key(key) {
            continue;
        }
        if include_drops {
            let sql = format!("DROP TABLE IF EXISTS {};", writer.target(table));
            writer.push(sql, true);
            writer.warn("destructive");
        } else {
            writer.warn("dropsExcluded");
        }
    }
    writer.diff
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tables(value: Value) -> Vec<DiffTable> {
        serde_json::from_value(value).expect("tables")
    }

    fn sql(diff: &SchemaDiff) -> Vec<&str> {
        diff.steps.iter().map(|step| step.sql.as_str()).collect()
    }

    #[test]
    fn adds_and_alters_columns_and_keeps_drops_back() {
        let source = tables(json!([{"name": "t", "columns": [
            {"name": "id", "dataType": "int4"},
            {"name": "n", "dataType": "varchar(10)"},
            {"name": "old", "dataType": "text"}
        ]}]));
        let target = tables(json!([{"name": "t", "columns": [
            {"name": "id", "dataType": "integer"},
            {"name": "n", "dataType": "varchar(20)", "nullable": false, "defaultValue": "x"},
            {"name": "tags", "dataType": "integer[]"}
        ]}]));
        let diff = diff_schemas(Driver::Postgres, &source, &target, false);
        assert_eq!(
            sql(&diff),
            [
                r#"ALTER TABLE "t" ALTER COLUMN "n" TYPE varchar(20);"#,
                r#"ALTER TABLE "t" ALTER COLUMN "n" SET NOT NULL;"#,
                r#"ALTER TABLE "t" ALTER COLUMN "n" SET DEFAULT 'x';"#,
                r#"ALTER TABLE "t" ADD COLUMN "tags" integer[];"#,
            ]
        );
        assert_eq!(diff.warnings, ["dropsExcluded"]);
    }

    #[test]
    fn creates_and_drops_tables_and_flags_unsafe_types() {
        let source = tables(json!([{"name": "gone", "columns": []}]));
        let target = tables(json!([{"schema": "s", "name": "new", "columns": [
            {"name": "id", "dataType": "int; drop", "isPk": true}
        ]}]));
        let diff = diff_schemas(Driver::MySql, &source, &target, true);
        assert_eq!(
            sql(&diff),
            [
                "CREATE TABLE `s`.`new` (`id` text, PRIMARY KEY (`id`));",
                "DROP TABLE IF EXISTS `gone`;",
            ]
        );
        assert_eq!(diff.warnings, ["unknownType", "destructive"]);
        assert!(diff.steps[1].destructive);
    }
}
