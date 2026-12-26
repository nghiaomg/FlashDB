//! PostgreSQL administration: catalog queries, table health and the DDL the
//! designer writes. Port of the parts of `lib/pgAdminSuite.ts` the UI uses.
//! Scripts are opened in a query tab to be read before they run.

use crate::backend::db::Driver;
use crate::domain::dialect::{quote_ident, quote_qualified};

/// Sizes and dead rows of user tables, worst first. A table is worth a vacuum
/// from 1000 dead rows or a fifth of its rows. Columns starting with `_` are
/// for the actions and are not shown.
pub const HEALTH_SQL: &str = r#"
SELECT
  schemaname || '.' || relname AS "Table",
  pg_size_pretty(pg_total_relation_size(relid)) AS "Size",
  n_dead_tup AS "Dead rows",
  coalesce(round(100.0 * n_dead_tup / nullif(n_live_tup + n_dead_tup, 0), 1), 0) AS "Dead %",
  schemaname AS "_schema",
  relname AS "_table",
  (n_dead_tup >= 1000 OR n_dead_tup > 0.2 * (n_live_tup + n_dead_tup)) AS "_advised"
FROM pg_stat_user_tables
ORDER BY n_dead_tup DESC, pg_total_relation_size(relid) DESC
LIMIT 100;
"#;

pub const ROLES_SQL: &str = r#"
SELECT
  r.rolname AS "Role",
  r.rolcanlogin AS "Login",
  r.rolsuper AS "Superuser",
  r.rolcreatedb AS "Create DB",
  r.rolcreaterole AS "Create role",
  (SELECT string_agg(g.rolname, ', ' ORDER BY g.rolname)
     FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid
    WHERE m.member = r.oid) AS "Member of"
FROM pg_roles r
WHERE r.rolname !~ '^pg_'
ORDER BY r.rolname;
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Catalog {
    #[default]
    Views,
    MaterializedViews,
    Functions,
    Triggers,
    Sequences,
    Enums,
    Extensions,
}

impl Catalog {
    pub const ALL: [Catalog; 7] = [
        Catalog::Views,
        Catalog::MaterializedViews,
        Catalog::Functions,
        Catalog::Triggers,
        Catalog::Sequences,
        Catalog::Enums,
        Catalog::Extensions,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Catalog::Views => "admin.views",
            Catalog::MaterializedViews => "admin.matviews",
            Catalog::Functions => "admin.functions",
            Catalog::Triggers => "admin.triggers",
            Catalog::Sequences => "admin.sequences",
            Catalog::Enums => "admin.enums",
            Catalog::Extensions => "admin.extensions",
        }
    }

    pub fn sql(self) -> &'static str {
        match self {
            Catalog::Views => {
                "SELECT schemaname AS \"Schema\", viewname AS \"Name\", definition AS \"Definition\" \
                 FROM pg_views WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2;"
            }
            Catalog::MaterializedViews => {
                "SELECT schemaname AS \"Schema\", matviewname AS \"Name\", ispopulated AS \"Populated\", \
                 definition AS \"Definition\" FROM pg_matviews ORDER BY 1, 2;"
            }
            Catalog::Functions => {
                "SELECT n.nspname AS \"Schema\", p.proname AS \"Name\", \
                 pg_get_function_identity_arguments(p.oid) AS \"Arguments\", \
                 pg_get_function_result(p.oid) AS \"Returns\" \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2;"
            }
            Catalog::Triggers => {
                "SELECT n.nspname AS \"Schema\", c.relname AS \"Table\", t.tgname AS \"Name\", \
                 pg_get_triggerdef(t.oid) AS \"Definition\" \
                 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE NOT t.tgisinternal ORDER BY 1, 2, 3;"
            }
            Catalog::Sequences => {
                "SELECT schemaname AS \"Schema\", sequencename AS \"Name\", last_value AS \"Last value\", \
                 increment_by AS \"Increment\", max_value AS \"Max\" FROM pg_sequences ORDER BY 1, 2;"
            }
            Catalog::Enums => {
                "SELECT n.nspname AS \"Schema\", t.typname AS \"Name\", \
                 string_agg(e.enumlabel, ', ' ORDER BY e.enumsortorder) AS \"Labels\" \
                 FROM pg_type t JOIN pg_enum e ON e.enumtypid = t.oid \
                 JOIN pg_namespace n ON n.oid = t.typnamespace GROUP BY 1, 2 ORDER BY 1, 2;"
            }
            Catalog::Extensions => {
                "SELECT e.extname AS \"Name\", e.extversion AS \"Version\", n.nspname AS \"Schema\" \
                 FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace ORDER BY 1;"
            }
        }
    }
}

pub fn vacuum_sql(schema: &str, table: &str) -> String {
    format!(
        "VACUUM (ANALYZE) {};",
        quote_qualified(Driver::Postgres, schema, table)
    )
}

pub fn reindex_sql(schema: &str, table: &str) -> String {
    format!(
        "REINDEX TABLE {};",
        quote_qualified(Driver::Postgres, schema, table)
    )
}

#[derive(Debug, Clone, Default)]
pub struct ColumnSpec {
    pub name: String,
    pub data_type: String,
    pub not_null: bool,
    pub primary_key: bool,
    pub unique: bool,
    /// An SQL expression, written as typed.
    pub default: String,
}

fn qualified(schema: &str, name: &str) -> String {
    if schema.trim().is_empty() {
        quote_ident(Driver::Postgres, name.trim())
    } else {
        quote_qualified(Driver::Postgres, schema.trim(), name.trim())
    }
}

/// `CREATE TABLE` for the designer's rows; rows without a name are left out.
/// `None` when there is no table name, no column, or a column without a type.
pub fn create_table(schema: &str, table: &str, columns: &[ColumnSpec]) -> Option<String> {
    let columns: Vec<&ColumnSpec> = columns
        .iter()
        .filter(|column| !column.name.trim().is_empty())
        .collect();
    if table.trim().is_empty()
        || columns.is_empty()
        || columns.iter().any(|c| c.data_type.trim().is_empty())
    {
        return None;
    }
    let keys: Vec<String> = columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| quote_ident(Driver::Postgres, column.name.trim()))
        .collect();
    let mut lines: Vec<String> = columns
        .iter()
        .map(|column| {
            let mut line = format!(
                "{} {}",
                quote_ident(Driver::Postgres, column.name.trim()),
                column.data_type.trim()
            );
            if column.not_null && !column.primary_key {
                line += " NOT NULL";
            }
            if column.unique && !column.primary_key {
                line += " UNIQUE";
            }
            if !column.default.trim().is_empty() {
                line += &format!(" DEFAULT {}", column.default.trim());
            }
            line
        })
        .collect();
    // One constraint covers a key of any number of columns.
    if !keys.is_empty() {
        lines.push(format!("PRIMARY KEY ({})", keys.join(", ")));
    }
    Some(format!(
        "CREATE TABLE {} (\n  {}\n);",
        qualified(schema, table),
        lines.join(",\n  ")
    ))
}

/// `CREATE INDEX` on comma-separated column names.
pub fn create_index(schema: &str, table: &str, columns: &str, unique: bool) -> Option<String> {
    let columns: Vec<String> = columns
        .split(',')
        .map(str::trim)
        .filter(|column| !column.is_empty())
        .map(|column| quote_ident(Driver::Postgres, column))
        .collect();
    if table.trim().is_empty() || columns.is_empty() {
        return None;
    }
    Some(format!(
        "CREATE {}INDEX CONCURRENTLY ON {} ({});",
        if unique { "UNIQUE " } else { "" },
        qualified(schema, table),
        columns.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str, primary_key: bool) -> ColumnSpec {
        ColumnSpec {
            name: name.to_string(),
            data_type: data_type.to_string(),
            not_null: true,
            primary_key,
            ..ColumnSpec::default()
        }
    }

    #[test]
    fn a_table_is_written_with_quoted_names_and_one_key() {
        let columns = [
            column("tenant", "integer", true),
            column("id", "bigint", true),
            column("na\"me", "text", false),
            column("", "", false),
        ];
        assert_eq!(
            create_table("public", "t", &columns).unwrap(),
            "CREATE TABLE \"public\".\"t\" (\n  \"tenant\" integer,\n  \"id\" bigint,\n  \
             \"na\"\"me\" text NOT NULL,\n  PRIMARY KEY (\"tenant\", \"id\")\n);"
        );
        assert_eq!(create_table("s", "", &columns), None);
        assert_eq!(create_table("s", "t", &[column("a", " ", false)]), None);
    }

    #[test]
    fn indexes_and_maintenance_quote_their_target() {
        assert_eq!(
            create_index("s", "t", "a, b", true).unwrap(),
            "CREATE UNIQUE INDEX CONCURRENTLY ON \"s\".\"t\" (\"a\", \"b\");"
        );
        assert_eq!(create_index("s", "t", " , ", false), None);
        assert_eq!(vacuum_sql("s", "t"), "VACUUM (ANALYZE) \"s\".\"t\";");
    }
}
