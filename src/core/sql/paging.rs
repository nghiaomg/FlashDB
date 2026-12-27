//! Keeping the pages of a long read apart. A database gives rows without an
//! `ORDER BY` in any order it likes, so two pages of one read can overlap; a
//! read of one table is ordered by the table's primary key instead.

use super::lexer::{Kind, tokenize};
use super::quote::quote_ident;
use crate::core::model::driver::Driver;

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
