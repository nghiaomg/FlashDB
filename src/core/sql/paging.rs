//! Keeping the pages of a long read apart. A database gives rows without an
//! `ORDER BY` in any order it likes, so two pages of one read can overlap; a
//! read of one table is ordered by the table's primary key instead.

use super::lexer::{Kind, tokenize};
use super::quote::{quote_ident, string_literal};
use crate::core::model::driver::Driver;
use crate::core::security::read_only::calls;

/// The one table a plain read takes its rows from.
#[derive(Debug, PartialEq, Eq)]
pub struct Source {
    /// The table as written: `[schema, table]` or `[table]`, quoted or not.
    pub name: Vec<String>,
    /// What the statement calls it: the alias, else the table's own name.
    pub reference: String,
    /// The statement without its closing `;`.
    body: String,
}

/// Words that make a read more than rows of one table in some order.
const MORE_THAN_ROWS: [&str; 12] = [
    "distinct",
    "group",
    "having",
    "window",
    "union",
    "intersect",
    "except",
    "order",
    "limit",
    "offset",
    "fetch",
    "join",
];

/// Reads `SELECT … FROM [schema.]table [[AS] alias] [WHERE …]`. Anything else
/// is `None`.
pub fn plain_read(driver: Driver, statement: &str) -> Option<Source> {
    let mut depth = 0i32;
    let mut body = String::new();
    // The tokens outside every pair of parentheses, comments and space aside.
    let mut top: Vec<(Kind, &str)> = Vec::new();
    for (kind, text) in tokenize(driver, statement) {
        match (kind, text) {
            (Kind::Punct, ";") if depth == 0 => continue,
            (Kind::Punct, "(") => {
                if depth == 0 {
                    top.push((kind, text));
                }
                depth += 1;
            }
            (Kind::Punct, ")") => depth -= 1,
            (Kind::Comment | Kind::Space, _) => {}
            _ if depth == 0 => top.push((kind, text)),
            _ => {}
        }
        body.push_str(text);
    }
    let word = |index: usize, expected: &str| {
        top.get(index)
            .is_some_and(|(kind, text)| *kind == Kind::Word && text.eq_ignore_ascii_case(expected))
    };
    let named = |index: usize| {
        top.get(index)
            .filter(|(kind, _)| matches!(kind, Kind::Word | Kind::Quoted))
            .map(|(_, text)| text.to_string())
    };
    let more = top.iter().any(|(kind, text)| {
        *kind == Kind::Word && MORE_THAN_ROWS.iter().any(|w| text.eq_ignore_ascii_case(w))
    });
    if !word(0, "select") || more {
        return None;
    }
    let from = (1..top.len()).find(|&index| word(index, "from"))?;
    if (from + 1..top.len()).any(|index| word(index, "from")) || word(from + 1, "only") {
        return None;
    }
    let mut name = vec![named(from + 1)?];
    let mut next = from + 2;
    if top.get(next).is_some_and(|(_, text)| *text == ".") {
        name.push(named(next + 1)?);
        next += 2;
    }
    let mut alias = None;
    if word(next, "as") {
        alias = Some(named(next + 1)?);
        next += 2;
    } else if !word(next, "where") && named(next).is_some() {
        alias = named(next);
        next += 1;
    }
    // Only a filter may follow: a `,` or `(` would be another source of rows.
    if next < top.len() && !word(next, "where") {
        return None;
    }
    Some(Source {
        reference: alias.unwrap_or_else(|| name.last().cloned().unwrap_or_default()),
        name,
        body: body.trim().to_string(),
    })
}

impl Source {
    /// The statement ordered by `columns` of its table, or `None` without any.
    pub fn ordered_by(&self, driver: Driver, columns: &[String]) -> Option<String> {
        if columns.is_empty() {
            return None;
        }
        // Qualified, so that an output column of the same name is not meant.
        let order: Vec<String> = columns
            .iter()
            .map(|column| format!("{}.{}", self.reference, quote_ident(driver, column)))
            .collect();
        // On its own line, past any comment the statement ends with.
        Some(format!("{}\nORDER BY {}", self.body, order.join(", ")))
    }
}

/// Asks the catalog whether `statement` can reach a function of the database's
/// own that writes, which its words do not show. Answers `yes` or `no` in the
/// column `writes`; `None` where a database has no such functions.
pub fn writer_check(driver: Driver, statement: &str) -> Option<String> {
    let tokens = tokenize(driver, statement);
    let literals = |names: Vec<String>| {
        names
            .iter()
            .map(|name| string_literal(driver, name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let called = literals(calls(&tokens).collect());
    let named = literals(
        tokens
            .iter()
            .filter(|(kind, _)| matches!(kind, Kind::Word | Kind::Quoted))
            .map(|(_, text)| unquoted(text).to_lowercase())
            .collect(),
    );
    match driver {
        Driver::Postgres => Some(fill(
            POSTGRES_WRITERS,
            &[("{called}", &called), ("{named}", &named)],
        )),
        Driver::MySql => {
            let or_null = |list: String| match list.is_empty() {
                true => "NULL".to_string(),
                false => list,
            };
            Some(fill(
                MYSQL_WRITERS,
                &[("{called}", &or_null(called)), ("{named}", &or_null(named))],
            ))
        }
        _ => None,
    }
}

/// Puts each value in place of its mark in one pass. A value is never read
/// for marks itself, so a name that spells `{named}` stays a name.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        match values.iter().find(|(mark, _)| tail.starts_with(mark)) {
            Some((mark, value)) => {
                out.push_str(value);
                rest = &tail[mark.len()..];
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Only a volatile function can write. One is reached by its name, through a
/// view or a row policy of what the statement reads, or behind an operator or
/// a cast.
const POSTGRES_WRITERS: &str = "\
WITH RECURSIVE own AS (
  SELECT p.oid, lower(p.proname) AS name FROM pg_proc p
  WHERE p.provolatile = 'v'
    AND p.pronamespace NOT IN ('pg_catalog'::regnamespace, 'information_schema'::regnamespace)
    AND p.prorettype NOT IN ('trigger'::regtype, 'event_trigger'::regtype)
    AND NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.classid = 'pg_proc'::regclass
                    AND e.objid = p.oid AND e.deptype = 'e')
), seen(oid) AS (
  SELECT c.oid FROM pg_class c WHERE lower(c.relname) = ANY(ARRAY[{named}]::text[])
    AND c.relnamespace NOT IN ('pg_catalog'::regnamespace, 'information_schema'::regnamespace)
  UNION
  SELECT d.refobjid FROM seen s JOIN pg_rewrite w ON w.ev_class = s.oid
    JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = w.oid
    AND d.refclassid = 'pg_class'::regclass
)
SELECT CASE WHEN
  EXISTS (SELECT 1 FROM own WHERE name = ANY(ARRAY[{called}]::text[]))
  OR EXISTS (SELECT 1 FROM seen s JOIN pg_rewrite w ON w.ev_class = s.oid
       JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = w.oid
       AND d.refclassid = 'pg_proc'::regclass JOIN own ON own.oid = d.refobjid)
  OR EXISTS (SELECT 1 FROM seen s JOIN pg_policy y ON y.polrelid = s.oid
       JOIN pg_depend d ON d.classid = 'pg_policy'::regclass AND d.objid = y.oid
       AND d.refclassid = 'pg_proc'::regclass JOIN own ON own.oid = d.refobjid)
  OR EXISTS (SELECT 1 FROM pg_operator o JOIN own ON own.oid = o.oprcode)
  OR EXISTS (SELECT 1 FROM pg_cast t JOIN own ON own.oid = t.castfunc)
THEN 'yes' ELSE 'no' END AS writes";

/// Any stored function may write; a view may call one.
const MYSQL_WRITERS: &str = "\
SELECT CASE WHEN
  EXISTS (SELECT 1 FROM information_schema.routines WHERE routine_type = 'FUNCTION'
          AND routine_schema NOT IN ('sys', 'mysql') AND LOWER(routine_name) IN ({called}))
  OR (EXISTS (SELECT 1 FROM information_schema.routines WHERE routine_type = 'FUNCTION'
              AND routine_schema NOT IN ('sys', 'mysql'))
      AND EXISTS (SELECT 1 FROM information_schema.views WHERE LOWER(table_name) IN ({named})
                  AND table_schema NOT IN ('sys', 'mysql', 'information_schema')))
THEN 'yes' ELSE 'no' END AS writes";

/// Whether `statement` may add to what [`writer_check`] would find, so that
/// its answer for a later statement of the script is not yet to be had.
pub fn changes_schema(driver: Driver, statement: &str) -> bool {
    tokenize(driver, statement)
        .iter()
        .find(|(kind, _)| *kind == Kind::Word)
        .is_some_and(|(_, word)| {
            ["create", "alter", "do", "call", "rename"]
                .iter()
                .any(|verb| word.eq_ignore_ascii_case(verb))
        })
}

/// A name as the catalog stores it, quotes taken off.
pub fn unquoted(name: &str) -> String {
    for (open, close) in [('"', '"'), ('`', '`')] {
        if let Some(inner) = name
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
        {
            return inner.replace(&format!("{close}{close}"), &close.to_string());
        }
    }
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(sql: &str) -> Option<(Vec<String>, String)> {
        plain_read(Driver::Postgres, sql).map(|source| (source.name, source.reference))
    }

    fn names(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn a_read_of_one_table_is_recognised() {
        assert_eq!(
            read("select * from users"),
            Some((names(&["users"]), "users".into()))
        );
        assert_eq!(
            read("SELECT a, (select max(x) from t) FROM public.\"Orders\" o WHERE a > 1;"),
            Some((names(&["public", "\"Orders\""]), "o".into()))
        );
        assert_eq!(
            read("select * from users as u where id in (select user_id from orders) -- all"),
            Some((names(&["users"]), "u".into()))
        );
    }

    #[test]
    fn anything_more_than_one_table_is_left_alone() {
        for sql in [
            "select * from a join b on a.id = b.id",
            "select * from a, b",
            "select * from (select 1) x",
            "select * from generate_series(1, 9) n",
            "select distinct city from users",
            "select city from users group by city",
            "select * from users order by name",
            "select * from users union select * from admins",
            "select * from only users",
            "with a as (select 1) select * from a",
            "select 1",
        ] {
            assert_eq!(read(sql), None, "{sql}");
        }
    }

    #[test]
    fn a_name_that_spells_a_mark_is_not_filled_again() {
        assert_eq!(
            fill(
                "a {called} b {named}",
                &[("{called}", "'{named}'"), ("{named}", "'x'")]
            ),
            "a '{named}' b 'x'"
        );
        let sql = writer_check(Driver::Postgres, r#"SELECT "{named}"(1)"#).unwrap();
        assert!(sql.contains("ARRAY['{named}']::text[]"), "{sql}");
        assert!(
            !sql.contains("{called}") && !sql.contains("{named}]"),
            "{sql}"
        );
    }

    #[test]
    fn the_key_is_added_past_the_filter_and_qualified() {
        let source = plain_read(
            Driver::Postgres,
            "select name as id from users u where a = 1; -- x",
        )
        .unwrap();
        assert_eq!(
            source
                .ordered_by(Driver::Postgres, &names(&["id", "Part"]))
                .unwrap(),
            "select name as id from users u where a = 1 -- x\nORDER BY u.\"id\", u.\"Part\""
        );
        assert_eq!(source.ordered_by(Driver::Postgres, &[]), None);
        assert_eq!(unquoted("\"a\"\"b\""), "a\"b");
        assert_eq!(unquoted("`t`"), "t");
        assert_eq!(unquoted("plain"), "plain");
    }
}
