//! Schema and query anti-patterns. Port of `src/lib/schemaLinter.ts`.

use crate::core::model::driver::Driver;
use crate::core::model::snapshot::TableInfo;
use crate::core::sql::dialect::{quote_ident, quote_qualified};
use crate::core::sql::split::split_sql_statements;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Critical,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// Message key under `lint.`.
    pub code: &'static str,
    pub severity: Severity,
    pub target: String,
    pub fix: Option<String>,
}

const MONEY_NAMES: [&str; 6] = ["amount", "price", "total", "balance", "salary", "cost"];
const FLOAT_TYPES: [&str; 3] = ["float", "double", "real"];

fn finding(code: &'static str, severity: Severity, target: String, fix: Option<String>) -> Finding {
    Finding {
        code,
        severity,
        target,
        fix,
    }
}

fn lint_table(driver: Driver, table: &TableInfo, found: &mut Vec<Finding>) {
    let label = format!("{}.{}", table.schema, table.name);
    let quoted = quote_qualified(driver, &table.schema, &table.name);
    if table.primary_key.is_empty() {
        let candidate = table
            .columns
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("id"))
            .or(table.columns.first());
        let fix = candidate.map(|(name, _)| {
            format!(
                "ALTER TABLE {quoted} ADD PRIMARY KEY ({});",
                quote_ident(driver, name)
            )
        });
        found.push(finding(
            "noPrimaryKey",
            Severity::Critical,
            label.clone(),
            fix,
        ));
        if table.rows.is_some_and(|rows| rows > 1_000_000) {
            found.push(finding(
                "largeNoKey",
                Severity::Warning,
                label.clone(),
                None,
            ));
        }
    }
    for key in &table.foreign_keys {
        if !table
            .indexed
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&key.column))
        {
            let fix = format!(
                "CREATE INDEX {} ON {quoted} ({});",
                quote_ident(driver, &format!("idx_{}_{}", table.name, key.column)),
                quote_ident(driver, &key.column)
            );
            let target = format!("{label}.{}", key.column);
            found.push(finding(
                "unindexedKey",
                Severity::Critical,
                target,
                Some(fix),
            ));
        }
    }
    for (column, kind) in &table.columns {
        let name = column.to_ascii_lowercase();
        let kind = kind.to_ascii_lowercase();
        if MONEY_NAMES.iter().any(|part| name.contains(part))
            && FLOAT_TYPES.iter().any(|part| kind.contains(part))
        {
            let column_name = quote_ident(driver, column);
            let fix = if driver == Driver::MySql {
                format!("ALTER TABLE {quoted} MODIFY COLUMN {column_name} DECIMAL(18, 2);")
            } else {
                format!("ALTER TABLE {quoted} ALTER COLUMN {column_name} TYPE NUMERIC(18, 2);")
            };
            let target = format!("{label}.{column}");
            found.push(finding("floatMoney", Severity::Critical, target, Some(fix)));
        }
    }
    // Only these two engines report estimates.
    if table.rows.is_none() && matches!(driver, Driver::Postgres | Driver::MySql) {
        let verb = if driver == Driver::MySql {
            "ANALYZE TABLE"
        } else {
            "ANALYZE"
        };
        let fix = format!("{verb} {quoted};");
        found.push(finding("noStats", Severity::Info, label, Some(fix)));
    }
}

fn lint_query(statement: &str, found: &mut Vec<Finding>) {
    let compact = statement.split_whitespace().collect::<Vec<_>>().join(" ");
    let upper = compact.to_uppercase();
    let target: String = compact.chars().take(80).collect();
    let words: Vec<&str> = upper
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .collect();
    let mut add = |code, severity| found.push(finding(code, severity, target.clone(), None));
    if upper.contains("SELECT *") {
        add("selectStar", Severity::Warning);
    }
    if upper.contains("LIKE '%") {
        add("leadingWildcard", Severity::Warning);
    }
    let deep = words.windows(2).any(|pair| {
        pair[0] == "OFFSET" && pair[1].parse::<u64>().is_ok_and(|offset| offset >= 1000)
    });
    if deep {
        add("deepOffset", Severity::Warning);
    }
    if matches!(words.first(), Some(&"UPDATE" | &"DELETE")) && !words.contains(&"WHERE") {
        add("unguardedWrite", Severity::Critical);
    }
}

/// Findings for the tables and for each statement of `sql`, worst first.
pub fn lint(driver: Driver, tables: &[TableInfo], sql: &str) -> Vec<Finding> {
    let mut found = Vec::new();
    for table in tables {
        lint_table(driver, table, &mut found);
    }
    for statement in split_sql_statements(driver, sql) {
        lint_query(&statement, &mut found);
    }
    found.sort_by_key(|finding| finding.severity);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::snapshot::ForeignKey;

    fn codes(findings: &[Finding]) -> Vec<&str> {
        findings.iter().map(|f| f.code).collect()
    }

    #[test]
    fn flags_keys_indexes_and_float_money() {
        let table = TableInfo {
            schema: "s".to_string(),
            name: "orders".to_string(),
            columns: vec![("total".to_string(), "double precision".to_string())],
            foreign_keys: vec![ForeignKey {
                column: "total".to_string(),
                ..ForeignKey::default()
            }],
            ..TableInfo::default()
        };
        let found = lint(Driver::Postgres, &[table], "");
        assert_eq!(
            codes(&found),
            ["noPrimaryKey", "unindexedKey", "floatMoney", "noStats"]
        );
        assert_eq!(
            found[0].fix.as_deref(),
            Some(r#"ALTER TABLE "s"."orders" ADD PRIMARY KEY ("total");"#)
        );
    }

    #[test]
    fn flags_risky_statements_only() {
        let found = lint(
            Driver::MySql,
            &[],
            "select * from t where a like '%x' limit 5 offset 5000; delete from t; delete from t where id = 1",
        );
        assert_eq!(
            codes(&found),
            [
                "unguardedWrite",
                "selectStar",
                "leadingWildcard",
                "deepOffset"
            ]
        );
    }
}
