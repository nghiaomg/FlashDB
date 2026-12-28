//! Quoting and the other small differences between the SQL dialects.

use crate::core::model::driver::Driver;

pub fn quote_ident(driver: Driver, ident: &str) -> String {
    match driver {
        Driver::MySql => format!("`{}`", ident.replace('`', "``")),
        Driver::Postgres | Driver::DuckDb | Driver::Sqlite | Driver::ClickHouse => {
            format!("\"{}\"", ident.replace('"', "\"\""))
        }
        Driver::MongoDb | Driver::Redis => ident.to_string(),
    }
}

pub fn quote_qualified(driver: Driver, parts: &[&str]) -> String {
    parts
        .iter()
        .map(|p| quote_ident(driver, p))
        .collect::<Vec<_>>()
        .join(".")
}

pub fn string_literal(driver: Driver, value: &str) -> String {
    let escaped = match driver {
        Driver::MySql | Driver::ClickHouse => value.replace('\\', "\\\\").replace('\'', "''"),
        Driver::Postgres | Driver::DuckDb | Driver::Sqlite | Driver::MongoDb | Driver::Redis => {
            value.replace('\'', "''")
        }
    };
    format!("'{escaped}'")
}

pub fn text_cast(driver: Driver, expr: &str) -> String {
    match driver {
        Driver::Postgres => format!("{expr}::text"),
        Driver::MySql => format!("CONVERT({expr} USING utf8mb4)"),
        Driver::DuckDb => format!("CAST({expr} AS VARCHAR)"),
        Driver::Sqlite => format!("CAST({expr} AS TEXT)"),
        Driver::ClickHouse => format!("CAST({expr} AS String)"),
        Driver::MongoDb | Driver::Redis => expr.to_string(),
    }
}

pub fn uuid_expr(driver: Driver) -> &'static str {
    match driver {
        Driver::Postgres => "gen_random_uuid()",
        Driver::MySql => "UUID()",
        Driver::DuckDb => "uuid()",
        Driver::ClickHouse => "generateUUIDv4()",
        // SQLite has no built-in UUID.
        Driver::Sqlite | Driver::MongoDb | Driver::Redis => "",
    }
}

pub fn supports_ilike(driver: Driver) -> bool {
    matches!(driver, Driver::Postgres | Driver::DuckDb)
}

pub fn order_by_clause(driver: Driver, order_by: Option<&str>, direction: &str) -> Option<String> {
    let order_by = order_by?.trim();
    if order_by.is_empty() {
        return None;
    }
    let parts: Vec<&str> = order_by.split('.').collect();
    if parts.len() > 2 {
        return None;
    }
    for part in &parts {
        let mut chars = part.chars();
        let first = chars.next()?;
        if !(first.is_ascii_alphabetic() || first == '_') {
            return None;
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
    }
    let dir = if direction.eq_ignore_ascii_case("DESC") {
        "DESC"
    } else {
        "ASC"
    };
    Some(format!(
        " ORDER BY {} {dir}",
        quote_qualified(driver, &parts)
    ))
}

/// Validate a raw SQL fragment contributed by `whereClause`/`joinClause`.
///
/// Only simple predicate/join expressions are accepted: stacked statements,
/// line/block comments and NUL bytes are rejected before concatenation.
pub fn validate_sql_fragment<'a>(
    label: &str,
    value: Option<&'a str>,
) -> Result<Option<&'a str>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.contains('\0') {
        return Err(format!("invalid {label}: NUL byte is not allowed"));
    }
    if trimmed.contains(';') {
        return Err(format!(
            "invalid {label}: stacked statements are not allowed"
        ));
    }
    if trimmed.contains("--") || trimmed.contains("/*") || trimmed.contains("*/") {
        return Err(format!("invalid {label}: SQL comments are not allowed"));
    }
    Ok(Some(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_quoting_per_dialect() {
        assert_eq!(quote_ident(Driver::Postgres, r#"a"b"#), r#""a""b""#);
        assert_eq!(quote_ident(Driver::MySql, "a`b"), "`a``b`");
        assert_eq!(
            quote_qualified(Driver::DuckDb, &["main", "events"]),
            r#""main"."events""#
        );
        assert_eq!(
            quote_qualified(Driver::MySql, &["app", "customers"]),
            "`app`.`customers`"
        );
    }

    #[test]
    fn mysql_literal_escaping() {
        assert_eq!(string_literal(Driver::MySql, r"a\b'c"), r"'a\\b''c'");
        assert_eq!(string_literal(Driver::Postgres, r"a\b'c"), r"'a\b''c'");
        assert_eq!(string_literal(Driver::DuckDb, "it's"), "'it''s'");
    }

    #[test]
    fn dialect_casts_and_uuid_functions() {
        assert_eq!(text_cast(Driver::Postgres, "x"), "x::text");
        assert_eq!(text_cast(Driver::MySql, "x"), "CONVERT(x USING utf8mb4)");
        assert_eq!(text_cast(Driver::DuckDb, "x"), "CAST(x AS VARCHAR)");
        assert_eq!(uuid_expr(Driver::Postgres), "gen_random_uuid()");
        assert_eq!(uuid_expr(Driver::MySql), "UUID()");
        assert_eq!(uuid_expr(Driver::DuckDb), "uuid()");
        assert!(supports_ilike(Driver::Postgres));
        assert!(supports_ilike(Driver::DuckDb));
        assert!(!supports_ilike(Driver::MySql));
    }

    #[test]
    fn order_by_validation() {
        assert_eq!(
            order_by_clause(Driver::Postgres, Some("created_at"), "DESC"),
            Some(r#" ORDER BY "created_at" DESC"#.to_string())
        );
        assert_eq!(
            order_by_clause(Driver::MySql, Some("c.id"), "asc"),
            Some(" ORDER BY `c`.`id` ASC".to_string())
        );
        assert_eq!(
            order_by_clause(Driver::DuckDb, Some("id; DROP TABLE x"), "ASC"),
            None
        );
        assert_eq!(
            order_by_clause(Driver::Postgres, Some("a.b.c"), "ASC"),
            None
        );
        assert_eq!(order_by_clause(Driver::Postgres, None, "ASC"), None);
    }

    #[test]
    fn sql_fragment_guard_rejects_stacked_statements_and_comments() {
        assert!(validate_sql_fragment("whereClause", Some("id > 10 AND name = 'a-b'")).is_ok());
        assert!(
            validate_sql_fragment("whereClause", None)
                .unwrap()
                .is_none()
        );
        assert!(
            validate_sql_fragment("whereClause", Some("  "))
                .unwrap()
                .is_none()
        );
        assert!(validate_sql_fragment("whereClause", Some("1=1; DROP TABLE users")).is_err());
        assert!(validate_sql_fragment("joinClause", Some("JOIN t ON t.id = a.id --")).is_err());
        assert!(validate_sql_fragment("joinClause", Some("/* x */ JOIN t ON 1=1")).is_err());
        assert!(validate_sql_fragment("whereClause", Some("id=1\0")).is_err());
    }
}
