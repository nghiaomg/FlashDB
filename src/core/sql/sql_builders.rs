//! Safe SQL builders for the data explorer: inline-edit UPDATE/DELETE, filter
//! WHERE clauses, joins and INSERT. Every value goes through a dialect-aware
//! literal, and every identifier through the dialect's quoting. Port of the
//! former `src/lib/sqlBuilders.ts`.

use crate::core::engine::{redis_driver, redis_edit};
use crate::core::format::{IntervalParts, interval_parts, interval_to_iso, is_interval};
use crate::core::model::driver::Driver;
use crate::core::number::js_number;
use crate::core::pg_values::pg_array_element_oid;
use crate::core::sql::dialect;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const NUMERIC_OIDS: [i32; 6] = [21, 23, 20, 700, 701, 1700];
pub const BOOL_OIDS: [i32; 1] = [16];
pub const JSON_OIDS: [i32; 2] = [114, 3802];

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
        // DuckDB does not read the ISO form of a duration.
        Value::Object(_) if driver == Driver::DuckDb && is_interval(value) => {
            let IntervalParts {
                months,
                days,
                micros,
            } = interval_parts(value);
            format!("'{months} months {days} days {micros} microseconds'")
        }
        Value::Object(_) if is_interval(value) => {
            dialect::string_literal(driver, &interval_to_iso(value))
        }
        // Lists, structs and maps. DuckDB's JSON cast needs an extension the
        // app does not carry, so these are written as DuckDB's own literals.
        Value::Array(items) if driver == Driver::DuckDb => {
            let items: Vec<String> = items
                .iter()
                .map(|item| value_to_sql_literal(driver, item, None))
                .collect();
            format!("[{}]", items.join(", "))
        }
        // `{}` alone is not a value.
        Value::Object(fields) if driver == Driver::DuckDb && fields.is_empty() => {
            "MAP {}".to_string()
        }
        Value::Object(fields) if driver == Driver::DuckDb => {
            let fields: Vec<String> = fields
                .iter()
                .map(|(name, value)| {
                    let name = dialect::string_literal(driver, name);
                    format!("{name}: {}", value_to_sql_literal(driver, value, None))
                })
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        Value::Object(_) | Value::Array(_) => {
            let literal = dialect::string_literal(driver, &value.to_string());
            dialect::json_cast(driver, &literal)
        }
        Value::String(text) => {
            if let Some(oid) = oid
                && is_json_oid(oid)
                && let Ok(parsed) = serde_json::from_str::<Value>(text)
            {
                let literal = dialect::string_literal(driver, &parsed.to_string());
                return dialect::json_cast(driver, &literal);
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
    pub new_value: Value,
    /// The value the grid showed before the edit. A list item is written only
    /// while it still holds this value.
    pub old_value: Value,
    pub data_type_id: i32,
}

/// The condition that `column` still holds `value`, as it was read.
fn holds(driver: Driver, column: &str, value: Option<&Value>, oid: Option<i32>) -> String {
    let ident = dialect::quote_ident(driver, column);
    match value {
        None | Some(Value::Null) => format!("{ident} IS NULL"),
        Some(value) => {
            let literal = value_to_sql_literal(driver, value, oid);
            // DuckDB compares a list or a struct that holds text as text,
            // which is not how it writes a time or a duration.
            match value {
                Value::Object(_) | Value::Array(_) if driver == Driver::DuckDb => {
                    format!("{ident} = cast_to_type({literal}, {ident})")
                }
                _ => format!("{ident} = {literal}"),
            }
        }
    }
}

/// Groups edits by row and emits one UPDATE per row. Redis has no UPDATE: its
/// edits become one statement of commands against the key's database.
pub fn build_row_updates(
    driver: Driver,
    schema: &str,
    table: &str,
    edits: &[PendingCellEdit],
    primary_keys: &[String],
) -> Result<Vec<String>, String> {
    if driver == Driver::Redis {
        return redis_row_updates(schema, table, edits, primary_keys);
    }
    Ok(sql_row_updates(driver, schema, table, edits, primary_keys))
}

/// The Redis statement for the staged edits of one key, if there are any.
fn redis_row_updates(
    schema: &str,
    table: &str,
    edits: &[PendingCellEdit],
    primary_keys: &[String],
) -> Result<Vec<String>, String> {
    let Some(primary_key) = primary_keys.first() else {
        return Ok(Vec::new());
    };
    let commands = edits
        .iter()
        .map(|edit| -> Result<Vec<String>, String> {
            let pk_value = edit
                .pk_values
                .get(primary_key)
                .map(redis_edit::value_text)
                .unwrap_or_default();
            let new_value = redis_edit::value_text(&edit.new_value);
            match primary_key.as_str() {
                "index" => {
                    let expected = redis_edit::value_text(&edit.old_value);
                    redis_edit::list_update_command(table, &pk_value, &expected, &new_value)
                        .map(|command| vec![command])
                }
                // A stream entry cannot change in place: its old entry is deleted under a
                // guard, and its new fields are added under a new ID.
                "id" => redis_edit::stream_update_commands(
                    table,
                    &pk_value,
                    &edit.old_value,
                    &edit.new_value,
                ),
                _ => redis_edit::update_command(
                    table,
                    primary_key,
                    &pk_value,
                    &edit.column,
                    &new_value,
                )
                .map(|command| vec![command]),
            }
        })
        .collect::<Result<Vec<Vec<String>>, String>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<String>>();
    if commands.is_empty() {
        return Ok(Vec::new());
    }
    let db = redis_driver::parse_schema(schema)?;
    Ok(vec![redis_edit::statement(db, &commands)])
}

fn sql_row_updates(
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
        // A JSON array of the key values: a value that holds "|" or "=" cannot make
        // two different rows share a key, and so cannot edit the wrong row.
        let key = serde_json::to_string(
            &primary_keys
                .iter()
                .map(|pk| {
                    (
                        pk.clone(),
                        edit.pk_values.get(pk).cloned().unwrap_or(Value::Null),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .unwrap_or_default();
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
            .map(|pk| holds(driver, pk, pk_values.get(pk), None))
            .collect::<Vec<_>>()
            .join(" AND ");
        let target = dialect::quote_qualified(driver, schema, table);
        statements.push(match driver {
            // ClickHouse changes rows by a mutation of the table, not an UPDATE.
            Driver::ClickHouse => {
                format!("ALTER TABLE {target} UPDATE {set_clause} WHERE {where_clause}")
            }
            _ => format!("UPDATE {target} SET {set_clause} WHERE {where_clause}"),
        });
    }
    statements
}

/// A column reference with its PostgreSQL type OID, for row deletes.
pub struct FieldRef<'a> {
    pub name: &'a str,
    pub data_type_id: i32,
}

/// The statement that deletes one row. For Redis it is one bare command: the
/// caller puts the database selection before it.
pub fn build_delete_sql(
    driver: Driver,
    schema: &str,
    table: &str,
    row: &Map<String, Value>,
    primary_keys: &[String],
    fields: &[FieldRef<'_>],
) -> Result<String, String> {
    if driver == Driver::Redis {
        let Some(primary_key) = primary_keys.first() else {
            return Err("rows of this key cannot be deleted from the grid".to_string());
        };
        let pk_value = row
            .get(primary_key)
            .map(redis_edit::value_text)
            .unwrap_or_default();
        if primary_key == "id" {
            // A stream entry is deleted only while it still holds the fields its row shows.
            let fields = row.get("fields").cloned().unwrap_or(Value::Null);
            return redis_edit::stream_delete_command(table, &pk_value, &fields);
        }
        if primary_key == "index" {
            // A list item is deleted only while it still holds the value its row shows.
            let expected = row
                .get("value")
                .map(redis_edit::value_text)
                .unwrap_or_default();
            return redis_edit::list_delete_command(table, &pk_value, &expected);
        }
        let columns: Vec<&str> = fields.iter().map(|field| field.name).collect();
        return redis_edit::delete_command(table, primary_key, &pk_value, &columns);
    }
    Ok(sql_delete_sql(
        driver,
        schema,
        table,
        row,
        primary_keys,
        fields,
    ))
}

fn sql_delete_sql(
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
                let oid = fields.iter().find(|f| f.name == pk).map(|f| f.data_type_id);
                holds(driver, pk, row.get(pk), oid)
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    } else {
        fields
            .iter()
            .map(|field| {
                let value = row.get(field.name);
                holds(driver, field.name, value, Some(field.data_type_id))
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    match driver {
        Driver::ClickHouse => format!("ALTER TABLE {table_ident} DELETE WHERE {where_clause}"),
        _ => format!("DELETE FROM {table_ident} WHERE {where_clause}"),
    }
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
    let n = js_number_from_text(trimmed).filter(|n| n.is_finite())?;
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

/// The operators a filter rule may name.
pub const RULE_OPERATORS: [&str; 14] = [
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
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "NOT IN",
];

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

    // The operator is put into the SQL as it is, so no other may pass; a rule
    // that names one matches nothing rather than everything.
    if !RULE_OPERATORS.contains(&operator) {
        return "1 = 0".to_string();
    }

    if operator == "IS NULL" || operator == "IS NOT NULL" {
        return format!("{col_ident} {operator}");
    }

    if matches!(operator, "LIKE" | "NOT LIKE" | "ILIKE" | "NOT ILIKE") {
        let mut pattern = value.to_string();
        if !pattern.contains('%') {
            pattern = format!("%{pattern}%");
        }
        let effective = if driver == Driver::MySql && operator.contains("ILIKE") {
            operator.replace("ILIKE", "LIKE")
        } else {
            operator.to_string()
        };
        return format!(
            "{} {effective} {}",
            dialect::text_cast(driver, &col_ident),
            dialect::string_literal(driver, &pattern)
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

/// Combines filter groups into one WHERE expression.
pub fn build_filter_groups_sql(
    driver: Driver,
    groups: &[FilterGroup],
    outer_conjunction: &str,
    columns: &[ColumnInfo],
    oid_by_column: Option<&std::collections::HashMap<String, i32>>,
) -> Option<String> {
    let mut group_sqls: Vec<String> = Vec::new();

    for group in groups {
        let mut rule_sqls: Vec<String> = Vec::new();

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
        }

        if !rule_sqls.is_empty() {
            let joined = rule_sqls.join(&format!(" {} ", group.conjunction));
            group_sqls.push(if rule_sqls.len() > 1 {
                format!("({joined})")
            } else {
                joined
            });
        }
    }

    match group_sqls.len() {
        0 => None,
        1 => Some(group_sqls[0].clone()),
        _ => Some(group_sqls.join(&format!(" {outer_conjunction} "))),
    }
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
    if let Some(max) = column.character_maximum_length
        && max < 32
    {
        return false;
    }
    kind.contains("uuid")
        || kind.contains("char")
        || kind.contains("text")
        || kind.contains("string")
}

/// Whether a column of this type holds one number. The whole name has to
/// match: `interval`, `point`, `enum` and `INTEGER[]` only look alike.
pub fn is_number_type(data_type: &str) -> bool {
    const NUMBERS: &[&str] = &[
        "tinyint",
        "smallint",
        "mediumint",
        "int",
        "integer",
        "bigint",
        "hugeint",
        "utinyint",
        "usmallint",
        "uinteger",
        "ubigint",
        "uhugeint",
        "int2",
        "int4",
        "int8",
        "smallserial",
        "serial",
        "bigserial",
        "decimal",
        "numeric",
        "dec",
        "float",
        "float4",
        "float8",
        "real",
        "double",
        "double precision",
        "bignum",
        "varint",
    ];
    let kind = data_type.trim().to_ascii_lowercase();
    // MySQL's full names, such as "int(11) unsigned zerofill".
    let kind = kind.strip_suffix(" zerofill").unwrap_or(&kind);
    let kind = kind.strip_suffix(" unsigned").unwrap_or(kind);
    // "decimal(10,2)", but not "decimal(10,2)[]".
    let name = match kind.split_once('(') {
        Some((name, size)) if size.ends_with(')') => name,
        Some(_) => return false,
        None => kind,
    };
    NUMBERS.contains(&name.trim())
}

/// Whether a column of this type holds one yes-or-no.
pub fn is_bool_type(data_type: &str) -> bool {
    let kind = data_type.trim();
    kind.eq_ignore_ascii_case("boolean") || kind.eq_ignore_ascii_case("bool")
}

/// SQL expression for one typed form value (blank or NULL becomes NULL). Text
/// that does not fit the column's type is quoted, for the database to convert
/// or to refuse; it is never replaced.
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
    let as_text = || dialect::string_literal(driver, trimmed);
    if is_bool_type(&kind) {
        return match trimmed.to_ascii_lowercase().as_str() {
            "1" | "true" | "t" | "y" | "yes" | "on" => "TRUE".to_string(),
            "0" | "false" | "f" | "n" | "no" | "off" => "FALSE".to_string(),
            _ => as_text(),
        };
    }
    if is_number_type(&kind) {
        return numeric_literal(trimmed).unwrap_or_else(as_text);
    }
    if kind == "json" || kind == "jsonb" {
        return dialect::json_cast(driver, &as_text());
    }
    as_text()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_takes_only_listed_operators_and_quotes_once() {
        let rule = |operator, value| build_rule_sql(Driver::Postgres, "a", operator, value, 25);
        assert_eq!(rule("= 1 OR 1 =", "x"), "1 = 0");
        assert!(rule("LIKE", "O'Hara").ends_with("'%O''Hara%'"));
    }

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

    fn typed(driver: Driver, text: &str, kind: &str) -> String {
        let column = ColumnInfo {
            column_name: "c".to_string(),
            data_type: kind.to_string(),
            ..Default::default()
        };
        format_column_value(driver, text, &column)
    }

    #[test]
    fn a_typed_value_is_never_swapped_for_another() {
        // Types whose names only happen to hold "int", "dec" or "bool".
        for (text, kind) in [
            ("1 day", "interval"),
            ("(1,2)", "point"),
            ("[1, 2]", "INTEGER[]"),
            ("[1.5]", "DECIMAL(4,2)[]"),
            ("{'a': 1}", "STRUCT(a INTEGER)"),
            ("{k=1}", "MAP(VARCHAR, INTEGER)"),
            ("[true, false]", "BOOLEAN[]"),
            ("{'a': true}", "STRUCT(a BOOLEAN)"),
            ("{'a': '1'}", "STRUCT(a JSON)"),
            ("[1,5)", "int4range"),
            ("shipped", "enum"),
            ("shipped", "ENUM('new', 'shipped')"),
        ] {
            let quoted = dialect::string_literal(Driver::DuckDb, text);
            assert_eq!(typed(Driver::DuckDb, text, kind), quoted, "{kind}");
        }
        // What is no number, or no yes-or-no, is left for the database to refuse.
        for (text, kind) in [
            ("abc", "integer"),
            ("1,5", "numeric"),
            ("inf", "double precision"),
            ("NaN", "real"),
            ("maybe", "boolean"),
        ] {
            let quoted = dialect::string_literal(Driver::Postgres, text);
            assert_eq!(typed(Driver::Postgres, text, kind), quoted, "{kind}");
        }
        for kind in [
            "smallint",
            "integer",
            "bigint",
            "numeric",
            "decimal(10,2)",
            "real",
            "double precision",
            "int(11) unsigned",
            "mediumint",
            "DECIMAL(18,3)",
            "UBIGINT",
            "HUGEINT",
            "FLOAT",
        ] {
            assert_eq!(typed(Driver::DuckDb, " 42 ", kind), "42", "{kind}");
        }
        for (text, expected) in [
            ("yes", "TRUE"),
            ("1", "TRUE"),
            ("f", "FALSE"),
            ("0", "FALSE"),
        ] {
            assert_eq!(typed(Driver::Postgres, text, "boolean"), expected);
        }
        assert_eq!(typed(Driver::Postgres, "", "integer"), "NULL");
        assert_eq!(typed(Driver::Postgres, "null", "interval"), "NULL");
    }
}

#[cfg(test)]
mod list_guard_tests {
    use super::*;

    #[test]
    fn a_list_item_is_edited_and_deleted_only_while_it_holds_the_value_shown() {
        let edit = PendingCellEdit {
            pk_values: [("index".to_string(), serde_json::json!("1"))]
                .into_iter()
                .collect(),
            column: "value".to_string(),
            new_value: serde_json::json!("B"),
            old_value: serde_json::json!("b"),
            data_type_id: 0,
        };
        let statements =
            build_row_updates(Driver::Redis, "5", "k", &[edit], &["index".to_string()]).unwrap();
        assert_eq!(
            statements,
            vec!["SELECT 5\nLSETIF \"k\" 1 \"b\" \"B\"".to_string()]
        );

        let row: Map<String, serde_json::Value> = [
            ("index".to_string(), serde_json::json!("2")),
            ("value".to_string(), serde_json::json!("c")),
        ]
        .into_iter()
        .collect();
        let delete =
            build_delete_sql(Driver::Redis, "5", "k", &row, &["index".to_string()], &[]).unwrap();
        assert_eq!(delete, "LREMIF \"k\" 2 \"c\"");
    }
}

#[cfg(test)]
mod stream_guard_tests {
    use super::*;

    #[test]
    fn a_stream_entry_is_replaced_under_a_guard_and_deleted_only_while_it_holds_its_fields() {
        let edit = PendingCellEdit {
            pk_values: [("id".to_string(), serde_json::json!("1-0"))]
                .into_iter()
                .collect(),
            column: "fields".to_string(),
            new_value: serde_json::json!("{\"b\":\"2\"}"),
            old_value: serde_json::json!({"a": "1"}),
            data_type_id: 0,
        };
        let statements =
            build_row_updates(Driver::Redis, "5", "s", &[edit], &["id".to_string()]).unwrap();
        assert_eq!(
            statements,
            vec![
                "SELECT 5\nXDELIF \"s\" \"1-0\" \"a\" \"1\"\nXADD \"s\" \"*\" \"b\" \"2\""
                    .to_string()
            ]
        );

        let row: Map<String, serde_json::Value> = [
            ("id".to_string(), serde_json::json!("1-0")),
            ("fields".to_string(), serde_json::json!({"a": "1"})),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            build_delete_sql(Driver::Redis, "5", "s", &row, &["id".to_string()], &[]).unwrap(),
            "XDELIF \"s\" \"1-0\" \"a\" \"1\""
        );
    }
}

#[cfg(test)]
mod row_key_tests {
    use serde_json::json;

    #[test]
    fn a_pipe_in_a_key_value_cannot_merge_two_rows() {
        let one = serde_json::to_string(&[("a", json!("x|b=y")), ("b", json!("z"))]).unwrap();
        let two = serde_json::to_string(&[("a", json!("x")), ("b", json!("y|b=z"))]).unwrap();
        assert_ne!(one, two);
    }
}
