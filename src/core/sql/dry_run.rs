//! What a dry run of one `INSERT`, `UPDATE` or `DELETE` asks the database, and
//! how its rows are turned into a before-and-after preview.

use crate::core::format::display_text;
use crate::core::model::driver::Driver;
use crate::core::sql::lexer::{Kind, tokenize};
use crate::core::sql::split::{is_executable_comment, split_sql_statements};
use serde_json::{Map, Value};
use std::ops::Range;

/// How many rows a preview shows.
pub const PREVIEW_ROWS: usize = 100;

/// Alias prefix of the columns that hold the values a row would get.
const NEW: &str = "flashdb_new_";

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// The statement to try inside a transaction that is rolled back.
    pub statement: String,
    /// Reads the rows before the change, with their new values alongside.
    /// `None` when a plain `WHERE` does not describe them.
    pub select: Option<String>,
    /// Every row the change touches, before it, with no limit. A backup reads
    /// this. `None` exactly when `select` is `None`.
    pub source: Option<String>,
    /// The columns `select` has new values for.
    pub changed: Vec<String>,
    /// Every column an `UPDATE` assigns, `DEFAULT` ones included. `None` when
    /// the `SET` list is not plain `column = value` items, such as `(a, b) = …`.
    pub assigned: Option<Vec<String>>,
    /// Schema and name of the one table changed, when it is plain to see.
    pub table: Option<(Option<String>, String)>,
    pub insert: bool,
    /// Whether the statement is an `UPDATE`; otherwise it is a `DELETE`.
    pub update: bool,
}

fn unquote(name: &str) -> String {
    name.trim_matches(['"', '`']).to_string()
}

/// `None` unless `sql` is a single statement that inserts, updates or deletes.
pub fn plan(driver: Driver, sql: &str) -> Option<Plan> {
    let statements = split_sql_statements(driver, sql);
    let [statement] = statements.as_slice() else {
        return None;
    };
    let tokens = tokenize(driver, statement);
    // The depth of every token, and the words outside all parentheses.
    let mut depth = 0i32;
    let mut depths = Vec::with_capacity(tokens.len());
    let mut words = Vec::new();
    for (index, (kind, text)) in tokens.iter().enumerate() {
        if (*kind, *text) == (Kind::Punct, ")") {
            depth -= 1;
        }
        depths.push(depth);
        match (*kind, *text) {
            (Kind::Punct, "(") => depth += 1,
            (Kind::Word, _) if depth == 0 => words.push((index, text.to_ascii_lowercase())),
            _ => {}
        }
    }
    let text = |range: Range<usize>| -> String {
        // A comment becomes a space, not nothing: removing it can join two words
        // (SELECT/*x*/1 would read as SELECT1) and change what the statement does.
        let joined: String = tokens[range]
            .iter()
            .map(|(kind, text)| if *kind == Kind::Comment { " " } else { *text })
            .collect();
        joined.trim().trim_end_matches(';').trim().to_string()
    };
    let at = |name: &str| words.iter().find(|(_, w)| w == name).map(|(i, _)| *i);
    let (first, verb) = words.first()?;
    if !matches!(verb.as_str(), "insert" | "update" | "delete") {
        return None;
    }
    let mut plan = Plan {
        // As written, so that what is tried is what Apply runs.
        statement: statement.clone(),
        select: None,
        source: None,
        changed: Vec::new(),
        assigned: None,
        table: None,
        insert: verb == "insert",
        update: verb == "update",
    };

    // The table's name, from the token after `start`.
    let table_after = |start: usize| -> Option<(Option<String>, String)> {
        let mut names = tokens[start + 1..]
            .iter()
            .filter(|(kind, _)| !matches!(kind, Kind::Space | Kind::Comment))
            .skip_while(|(_, text)| text.eq_ignore_ascii_case("only"));
        let first = unquote(names.next()?.1);
        match names.next() {
            Some((_, ".")) => Some((Some(first), unquote(names.next()?.1))),
            _ => Some((None, first)),
        }
    };
    if plan.insert {
        plan.table = at("into").and_then(table_after);
        return Some(plan);
    }

    // Joins, limits and the like decide the rows in ways a `WHERE` does not.
    let complex = [
        "using",
        "from",
        "join",
        "order",
        "limit",
        "ignore",
        "low_priority",
        "quick",
    ]
    .iter()
    .any(|name| {
        // `DELETE FROM` itself is the one `from` allowed.
        let skip = usize::from(verb == "delete" && *name == "from");
        words.iter().filter(|(_, w)| w == name).count() > skip
    });
    // A comment MySQL runs may change which rows are meant.
    let executable = driver == Driver::MySql
        && tokens
            .iter()
            .any(|(kind, text)| *kind == Kind::Comment && is_executable_comment(text));
    if complex || executable {
        return Some(plan);
    }
    let end = at("returning").unwrap_or(tokens.len());
    let condition = at("where");
    let (name_after, target) = match verb.as_str() {
        "delete" if words.get(1).is_some_and(|(_, w)| w == "from") => {
            let from = words[1].0;
            (from, from + 1..condition.unwrap_or(end))
        }
        "update" => (*first, *first + 1..at("set")?),
        _ => return Some(plan),
    };
    let target = text(target);
    if target.is_empty() || target.contains(',') {
        return Some(plan);
    }
    plan.table = table_after(name_after);

    let mut columns = "*".to_string();
    if verb == "update" {
        let stop = condition.unwrap_or(end);
        let mut start = at("set")? + 1;
        let mut assigned = Some(Vec::new());
        let commas = (start..stop).filter(|i| depths[*i] == 0 && tokens[*i].1 == ",");
        for comma in commas.chain([stop]).collect::<Vec<_>>() {
            let part = start..comma;
            start = comma + 1;
            let Some(equals) = part
                .clone()
                .find(|i| depths[*i] == 0 && tokens[*i].1 == "=")
            else {
                assigned = None;
                continue;
            };
            // `a`, `t.a` or `"A"`; a `(a, b) = …` list is not read.
            let left = text(part.start..equals);
            let value = text(equals + 1..part.end);
            if left.starts_with('(') {
                assigned = None;
                continue;
            }
            let column = unquote(left.rsplit('.').next().unwrap_or(&left));
            if let Some(list) = assigned.as_mut() {
                list.push(column.clone());
            }
            if value.is_empty() || value.eq_ignore_ascii_case("default") {
                continue;
            }
            columns += &format!(", ({value}) AS {NEW}{}", plan.changed.len());
            plan.changed.push(column);
        }
        plan.assigned = assigned;
    }
    let mut source = format!("SELECT * FROM {target}");
    let mut select = format!("SELECT {columns} FROM {target}");
    if let Some(from) = condition {
        let filter = format!(" WHERE {}", text(from + 1..end));
        source += &filter;
        select += &filter;
    }
    plan.source = Some(source);
    select += &format!(" LIMIT {PREVIEW_ROWS}");
    plan.select = Some(select);
    Some(plan)
}

fn shown(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        other => display_text(other),
    }
}

/// Folds the new values into their columns as `old → new`. Returns the column
/// names in the order to show them, changed ones right after the first.
pub fn merge(
    fields: &[String],
    rows: &mut [Map<String, Value>],
    changed: &[String],
) -> Vec<String> {
    let columns: Vec<&String> = fields.iter().filter(|f| !f.starts_with(NEW)).collect();
    let targets: Vec<Option<&String>> = changed
        .iter()
        .map(|name| {
            columns
                .iter()
                .find(|column| column.eq_ignore_ascii_case(name))
                .copied()
        })
        .collect();
    for row in rows {
        for (index, target) in targets.iter().enumerate() {
            let new = row.remove(&format!("{NEW}{index}"));
            let (Some(target), Some(new)) = (target, new) else {
                continue;
            };
            if let Some(old) = row.get_mut(*target)
                && *old != new
            {
                *old = Value::String(format!("{} → {}", shown(old), shown(&new)));
            }
        }
    }
    let changes = |column: &&String| targets.contains(&Some(*column));
    let mut order: Vec<String> = columns.iter().take(1).map(|c| c.to_string()).collect();
    let rest = columns.iter().skip(1);
    order.extend(rest.clone().filter(|c| changes(c)).map(|c| c.to_string()));
    order.extend(rest.filter(|c| !changes(c)).map(|c| c.to_string()));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_mysql_runs_stays_and_rules_out_reading_the_rows() {
        let sql = "UPDATE t SET a = 1 /*! WHERE id = 1 */";
        let plan = plan(Driver::MySql, sql).unwrap();
        assert_eq!(plan.statement, sql);
        assert_eq!(plan.select, None);
    }
    use serde_json::json;

    fn select(sql: &str) -> Option<String> {
        plan(Driver::Postgres, sql)?.select
    }

    #[test]
    fn reads_the_rows_an_update_or_delete_would_change() {
        assert_eq!(
            select("update posts set publish = true;").as_deref(),
            Some("SELECT *, (true) AS flashdb_new_0 FROM posts LIMIT 100")
        );
        let update = plan(
            Driver::Postgres,
            "UPDATE public.users u SET \"Name\" = upper(a, 'x, y'), u.n = n + 1 WHERE u.id = 2 RETURNING *",
        )
        .unwrap();
        assert_eq!(update.changed, ["Name", "n"]);
        assert_eq!(update.table, Some((Some("public".into()), "users".into())));
        assert_eq!(
            update.select.as_deref(),
            Some(
                "SELECT *, (upper(a, 'x, y')) AS flashdb_new_0, (n + 1) AS flashdb_new_1 \
                 FROM public.users u WHERE u.id = 2 LIMIT 100"
            )
        );
        assert_eq!(
            select("delete from a where id in (select 1)").as_deref(),
            Some("SELECT * FROM a WHERE id in (select 1) LIMIT 100")
        );
    }

    #[test]
    fn only_single_data_changes_are_tried() {
        for sql in [
            "select 1",
            "drop table a",
            "delete from a; delete from b",
            "with x as (select 1) delete from a",
        ] {
            assert_eq!(plan(Driver::Postgres, sql), None, "{sql}");
        }
        // Tried for the count, without a preview of rows.
        for sql in [
            "update a set x = b.x from b",
            "delete from a using b",
            "insert into a values (1)",
        ] {
            assert_eq!(plan(Driver::Postgres, sql).unwrap().select, None, "{sql}");
        }
    }

    #[test]
    fn new_values_are_folded_into_their_columns() {
        let fields: Vec<String> = ["id", "title", "publish", "flashdb_new_0"]
            .map(String::from)
            .to_vec();
        let row = |publish: bool| {
            json!({"id": 1, "title": "a", "publish": publish, "flashdb_new_0": true})
                .as_object()
                .cloned()
                .unwrap()
        };
        let mut rows = vec![row(false), row(true)];
        let order = merge(&fields, &mut rows, &["publish".to_string()]);
        assert_eq!(order, ["id", "publish", "title"]);
        assert_eq!(rows[0]["publish"], "false → true");
        assert_eq!(rows[1]["publish"], true);
        assert!(!rows[0].contains_key("flashdb_new_0"));
    }

    #[test]
    fn the_assigned_columns_are_listed_unless_the_set_list_is_a_tuple() {
        let plain = plan(
            Driver::Postgres,
            "UPDATE t SET a = DEFAULT, b = 2 WHERE id = 1",
        )
        .unwrap();
        assert_eq!(plain.assigned, Some(vec!["a".to_string(), "b".to_string()]));
        assert_eq!(plain.changed, ["b"]);
        let tuple = plan(
            Driver::Postgres,
            "UPDATE t SET (a, b) = (1, 2) WHERE id = 1",
        )
        .unwrap();
        assert_eq!(tuple.assigned, None);
    }
}

#[cfg(test)]
mod comment_join_tests {
    use super::*;

    #[test]
    fn a_comment_between_words_keeps_them_apart() {
        let plan = plan(Driver::Postgres, "UPDATE t SET a=1/*x*/WHERE id=2").expect("a plan");
        assert!(!plan.statement.contains("1WHERE"), "{}", plan.statement);
    }
}
