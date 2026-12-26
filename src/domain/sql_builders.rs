//! Safe SQL builders for the data explorer: inline-edit UPDATE/DELETE, filter
//! WHERE clauses, joins and INSERT. Every value goes through a dialect-aware
//! literal, and every identifier through the dialect's quoting. Port of the
//! former `src/lib/sqlBuilders.ts`.

use crate::backend::db::Driver;
use crate::backend::db::pg_array_element_oid;
use crate::domain::dialect;
use crate::domain::format::{interval_to_iso, is_interval, js_number};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const NUMERIC_OIDS: [i32; 6] = [21, 23, 20, 700, 701, 1700];
pub const BOOL_OIDS: [i32; 1] = [16];
pub const JSON_OIDS: [i32; 2] = [114, 3802];
pub const BYTEA_OIDS: [i32; 1] = [17];

pub fn is_numeric_oid(oid: i32) -> bool {
    NUMERIC_OIDS.contains(&oid)
}

pub fn is_bool_oid(oid: i32) -> bool {
    BOOL_OIDS.contains(&oid)
}

pub fn is_json_oid(oid: i32) -> bool {
    JSON_OIDS.contains(&oid)
}

/// SQL literal for a JSON cell value. `oid` is the PostgreSQL type OID when
/// the column is known; it only changes how JSON text is written.
pub fn value_to_sql_literal(driver: Driver, value: &Value, oid: Option<i32>) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        // Integers stay exact; an f64 only holds them up to 2^53.
        Value::Number(number) if number.is_i64() || number.is_u64() => number.to_string(),
        Value::Number(number) => match number.as_f64() {
            Some(n) if n.is_finite() => js_number(n),
            _ => "NULL".to_string(),
        },
        Value::Bool(flag) => if *flag { "TRUE" } else { "FALSE" }.to_string(),
        Value::Object(_) if is_interval(value) => {
            dialect::string_literal(driver, &interval_to_iso(value))
        }
        Value::Object(_) | Value::Array(_) => {
            let literal = dialect::string_literal(driver, &value.to_string());
            dialect::json_cast(driver, &literal)
        }
        Value::String(text) => {
            if let Some(oid) = oid {
                if is_json_oid(oid) {
                    if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                        let literal = dialect::string_literal(driver, &parsed.to_string());
                        return dialect::json_cast(driver, &literal);
                    }
                }
            }
            dialect::string_literal(driver, text)
        }
    }
}

/// Text form of a cell value used when the SQL side needs a string.
fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// SQL literal for a value read from a PostgreSQL column of type `oid`.
///
/// Unlike [`value_to_sql_literal`], whose strings may be text the user typed,
/// this knows the value is already decoded: a string in a `json` column is a
/// JSON string, and a list in an array column is an array, not JSON.
pub fn stored_value_literal(driver: Driver, value: &Value, oid: i32) -> String {
    if driver != Driver::Postgres || value.is_null() {
        return value_to_sql_literal(driver, value, Some(oid));
    }
    // Untyped literals, so PostgreSQL reads them as the column's own type.
    if is_json_oid(oid) {
        return dialect::string_literal(driver, &value.to_string());
    }
    let element_oid = u32::try_from(oid).ok().and_then(pg_array_element_oid);
    if let (Some(element_oid), Value::Array(items)) = (element_oid, value) {
        let json = i32::try_from(element_oid).is_ok_and(is_json_oid);
        let elements: Vec<String> = items
            .iter()
            .map(|item| {
                if item.is_null() {
                    return "NULL".to_string();
                }
                let text = if json {
                    item.to_string()
                } else if is_interval(item) {
                    interval_to_iso(item)
                } else {
                    value_text(item)
                };
                format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
            })
            .collect();
        return dialect::string_literal(driver, &format!("{{{}}}", elements.join(",")));
    }
    value_to_sql_literal(driver, value, Some(oid))
}

/// A pending inline edit: the new value for one column of one row.
#[derive(Debug, Clone)]
pub struct PendingCellEdit {
    pub pk_values: Map<String, Value>,
    pub column: String,
    pub old_value: Value,
    pub new_value: Value,
    pub data_type_id: i32,
}

fn pk_predicate(driver: Driver, pk: &str, value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => format!("{} IS NULL", dialect::quote_ident(driver, pk)),
        Some(value) => format!(
            "{} = {}",
            dialect::quote_ident(driver, pk),
            value_to_sql_literal(driver, value, None)
        ),
    }
}

pub fn build_update_sql(
    driver: Driver,
    schema: &str,
    table: &str,
    edit: &PendingCellEdit,
    primary_keys: &[String],
) -> Option<String> {
    if primary_keys.is_empty() {
        return None;
    }
    let set_clause = format!(
        "{} = {}",
        dialect::quote_ident(driver, &edit.column),
        value_to_sql_literal(driver, &edit.new_value, Some(edit.data_type_id))
    );
    let where_clause = primary_keys
        .iter()
        .map(|pk| pk_predicate(driver, pk, edit.pk_values.get(pk)))
        .collect::<Vec<_>>()
        .join(" AND ");
    Some(format!(
        "UPDATE {} SET {set_clause} WHERE {where_clause}",
        dialect::quote_qualified(driver, schema, table)
    ))
}

/// Groups edits by row and emits one UPDATE per row.
pub fn build_row_updates(
    driver: Driver,
    schema: &str,
    table: &str,
    edits: &[PendingCellEdit],
    primary_keys: &[String],
) -> Vec<String> {
    if primary_keys.is_empty() {
        return Vec::new();
    }
    // Rows keep their first-seen order, like a JavaScript Map.
    let mut order: Vec<String> = Vec::new();
    let mut rows: std::collections::HashMap<String, (Map<String, Value>, Vec<&PendingCellEdit>)> =
        std::collections::HashMap::new();
    for edit in edits {
        let key = primary_keys
            .iter()
            .map(|pk| {
                format!(
                    "{pk}={}",
                    edit.pk_values.get(pk).cloned().unwrap_or(Value::Null)
                )
            })
            .collect::<Vec<_>>()
            .join("|");
        let entry = rows.entry(key.clone()).or_insert_with(|| {
            order.push(key.clone());
            (edit.pk_values.clone(), Vec::new())
        });
        entry.1.push(edit);
    }

    let mut statements = Vec::new();
    for key in order {
        let Some((pk_values, column_edits)) = rows.get(&key) else {
            continue;
        };
        let set_clause = column_edits
            .iter()
            .map(|edit| {
                format!(
                    "{} = {}",
                    dialect::quote_ident(driver, &edit.column),
                    value_to_sql_literal(driver, &edit.new_value, Some(edit.data_type_id))
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let where_clause = primary_keys
            .iter()
            .map(|pk| pk_predicate(driver, pk, pk_values.get(pk)))
            .collect::<Vec<_>>()
            .join(" AND ");
        statements.push(format!(
            "UPDATE {} SET {set_clause} WHERE {where_clause}",
            dialect::quote_qualified(driver, schema, table)
        ));
    }
    statements
}

/// A column reference with its PostgreSQL type OID, for row deletes.
pub struct FieldRef<'a> {
    pub name: &'a str,
    pub data_type_id: i32,
}

pub fn build_delete_sql(
    driver: Driver,
    schema: &str,
    table: &str,
    row: &Map<String, Value>,
    primary_keys: &[String],
    fields: &[FieldRef<'_>],
) -> String {
    let table_ident = dialect::quote_qualified(driver, schema, table);
    let where_clause = if !primary_keys.is_empty() {
        primary_keys
            .iter()
            .map(|pk| {
                let value = row.get(pk);
                match value {
                    None | Some(Value::Null) => {
                        format!("{} IS NULL", dialect::quote_ident(driver, pk))
                    }
                    Some(value) => {
                        let oid = fields.iter().find(|f| f.name == pk).map(|f| f.data_type_id);
                        format!(
                            "{} = {}",
                            dialect::quote_ident(driver, pk),
                            value_to_sql_literal(driver, value, oid)
                        )
                    }
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    } else {
        fields
            .iter()
            .map(|field| {
                let value = row.get(field.name);
                match value {
                    None | Some(Value::Null) => {
                        format!("{} IS NULL", dialect::quote_ident(driver, field.name))
                    }
                    Some(value) => format!(
                        "{} = {}",
                        dialect::quote_ident(driver, field.name),
                        value_to_sql_literal(driver, value, Some(field.data_type_id))
                    ),
                }
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    format!("DELETE FROM {table_ident} WHERE {where_clause}")
}

/// Best-guess PostgreSQL OID from a declared SQL type name.
pub fn data_type_to_oid(data_type: &str) -> i32 {
    let kind = data_type.to_ascii_lowercase();
    if ["int", "numeric", "float", "double", "real", "decimal"]
        .iter()
        .any(|part| kind.contains(part))
    {
        return 20;
    }
    if kind.contains("bool") {
        return 16;
    }
    if kind.contains("json") {
        return 3802;
    }
    25
}

/// Operators the filter builder offers.
pub const OPERATORS: &[&str] = &[
    "=",
    "!=",
    "<",
    "<=",
    ">",
    ">=",
    "LIKE",
    "NOT LIKE",
    "ILIKE",
    "NOT ILIKE",
    "IN",
    "NOT IN",
    "IS NULL",
    "IS NOT NULL",
];

fn truthy_text(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "true" | "t" | "1" | "yes" | "y")
}

/// JavaScript `Number(text)`: an empty string is zero, otherwise the text must be numeric.
fn js_number_from_text(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    trimmed.parse::<f64>().ok().filter(|n| !n.is_nan())
}

/// SQL literal for numeric text a user typed, or `None` when it is no number.
///
/// Text with more digits than an f64 keeps (a large `bigint`, a long
/// `numeric`) is used as typed, since a round trip through f64 would store or
/// search for a different number without any error.
fn numeric_literal(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let n = js_number_from_text(trimmed)?;
    let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, "0"));
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let is_plain = all_digits(whole) && all_digits(fraction);
    let digits = unsigned.bytes().filter(u8::is_ascii_digit).count();
    if is_plain && digits > f64::DIGITS as usize {
        return Some(trimmed.to_string());
    }
    Some(js_number(n))
}

pub fn build_rule_sql(
    driver: Driver,
    column: &str,
    operator: &str,
    value: &str,
    oid: i32,
) -> String {
    // `table.column` names come from joined tables; quote them as a qualified
    // reference, not as one identifier that contains a dot.
    let col_ident = match column.split_once('.') {
        Some((table, name)) => dialect::quote_qualified(driver, table, name),
        None => dialect::quote_ident(driver, column),
    };

    if operator == "IS NULL" || operator == "IS NOT NULL" {
        return format!("{col_ident} {operator}");
    }

    if matches!(operator, "LIKE" | "NOT LIKE" | "ILIKE" | "NOT ILIKE") {
        let mut escaped = value.replace('\'', "''");
        if !escaped.contains('%') {
            escaped = format!("%{escaped}%");
        }
        let effective = if driver == Driver::MySql && operator.contains("ILIKE") {
            operator.replace("ILIKE", "LIKE")
        } else {
            operator.to_string()
        };
        return format!(
            "{} {effective} {}",
            dialect::text_cast(driver, &col_ident),
            dialect::string_literal(driver, &escaped)
        );
    }

    if operator == "IN" || operator == "NOT IN" {
        let literals: Vec<String> = value
            .split(',')
            .map(|part| part.trim().to_string())
            .map(|part| {
                if is_numeric_oid(oid) {
                    numeric_literal(&part).unwrap_or_else(|| dialect::string_literal(driver, &part))
                } else if is_bool_oid(oid) {
                    if truthy_text(&part) { "TRUE" } else { "FALSE" }.to_string()
                } else {
                    dialect::string_literal(driver, &part)
                }
            })
            .collect();
        return format!("{col_ident} {operator} ({})", literals.join(", "));
    }

    let sql_value = if is_numeric_oid(oid) {
        numeric_literal(value).unwrap_or_else(|| dialect::string_literal(driver, value))
    } else if is_bool_oid(oid) {
        if truthy_text(value) { "TRUE" } else { "FALSE" }.to_string()
    } else {
        dialect::string_literal(driver, value)
    };

    format!("{col_ident} {operator} {sql_value}")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterRule {
    pub id: String,
    pub column: String,
    pub operator: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterGroup {
    pub id: String,
    pub conjunction: String,
    pub rules: Vec<FilterRule>,
}

/// Column metadata the filter builder needs (name and declared type).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnInfo {
    pub column_name: String,
    pub data_type: String,
    pub is_nullable: String,
    pub column_default: Option<String>,
    pub character_maximum_length: Option<i64>,
    pub ordinal_position: i64,
}

pub struct FilterSql {
    pub sql: Option<String>,
    pub label: String,
}

/// Combines filter groups into one WHERE expression plus a human label.
pub fn build_filter_groups_sql(
    driver: Driver,
    groups: &[FilterGroup],
    outer_conjunction: &str,
    columns: &[ColumnInfo],
    oid_by_column: Option<&std::collections::HashMap<String, i32>>,
) -> FilterSql {
    let mut group_sqls: Vec<String> = Vec::new();
    let mut group_labels: Vec<String> = Vec::new();

    for group in groups {
        let mut rule_sqls: Vec<String> = Vec::new();
        let mut rule_labels: Vec<String> = Vec::new();

        for rule in &group.rules {
            if rule.column.is_empty() {
                continue;
            }
            let info = columns.iter().find(|c| c.column_name == rule.column);
            let guessed = info.map(|i| data_type_to_oid(&i.data_type)).unwrap_or(25);
            let oid = oid_by_column
                .and_then(|map| map.get(&rule.column).copied())
                .unwrap_or(guessed);

            rule_sqls.push(build_rule_sql(
                driver,
                &rule.column,
                &rule.operator,
                &rule.value,
                oid,
            ));
            if rule.operator == "IS NULL" || rule.operator == "IS NOT NULL" {
                rule_labels.push(format!("{} {}", rule.column, rule.operator));
            } else {
                rule_labels.push(format!("{} {} {}", rule.column, rule.operator, rule.value));
            }
        }

        if !rule_sqls.is_empty() {
            let joined = rule_sqls.join(&format!(" {} ", group.conjunction));
            group_sqls.push(if rule_sqls.len() > 1 {
                format!("({joined})")
            } else {
                joined
            });
            let joined_labels = rule_labels.join(&format!(" {} ", group.conjunction));
            group_labels.push(if rule_labels.len() > 1 {
                format!("({joined_labels})")
            } else {
                joined_labels
            });
        }
    }

    let sql = match group_sqls.len() {
        0 => None,
        1 => Some(group_sqls[0].clone()),
        _ => Some(group_sqls.join(&format!(" {outer_conjunction} "))),
    };
    let label = match group_labels.len() {
        0 => String::new(),
        1 => group_labels[0].clone(),
        _ => group_labels.join(&format!(" {outer_conjunction} ")),
    };
    FilterSql { sql, label }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinConfig {
    pub id: String,
    #[serde(rename = "type")]
    pub join_type: String,
    pub schema: String,
    pub table: String,
    pub source_column: String,
    pub target_column: String,
}

pub fn build_joins_clause(
    driver: Driver,
    joins: &[JoinConfig],
    main_schema: &str,
    main_table: &str,
) -> String {
    joins
        .iter()
        .map(|join| {
            let main = dialect::quote_qualified(driver, main_schema, main_table);
            let target = dialect::quote_qualified(driver, &join.schema, &join.table);
            format!(
                "{} {target} ON {main}.{} = {target}.{}",
                join.join_type,
                dialect::quote_ident(driver, &join.source_column),
                dialect::quote_ident(driver, &join.target_column)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a column is an application-generated UUID key (id/uuid stored as text).
pub fn is_auto_uuid_column(column: &ColumnInfo) -> bool {
    let name = column.column_name.to_ascii_lowercase();
    let kind = column.data_type.to_ascii_lowercase();
    if name != "id" && name != "uuid" {
        return false;
    }
    let looks_typed = [
        "int",
        "serial",
        "bool",
        "date",
        "time",
        "timestamp",
        "double",
        "float",
        "real",
        "numeric",
        "decimal",
    ]
    .iter()
    .any(|part| kind.contains(part));
    if looks_typed {
        return false;
    }
    if let Some(max) = column.character_maximum_length {
        if max < 32 {
            return false;
        }
    }
    kind.contains("uuid")
        || kind.contains("char")
        || kind.contains("text")
        || kind.contains("string")
}

/// SQL expression for one typed form value (blank or NULL becomes NULL).
pub fn format_column_value(driver: Driver, value: &str, column: &ColumnInfo) -> String {
    let trimmed = value.trim();
    let kind = column.data_type.to_ascii_lowercase();
    let is_null = trimmed.is_empty() || trimmed.eq_ignore_ascii_case("NULL");

    if is_null {
        return if is_auto_uuid_column(column) {
            dialect::uuid_expr(driver).to_string()
        } else {
            "NULL".to_string()
        };
    }
    if kind.contains("bool") {
        let truthy = trimmed == "1"
            || matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "true" | "t" | "y" | "yes"
            );
        return if truthy { "TRUE" } else { "FALSE" }.to_string();
    }
    if ["int", "num", "double", "float", "dec", "real"]
        .iter()
        .any(|part| kind.contains(part))
    {
        return numeric_literal(trimmed).unwrap_or_else(|| "NULL".to_string());
    }
    if kind.contains("json") {
        return dialect::json_cast(driver, &dialect::string_literal(driver, trimmed));
    }
    dialect::string_literal(driver, trimmed)
}

/// Builds an INSERT for the add-row form. `enabled` marks the columns the user
/// filled in; auto-UUID columns always get a generated value.
pub fn build_insert_sql(
    driver: Driver,
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    data: &std::collections::HashMap<String, String>,
    enabled: &std::collections::HashMap<String, bool>,
) -> String {
    let mut insert_columns: Vec<String> = Vec::new();
    let mut insert_values: Vec<String> = Vec::new();

    for column in columns {
        let name = &column.column_name;
        let auto_uuid = is_auto_uuid_column(column);
        if !enabled.get(name).copied().unwrap_or(false) {
            if auto_uuid {
                insert_columns.push(dialect::quote_ident(driver, name));
                insert_values.push(dialect::uuid_expr(driver).to_string());
            }
            continue;
        }
        let value = data.get(name).map(String::as_str).unwrap_or("");
        insert_columns.push(dialect::quote_ident(driver, name));
        if auto_uuid && (value.is_empty() || value.eq_ignore_ascii_case("NULL")) {
            insert_values.push(dialect::uuid_expr(driver).to_string());
        } else {
            insert_values.push(format_column_value(driver, value, column));
        }
    }

    let target = dialect::quote_qualified(driver, schema, table);
    if insert_columns.is_empty() {
        return format!("INSERT INTO {target} DEFAULT VALUES;");
    }
    format!(
        "INSERT INTO {target} ({})\nVALUES ({});",
        insert_columns.join(", "),
        insert_values.join(", ")
    )
}

/// Text of a JSON value used when it must be shown in a single line.
pub fn display_value_text(value: &Value) -> String {
    value_text(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_on_joined_column_quotes_table_and_column_separately() {
        let sql = build_rule_sql(Driver::Postgres, "orders.total", ">", "5", 23);
        assert!(sql.starts_with("\"orders\".\"total\""), "{sql}");
    }

    #[test]
    fn rule_on_plain_column_stays_one_identifier() {
        let sql = build_rule_sql(Driver::Postgres, "total", "IS NULL", "", 23);
        assert_eq!(sql, "\"total\" IS NULL");
    }

    #[test]
    fn numbers_beyond_f64_precision_are_kept_as_typed() {
        // 2^53 + 1, the first integer an f64 cannot hold.
        let big = "9007199254740993";
        let column = |data_type: &str| ColumnInfo {
            column_name: "id".to_string(),
            data_type: data_type.to_string(),
            ..Default::default()
        };
        let insert =
            |text: &str, kind: &str| format_column_value(Driver::Postgres, text, &column(kind));
        assert_eq!(insert(big, "bigint"), big);
        assert_eq!(insert("-9007199254740993", "bigint"), "-9007199254740993");
        assert_eq!(
            insert("12345678901234567.89", "numeric"),
            "12345678901234567.89"
        );
        for (operator, expected) in [
            ("=", "\"id\" = 9007199254740993".to_string()),
            ("IN", "\"id\" IN (9007199254740993, 5)".to_string()),
        ] {
            let value = if operator == "IN" {
                "9007199254740993, 5"
            } else {
                big
            };
            assert_eq!(
                build_rule_sql(Driver::Postgres, "id", operator, value, 20),
                expected
            );
        }
        let json: Value = serde_json::from_str(big).unwrap();
        assert_eq!(value_to_sql_literal(Driver::Postgres, &json, None), big);
    }

    #[test]
    fn ordinary_numbers_are_still_normalised() {
        assert_eq!(numeric_literal(" 007 ").as_deref(), Some("7"));
        assert_eq!(numeric_literal("1.50").as_deref(), Some("1.5"));
        assert_eq!(numeric_literal("1e3").as_deref(), Some("1000"));
        assert_eq!(numeric_literal("12a"), None);
        // Long, but not a plain number: never passed through as SQL text.
        assert_eq!(numeric_literal("1234567890123456; DROP"), None);
    }
}
