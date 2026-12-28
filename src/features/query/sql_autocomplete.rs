//! Keyword, table and column suggestions for the SQL editor. Port of
//! `src/lib/sqlAutocomplete.ts`.

use crate::core::model::driver::Driver;
use crate::core::sql::lexer::{Kind, tokenize};
use std::collections::HashMap;

const MAX_ITEMS: usize = 12;

const KEYWORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "insert into",
    "values",
    "update",
    "set",
    "delete",
    "create table",
    "alter table",
    "drop table",
    "join",
    "left join",
    "inner join",
    "right join",
    "full join",
    "on",
    "group by",
    "order by",
    "having",
    "limit",
    "offset",
    "as",
    "and",
    "or",
    "not",
    "null",
    "is null",
    "is not null",
    "in",
    "like",
    "ilike",
    "between",
    "distinct",
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "case",
    "when",
    "then",
    "else",
    "end",
    "with",
    "union",
    "all",
    "asc",
    "desc",
    "primary key",
    "foreign key",
    "index",
    "explain",
    "analyze",
    "begin",
    "commit",
    "rollback",
    "cast",
    "extract",
    "interval",
    "returning",
];

/// Words that may follow a table name without being its alias.
const NOT_ALIASES: &[&str] = &[
    "where",
    "on",
    "inner",
    "left",
    "right",
    "full",
    "outer",
    "cross",
    "natural",
    "join",
    "as",
    "using",
    "group",
    "order",
    "having",
    "limit",
    "offset",
    "union",
    "intersect",
    "except",
    "select",
    "set",
    "values",
    "with",
    "for",
    "window",
    "and",
    "or",
    "not",
    "returning",
    "into",
    "update",
    "table",
    "from",
];

/// What is known about a connection's schema. Keys of `columns` are lowercase
/// table names.
#[derive(Debug, Clone, Default)]
pub struct Schema {
    pub tables: Vec<String>,
    pub columns: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Keyword,
    Table,
    Column,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub label: String,
    pub insert: String,
    pub kind: CompletionKind,
}

/// The word being typed (`start..cursor`, in bytes) and what may replace it.
#[derive(Debug, Default)]
pub struct Completions {
    pub start: usize,
    pub items: Vec<Suggestion>,
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !value.is_empty() && !list.iter().any(|item| item.eq_ignore_ascii_case(value)) {
        list.push(value.to_string());
    }
}

/// Tables, columns and aliases mentioned in a script.
#[derive(Debug, Default)]
pub struct Mentions {
    pub tables: Vec<String>,
    columns: Vec<String>,
    owned: HashMap<String, Vec<String>>,
    aliases: HashMap<String, String>,
}

pub fn mentions(sql: &str) -> Mentions {
    // Names only are gathered here, so one dialect's reading serves all.
    let tokens: Vec<(Kind, &str)> = tokenize(Driver::Postgres, sql)
        .into_iter()
        .filter(|(kind, _)| !matches!(kind, Kind::Space | Kind::Comment))
        .collect();
    let word = |index: usize| {
        tokens
            .get(index)
            .filter(|(kind, text)| {
                *kind == Kind::Word && !text.starts_with(|c: char| c.is_ascii_digit())
            })
            .map(|(_, text)| *text)
    };
    let is = |index: usize, expected: &str| {
        tokens
            .get(index)
            .is_some_and(|(_, text)| text.eq_ignore_ascii_case(expected))
    };
    let reserved = |text: &str| NOT_ALIASES.iter().any(|w| w.eq_ignore_ascii_case(text));
    let mut found = Mentions::default();

    for (index, token) in tokens.iter().enumerate() {
        let lower = token.1.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "from" | "join" | "into" | "update" | "table"
        ) {
            // `[schema.]table [[as] alias]`
            let mut at = index + 1;
            if is(at + 1, ".") {
                at += 2;
            }
            if let Some(table) = word(at).filter(|name| !reserved(name)) {
                push_unique(&mut found.tables, table);
                let alias_at = if is(at + 1, "as") { at + 2 } else { at + 1 };
                if let Some(alias) = word(alias_at).filter(|name| !reserved(name)) {
                    found
                        .aliases
                        .insert(alias.to_ascii_lowercase(), table.to_string());
                }
            }
        }
        let column_at = match lower.as_str() {
            "select" | "where" | "on" | "having" | "set" | "and" | "or" => Some(index + 1),
            "order" | "group" if is(index + 1, "by") => Some(index + 2),
            _ => None,
        };
        if let Some(column) = column_at.filter(|&at| !is(at + 1, ".")).and_then(word)
            && !reserved(column)
            && !KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(column))
        {
            push_unique(&mut found.columns, column);
        }
    }
    for index in 0..tokens.len() {
        let (Some(owner), true, Some(column)) = (word(index), is(index + 1, "."), word(index + 2))
        else {
            continue;
        };
        // `from public.users` names a table, not a column of `public`.
        if index > 0
            && ["from", "join", "into", "update", "table"]
                .iter()
                .any(|k| is(index - 1, k))
        {
            continue;
        }
        let table = found
            .aliases
            .get(&owner.to_ascii_lowercase())
            .map_or(owner, String::as_str)
            .to_ascii_lowercase();
        push_unique(found.owned.entry(table).or_default(), column);
        push_unique(&mut found.columns, column);
    }
    found
}

/// Lower is better; `None` when the name does not match what was typed.
fn rank(name: &str, typed: &str) -> Option<f64> {
    if typed.is_empty() {
        return Some(1.0);
    }
    let (name, typed) = (name.to_lowercase(), typed.to_lowercase());
    if name == typed {
        Some(0.0)
    } else if name.starts_with(&typed) {
        Some(1.0 + (name.len() - typed.len()) as f64 / 1000.0)
    } else {
        name.find(&typed).map(|at| 2.0 + at as f64 / 1000.0)
    }
}

/// Suggestions at byte offset `cursor` of `sql`.
pub fn complete(sql: &str, cursor: usize, schema: &Schema) -> Completions {
    let mut cursor = cursor.min(sql.len());
    while !sql.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let before = &sql[..cursor];
    let start = before.trim_end_matches(is_word).len();
    let typed = &before[start..];
    let head = &before[..start];
    let qualifier = head.strip_suffix('.').map(|rest| {
        let from = rest.trim_end_matches(is_word).len();
        &rest[from..]
    });

    let found = mentions(sql);
    let mut tables = schema.tables.clone();
    for table in &found.tables {
        push_unique(&mut tables, table);
    }
    let columns_of = |table: &str| {
        let key = table.to_ascii_lowercase();
        let mut columns = schema.columns.get(&key).cloned().unwrap_or_default();
        for column in found.owned.get(&key).into_iter().flatten() {
            push_unique(&mut columns, column);
        }
        columns
    };
    let mut columns = Vec::new();
    if let Some(owner) = qualifier.filter(|owner| !owner.is_empty()) {
        let table = found
            .aliases
            .get(&owner.to_ascii_lowercase())
            .map_or(owner, String::as_str);
        columns = columns_of(table);
    }
    if columns.is_empty() {
        for table in &found.tables {
            for column in columns_of(table) {
                push_unique(&mut columns, &column);
            }
        }
        for column in &found.columns {
            push_unique(&mut columns, column);
        }
    }

    // The keyword before the word decides what fits here.
    let previous: Vec<String> = head
        .split_whitespace()
        .rev()
        .take(2)
        .map(str::to_ascii_lowercase)
        .collect();
    let previous = previous.first().map(|last| {
        if last == "by" {
            previous.get(1).cloned().unwrap_or_default() + " by"
        } else {
            last.clone()
        }
    });
    let (mut keywords_wanted, mut tables_wanted, mut columns_wanted) = (true, true, true);
    if qualifier.is_some() {
        (keywords_wanted, tables_wanted) = (false, false);
    } else {
        match previous.as_deref() {
            Some("from" | "join" | "into" | "update" | "table") => {
                (keywords_wanted, columns_wanted) = (false, false);
            }
            Some(
                "select" | "where" | "on" | "order by" | "group by" | "having" | "set" | "and"
                | "or",
            ) => {
                tables_wanted = false;
                keywords_wanted = columns.is_empty();
            }
            _ => {}
        }
    }

    let mut ranked: Vec<(f64, Suggestion)> = Vec::new();
    let mut add = |name: &str, kind: CompletionKind| {
        // Offering exactly what is typed would only swallow the next Enter.
        let Some(score) = rank(name, typed).filter(|_| name != typed) else {
            return;
        };
        let label = match kind {
            CompletionKind::Keyword => name.to_ascii_uppercase(),
            _ => name.to_string(),
        };
        ranked.push((
            score,
            Suggestion {
                label,
                insert: name.to_string(),
                kind,
            },
        ));
    };
    if columns_wanted {
        columns.iter().for_each(|c| add(c, CompletionKind::Column));
    }
    if tables_wanted {
        tables.iter().for_each(|t| add(t, CompletionKind::Table));
    }
    if keywords_wanted {
        KEYWORDS
            .iter()
            .for_each(|k| add(k, CompletionKind::Keyword));
    }
    ranked.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(a.1.insert.len().cmp(&b.1.insert.len()))
            .then_with(|| a.1.label.cmp(&b.1.label))
    });
    Completions {
        start,
        items: ranked
            .into_iter()
            .take(MAX_ITEMS)
            .map(|(_, item)| item)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Schema {
        Schema {
            tables: vec!["users".into(), "orders".into()],
            columns: HashMap::from([
                ("users".into(), vec!["id".into(), "email".into()]),
                ("orders".into(), vec!["total".into()]),
            ]),
        }
    }

    fn labels(sql: &str) -> Vec<String> {
        complete(sql, sql.len(), &schema())
            .items
            .into_iter()
            .map(|item| item.label)
            .collect()
    }

    #[test]
    fn offers_tables_after_from_and_columns_after_an_alias_dot() {
        assert_eq!(labels("select * from us"), ["users"]);
        assert_eq!(labels("select * from public.users u where u.em"), ["email"]);
        assert_eq!(labels("select * from orders o where o."), ["total"]);
    }

    #[test]
    fn columns_in_a_where_clause_come_from_the_tables_in_the_script() {
        assert_eq!(labels("select * from users where e"), ["email"]);
    }

    #[test]
    fn keywords_are_upper_case_labels_and_an_exact_word_is_not_offered() {
        let found = complete("sele", 4, &schema());
        assert_eq!(found.start, 0);
        assert_eq!(found.items[0].label, "SELECT");
        assert_eq!(found.items[0].insert, "select");
        assert!(!labels("select * from users").contains(&"users".to_string()));
    }
}
