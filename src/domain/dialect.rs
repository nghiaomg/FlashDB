//! Per-engine SQL dialect rules used by the UI (quoting, casts, operators,
//! default schema). Port of the former `src/lib/dialect.ts`.

use crate::backend::db::Driver;

/// How an engine is shown and queried: relational SQL, documents, or keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    Sql,
    Document,
    KeyValue,
}

pub fn driver_label(driver: Driver) -> &'static str {
    match driver {
        Driver::Postgres => "PostgreSQL",
        Driver::MySql => "MySQL",
        Driver::DuckDb => "DuckDB",
        Driver::MongoDb => "MongoDB",
        Driver::Redis => "Redis",
    }
}

pub fn engine_kind(driver: Driver) -> EngineKind {
    match driver {
        Driver::Postgres | Driver::MySql | Driver::DuckDb => EngineKind::Sql,
        Driver::MongoDb => EngineKind::Document,
        Driver::Redis => EngineKind::KeyValue,
    }
}

pub fn is_sql(driver: Driver) -> bool {
    engine_kind(driver) == EngineKind::Sql
}

/// Redis logical databases are shown as `db0`..`dbN`.
fn redis_schema(database: &str) -> String {
    let raw = database.trim();
    let body = if raw.to_ascii_lowercase().starts_with("db") {
        &raw[2..]
    } else {
        raw
    };
    let index = if !body.is_empty() && body.chars().all(|c| c.is_ascii_digit()) {
        body
    } else {
        "0"
    };
    format!("db{index}")
}

pub fn default_schema(driver: Driver, database: &str) -> String {
    match driver {
        Driver::Postgres => "public".to_string(),
        Driver::MySql => database.to_string(),
        Driver::DuckDb => "main".to_string(),
        Driver::MongoDb => {
            if database.is_empty() {
                "test".to_string()
            } else {
                database.to_string()
            }
        }
        Driver::Redis => redis_schema(database),
    }
}

/// Quotes one identifier. A dotted name is quoted part by part, as the
/// former TypeScript dialect did.
pub fn quote_ident(driver: Driver, name: &str) -> String {
    let (quote, escape) = match driver {
        Driver::MySql => ('`', "``"),
        Driver::Postgres | Driver::DuckDb => ('"', "\"\""),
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

pub fn string_literal(driver: Driver, value: &str) -> String {
    match driver {
        Driver::MySql => format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''")),
        _ => format!("'{}'", value.replace('\'', "''")),
    }
}

pub fn text_cast(driver: Driver, expression: &str) -> String {
    match driver {
        Driver::Postgres => format!("{expression}::text"),
        Driver::MySql => format!("CONVERT({expression} USING utf8mb4)"),
        Driver::DuckDb => format!("CAST({expression} AS VARCHAR)"),
        Driver::MongoDb | Driver::Redis => expression.to_string(),
    }
}

pub fn json_cast(driver: Driver, literal: &str) -> String {
    match driver {
        Driver::Postgres => format!("{literal}::jsonb"),
        Driver::MySql => format!("CAST({literal} AS JSON)"),
        Driver::DuckDb => format!("{literal}::JSON"),
        Driver::MongoDb | Driver::Redis => literal.to_string(),
    }
}

pub fn uuid_expr(driver: Driver) -> &'static str {
    crate::backend::db::uuid_expr(driver)
}

pub fn supports_ilike(driver: Driver) -> bool {
    crate::backend::db::supports_ilike(driver)
}
