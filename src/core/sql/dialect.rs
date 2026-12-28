//! Per-engine SQL dialect rules used by the UI (quoting, casts, operators,
//! default schema). Port of the former `src/lib/dialect.ts`.

use crate::core::model::driver::Driver;

pub fn driver_label(driver: Driver) -> &'static str {
    match driver {
        Driver::Postgres => "PostgreSQL",
        Driver::MySql => "MySQL",
        Driver::DuckDb => "DuckDB",
        Driver::Sqlite => "SQLite",
        Driver::ClickHouse => "ClickHouse",
        Driver::MongoDb => "MongoDB",
        Driver::Redis => "Redis",
    }
}

/// Quotes one identifier. A dotted name is quoted part by part, as the
/// former TypeScript dialect did.
pub fn quote_ident(driver: Driver, name: &str) -> String {
    let (quote, escape) = match driver {
        Driver::MySql => ('`', "``"),
        Driver::Postgres | Driver::DuckDb | Driver::Sqlite | Driver::ClickHouse => ('"', "\"\""),
        Driver::MongoDb | Driver::Redis => return name.to_string(),
    };
    let quote_part = |part: &str| {
        let body = part.replace(quote, escape);
        format!("{quote}{body}{quote}")
    };
    if name.contains('.') {
        name.split('.')
            .map(quote_part)
            .collect::<Vec<_>>()
            .join(".")
    } else {
        quote_part(name)
    }
}

pub fn quote_qualified(driver: Driver, schema: &str, table: &str) -> String {
    match driver {
        Driver::MongoDb => format!("{schema}.{table}"),
        Driver::Redis => format!("{schema}:{table}"),
        _ => format!(
            "{}.{}",
            quote_ident(driver, schema),
            quote_ident(driver, table)
        ),
    }
}

/// One implementation of literal quoting, shared with `quote.rs`: ClickHouse
/// reads a backslash as an escape, so it is doubled there too.
pub fn string_literal(driver: Driver, value: &str) -> String {
    crate::core::sql::quote::string_literal(driver, value)
}

pub fn text_cast(driver: Driver, expression: &str) -> String {
    match driver {
        Driver::Postgres => format!("{expression}::text"),
        Driver::MySql => format!("CONVERT({expression} USING utf8mb4)"),
        Driver::DuckDb => format!("CAST({expression} AS VARCHAR)"),
        Driver::Sqlite => format!("CAST({expression} AS TEXT)"),
        Driver::ClickHouse => format!("CAST({expression} AS String)"),
        Driver::MongoDb | Driver::Redis => expression.to_string(),
    }
}

pub fn json_cast(driver: Driver, literal: &str) -> String {
    match driver {
        Driver::Postgres => format!("{literal}::jsonb"),
        Driver::MySql => format!("CAST({literal} AS JSON)"),
        Driver::DuckDb => format!("{literal}::JSON"),
        Driver::Sqlite => format!("json({literal})"),
        // ClickHouse's JSON is text until a column is typed so.
        Driver::ClickHouse => format!("CAST({literal} AS String)"),
        Driver::MongoDb | Driver::Redis => literal.to_string(),
    }
}

pub fn uuid_expr(driver: Driver) -> &'static str {
    crate::core::sql::quote::uuid_expr(driver)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key ending in a backslash must not escape its closing quote, and a
    /// quote in it must not end the literal, in ClickHouse as in MySQL.
    #[test]
    fn dialect_literal_cannot_break_out() {
        assert_eq!(
            string_literal(Driver::ClickHouse, r"\' OR 1=1 --"),
            r"'\\'' OR 1=1 --'"
        );
        assert_eq!(string_literal(Driver::ClickHouse, r"a\"), r"'a\\'");
        assert_eq!(string_literal(Driver::MySql, r"a\"), r"'a\\'");
        assert_eq!(string_literal(Driver::Postgres, r"a\"), r"'a\'");
        assert_eq!(string_literal(Driver::DuckDb, "it's"), "'it''s'");
    }
}
