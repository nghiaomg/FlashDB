//! What depends on a PostgreSQL table or column, read before dropping or
//! changing it.

use crate::core::model::driver::Driver;
use crate::core::sql::dialect::{quote_ident, string_literal};

/// Rows of (`kind`, `name`, `detail`, `statement`). `statement` is what has to
/// run first for the drop to succeed; empty for objects that go with it.
pub fn dependents_sql(schema: &str, table: &str, column: &str) -> String {
    let text = |value: &str| string_literal(Driver::Postgres, value);
    let target = format!(
        "{}.{}",
        quote_ident(Driver::Postgres, schema),
        quote_ident(Driver::Postgres, table)
    );
    let oid = format!("{}::regclass", text(&target));
    // The column's number, or nothing to filter on for a whole table.
    let on_column = |array: &str| {
        if column.is_empty() {
            String::new()
        } else {
            format!(
                " AND (SELECT attnum FROM pg_attribute WHERE attrelid = {oid} AND attname = {}) = ANY({array})",
                text(column)
            )
        }
    };
    let view_column = on_column("ARRAY[d.refobjsubid::int2]");
    let fk_column = on_column("c.confkey");
    let own_fk_column = on_column("c.conkey");
    let index_column = on_column("i.indkey::int2[]");
    format!(
        "WITH RECURSIVE views(oid, depth) AS (\n\
           SELECT r.ev_class, 1 FROM pg_depend d JOIN pg_rewrite r ON r.oid = d.objid\n\
           WHERE d.classid = 'pg_rewrite'::regclass AND d.refclassid = 'pg_class'::regclass\n\
             AND d.refobjid = {oid} AND r.ev_class <> d.refobjid{view_column}\n\
           UNION\n\
           SELECT r.ev_class, v.depth + 1 FROM views v\n\
           JOIN pg_depend d ON d.refobjid = v.oid AND d.classid = 'pg_rewrite'::regclass\n\
           JOIN pg_rewrite r ON r.oid = d.objid WHERE r.ev_class <> v.oid\n\
         ), found AS (\n\
           SELECT 1 AS rank, max(depth) AS depth, 'view' AS kind, oid::regclass::text AS name,\n\
             '' AS detail,\n\
             format('DROP %sVIEW %s;', CASE WHEN (SELECT relkind FROM pg_class p WHERE p.oid = v.oid) = 'm'\n\
               THEN 'MATERIALIZED ' ELSE '' END, oid::regclass) AS statement\n\
           FROM views v GROUP BY oid\n\
           UNION ALL\n\
           SELECT 2, 0, 'foreign key', c.conname::text,\n\
             c.conrelid::regclass::text || ': ' || pg_get_constraintdef(c.oid),\n\
             format('ALTER TABLE %s DROP CONSTRAINT %I;', c.conrelid::regclass, c.conname)\n\
           FROM pg_constraint c\n\
           WHERE c.contype = 'f' AND c.confrelid = {oid} AND c.conrelid <> c.confrelid{fk_column}\n\
           UNION ALL\n\
           SELECT 3, 0, 'own foreign key', c.conname::text, pg_get_constraintdef(c.oid), ''\n\
           FROM pg_constraint c WHERE c.contype = 'f' AND c.conrelid = {oid}{own_fk_column}\n\
           UNION ALL\n\
           SELECT 4, 0, 'trigger', t.tgname::text, pg_get_triggerdef(t.oid), ''\n\
           FROM pg_trigger t WHERE t.tgrelid = {oid} AND NOT t.tgisinternal\n\
           UNION ALL\n\
           SELECT 5, 0, 'index', i.indexrelid::regclass::text, pg_get_indexdef(i.indexrelid), ''\n\
           FROM pg_index i WHERE i.indrelid = {oid}{index_column}\n\
         )\n\
         SELECT kind, name, detail, statement FROM found ORDER BY rank, depth DESC, name"
    )
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dependent {
    pub kind: String,
    pub name: String,
    pub detail: String,
    pub statement: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    None,
    Warn,
    /// Other objects break, or the drop is refused.
    Critical,
}

pub fn risk(dependents: &[Dependent]) -> Risk {
    if dependents.iter().any(|d| !d.statement.is_empty()) {
        Risk::Critical
    } else if dependents.is_empty() {
        Risk::None
    } else {
        Risk::Warn
    }
}

/// The statements that remove the table or column, dependents first.
pub fn drop_script(schema: &str, table: &str, column: &str, dependents: &[Dependent]) -> String {
    let ident = |name: &str| quote_ident(Driver::Postgres, name);
    let table = format!("{}.{}", ident(schema), ident(table));
    let mut lines: Vec<String> = dependents
        .iter()
        .filter(|d| !d.statement.is_empty())
        .map(|d| d.statement.clone())
        .collect();
    lines.push(if column.is_empty() {
        format!("DROP TABLE {table};")
    } else {
        format!("ALTER TABLE {table} DROP COLUMN {};", ident(column))
    });
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_drops_dependents_first() {
        let view = Dependent {
            statement: "DROP VIEW v;".into(),
            ..Dependent::default()
        };
        let index = Dependent::default();
        assert_eq!(risk(std::slice::from_ref(&index)), Risk::Warn);
        let all = [view, index];
        assert_eq!(risk(&all), Risk::Critical);
        assert_eq!(
            drop_script("public", "t", "c", &all),
            "DROP VIEW v;\nALTER TABLE \"public\".\"t\" DROP COLUMN \"c\";"
        );
        assert!(dependents_sql("public", "t", "a'b").contains("'a''b'"));
    }
}
