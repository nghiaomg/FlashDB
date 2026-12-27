//! PostgreSQL administration: catalog queries, table health and the DDL the
//! designer writes. Port of the parts of `lib/pgAdminSuite.ts` the UI uses.
//! Scripts are opened in a query tab to be read before they run.

use crate::core::model::driver::Driver;
use crate::core::sql::dialect::{quote_ident, quote_qualified};
use crate::core::sql::quote::string_literal;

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
    /// `table(column)` or `schema.table(column)` for a foreign key.
    pub references: String,
    /// One of [`ON_DELETE`]; empty leaves the server's default.
    pub on_delete: &'static str,
}

pub const ON_DELETE: [&str; 4] = ["", "CASCADE", "SET NULL", "RESTRICT"];
pub const PRIVILEGES: [&str; 4] = ["SELECT", "INSERT", "UPDATE", "DELETE"];

fn ident(name: &str) -> String {
    quote_ident(Driver::Postgres, name.trim())
}

/// `FOREIGN KEY (column) REFERENCES …`; `None` when `references` is not
/// `[schema.]table(column)`.
pub fn foreign_key(column: &str, references: &str, on_delete: &str) -> Option<String> {
    let (target, rest) = references.trim().split_once('(')?;
    let columns: Vec<String> = rest
        .strip_suffix(')')?
        .split(',')
        .map(str::trim)
        .filter(|column| !column.is_empty())
        .map(ident)
        .collect();
    let (schema, table) = target.trim().split_once('.').unwrap_or(("", target.trim()));
    if column.trim().is_empty() || table.trim().is_empty() || columns.is_empty() {
        return None;
    }
    let mut clause = format!(
        "FOREIGN KEY ({}) REFERENCES {} ({})",
        ident(column),
        qualified(schema, table),
        columns.join(", ")
    );
    if !on_delete.is_empty() {
        clause += &format!(" ON DELETE {on_delete}");
    }
    Some(clause)
}

fn column_definition(column: &ColumnSpec) -> String {
    let mut line = format!("{} {}", ident(&column.name), column.data_type.trim());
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
}

/// One change of `ALTER TABLE`. Renames are not here: PostgreSQL does not
/// allow them next to other changes.
#[derive(Debug, Clone)]
pub enum Change {
    AddColumn(ColumnSpec),
    DropColumn(String),
    ChangeType(String, String),
    SetNotNull(String),
    DropNotNull(String),
    SetDefault(String, String),
    DropDefault(String),
    AddForeignKey {
        column: String,
        references: String,
        on_delete: &'static str,
    },
    DropConstraint(String),
}

impl Change {
    /// The action as SQL; `None` while something is missing.
    pub fn clause(&self) -> Option<String> {
        let given = |text: &str| !text.trim().is_empty();
        let alter = |column: &str, action: String| {
            given(column).then(|| format!("ALTER COLUMN {} {action}", ident(column)))
        };
        match self {
            Change::AddColumn(column) => (given(&column.name) && given(&column.data_type))
                .then(|| format!("ADD COLUMN {}", column_definition(column))),
            Change::DropColumn(column) => {
                given(column).then(|| format!("DROP COLUMN {}", ident(column)))
            }
            Change::ChangeType(column, kind) => given(kind)
                .then(|| alter(column, format!("TYPE {}", kind.trim())))
                .flatten(),
            Change::SetNotNull(column) => alter(column, "SET NOT NULL".to_string()),
            Change::DropNotNull(column) => alter(column, "DROP NOT NULL".to_string()),
            Change::SetDefault(column, value) => given(value)
                .then(|| alter(column, format!("SET DEFAULT {}", value.trim())))
                .flatten(),
            Change::DropDefault(column) => alter(column, "DROP DEFAULT".to_string()),
            Change::AddForeignKey {
                column,
                references,
                on_delete,
            } => foreign_key(column, references, on_delete).map(|key| format!("ADD {key}")),
            Change::DropConstraint(name) => {
                given(name).then(|| format!("DROP CONSTRAINT {}", ident(name)))
            }
        }
    }
}

pub fn alter_table(schema: &str, table: &str, changes: &[Change]) -> Option<String> {
    let clauses: Option<Vec<String>> = changes.iter().map(Change::clause).collect();
    let clauses = clauses.filter(|clauses| !clauses.is_empty())?;
    Some(format!(
        "ALTER TABLE {}\n  {};",
        qualified(schema, table),
        clauses.join(",\n  ")
    ))
}

/// `CREATE ROLE`. The password is part of the statement, so the script must
/// run without being shown, saved or logged by this app.
pub fn create_role(
    name: &str,
    password: &str,
    login: bool,
    create_db: bool,
    create_role: bool,
) -> Option<String> {
    if name.trim().is_empty() {
        return None;
    }
    let mut sql = format!("CREATE ROLE {} WITH", ident(name));
    sql += if login { " LOGIN" } else { " NOLOGIN" };
    if create_db {
        sql += " CREATEDB";
    }
    if create_role {
        sql += " CREATEROLE";
    }
    if !password.is_empty() {
        sql += &format!(" PASSWORD {}", string_literal(Driver::Postgres, password));
    }
    Some(sql + ";")
}

/// `GRANT` or `REVOKE` on one table, or on every table of the schema when
/// `table` is empty.
pub fn grant(
    role: &str,
    schema: &str,
    table: &str,
    privileges: &[&str],
    revoke: bool,
) -> Option<String> {
    if role.trim().is_empty() || schema.trim().is_empty() || privileges.is_empty() {
        return None;
    }
    let target = if table.is_empty() {
        format!("ALL TABLES IN SCHEMA {}", ident(schema))
    } else {
        format!("TABLE {}", qualified(schema, table))
    };
    // PUBLIC is a keyword, not a role of that name.
    let role = if role.trim().eq_ignore_ascii_case("public") {
        "PUBLIC".to_string()
    } else {
        ident(role)
    };
    let (verb, to) = if revoke {
        ("REVOKE", "FROM")
    } else {
        ("GRANT", "TO")
    };
    Some(format!(
        "{verb} {} ON {target} {to} {role};",
        privileges.join(", ")
    ))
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
        .map(|column| column_definition(column))
        .collect();
    // One constraint covers a key of any number of columns.
    if !keys.is_empty() {
        lines.push(format!("PRIMARY KEY ({})", keys.join(", ")));
    }
    for column in &columns {
        if !column.references.trim().is_empty() {
            lines.push(foreign_key(
                &column.name,
                &column.references,
                column.on_delete,
            )?);
        }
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

    #[test]
    fn foreign_keys_alter_roles_and_grants() {
        assert_eq!(
            foreign_key("user_id", "public.users(id)", "CASCADE").unwrap(),
            "FOREIGN KEY (\"user_id\") REFERENCES \"public\".\"users\" (\"id\") ON DELETE CASCADE"
        );
        assert_eq!(foreign_key("a", "users", ""), None);
        let changes = [
            Change::DropColumn("old".to_string()),
            Change::ChangeType("n".to_string(), "bigint".to_string()),
        ];
        assert_eq!(
            alter_table("s", "t", &changes).unwrap(),
            "ALTER TABLE \"s\".\"t\"\n  DROP COLUMN \"old\",\n  ALTER COLUMN \"n\" TYPE bigint;"
        );
        assert_eq!(alter_table("s", "t", &[]), None);
        assert_eq!(
            create_role("app", "a'b", true, false, false).unwrap(),
            "CREATE ROLE \"app\" WITH LOGIN PASSWORD 'a''b';"
        );
        assert_eq!(
            grant("public", "s", "", &["SELECT"], false).unwrap(),
            "GRANT SELECT ON ALL TABLES IN SCHEMA \"s\" TO PUBLIC;"
        );
        assert_eq!(grant("r", "s", "t", &[], true), None);
    }
}
