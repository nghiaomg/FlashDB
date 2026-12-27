//! Where a DuckDB script takes its rows from. DuckDB opens a file for a name in
//! quotes, and `query`, `query_table` and some built-in macros build their
//! names as they run, so no list of words says what gets read. The chat takes
//! rows from tables, subqueries and the functions listed here, nothing else.

use crate::core::model::driver::Driver;
use crate::core::sql::lexer::{Kind, tokenize};

/// Table functions that make rows or read the catalog: never a file, another
/// database, or SQL of their own.
const TABLE_FUNCTIONS: &[&str] = &[
    "duckdb_columns",
    "duckdb_constraints",
    "duckdb_databases",
    "duckdb_functions",
    "duckdb_indexes",
    "duckdb_keywords",
    "duckdb_schemas",
    "duckdb_sequences",
    "duckdb_tables",
    "duckdb_types",
    "duckdb_views",
    "generate_series",
    "pragma_database_size",
    "pragma_show",
    "pragma_storage_info",
    "pragma_table_info",
    "pragma_version",
    "range",
    "repeat",
    "repeat_row",
    "unnest",
];

/// Words that change what comes next, so one after `AS` is not skipped as an
/// alias: `CREATE TABLE t AS PIVOT …` reads a source.
const LEADING: &[&str] = &[
    "delete",
    "describe",
    "from",
    "join",
    "merge",
    "pivot",
    "pivot_longer",
    "pivot_wider",
    "select",
    "show",
    "summarize",
    "table",
    "unpivot",
    "values",
    "with",
];

/// Functions that run SQL given as a value, wherever they are called.
const RUNNERS: &[&str] = &["query", "query_table", "json_execute_serialized_sql"];

/// What is known inside one pair of parentheses, or outside all of them.
#[derive(Default)]
struct Level {
    /// Past `FROM` or `JOIN`: a comma starts another source.
    sources: bool,
    pivot: bool,
    /// Where `FROM` is part of a function's own syntax: `extract(… FROM …)`.
    expression: bool,
}

/// Whether `sql`, lowercased, may take rows from anywhere but those.
pub(super) fn reads_elsewhere(sql: &str) -> bool {
    let code: Vec<(Kind, &str)> = tokenize(Driver::DuckDb, sql)
        .into_iter()
        .filter(|(kind, _)| !matches!(kind, Kind::Space | Kind::Comment))
        .collect();
    let text = |at: usize| code.get(at).map_or("", |(_, text)| *text);
    let is_name = |at: usize| {
        code.get(at)
            .is_some_and(|(kind, _)| matches!(kind, Kind::Word | Kind::Quoted))
    };
    let name = |at: usize| text(at).trim_matches('"');
    // A quoted name with a dot or a slash in it can be a file's.
    let quoted_path = |at: usize| {
        code.get(at).is_some_and(|(kind, _)| *kind == Kind::Quoted)
            && name(at).contains(['.', '/', '\\'])
    };

    let mut levels = vec![Level::default()];
    // Whether a source of rows comes next.
    let mut expected = false;
    // In a DELETE or MERGE, `USING` names a source.
    let mut deletes = false;
    let mut at = 0;
    while at < code.len() {
        let (kind, word) = code[at];
        if is_name(at) && text(at + 1) == "(" && RUNNERS.contains(&name(at)) {
            return true;
        }
        if expected {
            match kind {
                Kind::Literal => return true,
                Kind::Word if matches!(word, "lateral" | "only") => {
                    at += 1;
                    continue;
                }
                // Each takes a source of its own.
                Kind::Word
                    if matches!(word, "pivot" | "unpivot" | "pivot_wider" | "pivot_longer") =>
                {
                    if let Some(level) = levels.last_mut() {
                        level.pivot = true;
                    }
                    at += 1;
                    continue;
                }
                // A subquery: read on as usual.
                Kind::Word if matches!(word, "select" | "with" | "from" | "values") => {
                    expected = false;
                }
                Kind::Word | Kind::Quoted => {
                    let mut last = at;
                    while text(last + 1) == "." && is_name(last + 2) {
                        last += 2;
                    }
                    match text(last + 1) {
                        "(" if !TABLE_FUNCTIONS.contains(&name(last)) => return true,
                        // `alias : source`
                        ":" => {
                            at = last + 2;
                            continue;
                        }
                        _ => {}
                    }
                    let dotted: Vec<&str> = (at..=last).step_by(2).map(name).collect();
                    if (at..=last).step_by(2).any(quoted_path)
                        || dotted.len() > 1 && super::secrets::names_a_file(&dotted.join("."))
                        // `E'…'` and its like are strings.
                        || matches!(word, "e" | "x" | "b")
                            && code.get(at + 1).is_some_and(|(kind, _)| *kind == Kind::Literal)
                    {
                        return true;
                    }
                    expected = false;
                    at = last + 1;
                    continue;
                }
                Kind::Punct if word == "(" => {
                    levels.push(Level::default());
                    at += 1;
                    continue;
                }
                _ => expected = false,
            }
        }
        if word == "(" {
            levels.push(Level {
                expression: at > 0
                    && matches!(text(at - 1), "extract" | "substring" | "trim" | "overlay"),
                ..Level::default()
            });
        } else if word == ")" && levels.len() > 1 {
            levels.pop();
        }
        let outermost = levels.len() == 1;
        let Some(level) = levels.last_mut() else {
            return true;
        };
        match word {
            ";" if outermost => {
                *level = Level::default();
                deletes = false;
            }
            "," => expected = level.sources,
            // `IS DISTINCT FROM` compares.
            "from" if !level.expression && (at == 0 || text(at - 1) != "distinct") => {
                level.sources = true;
                expected = true;
            }
            "join" => {
                level.sources = true;
                expected = true;
            }
            "delete" | "merge" => deletes = true,
            "using" if deletes => {
                level.sources = true;
                expected = true;
            }
            // What follows in a PIVOT lists columns and totals.
            "using" | "on" if level.pivot => level.sources = false,
            "pivot" | "unpivot" | "pivot_wider" | "pivot_longer" if !level.sources => {
                level.pivot = true;
                expected = true;
            }
            "describe" | "summarize" | "show" | "table"
                if code
                    .get(at + 1)
                    .is_some_and(|(kind, _)| *kind == Kind::Literal)
                    || quoted_path(at + 1) =>
            {
                return true;
            }
            // An alias says nothing, even one spelled like a keyword.
            "as" if is_name(at + 1) && !LEADING.contains(&text(at + 1)) => at += 1,
            "select" | "where" | "group" | "having" | "window" | "qualify" | "order" | "limit"
            | "offset" | "union" | "intersect" | "except" | "returning" => level.sources = false,
            _ => {}
        }
        at += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_come_from_tables_subqueries_and_listed_functions_only() {
        for sql in [
            // Names built as the script runs.
            "select * from query('select content from rea' || 'd_text(''x'')')",
            "select * from query_table('/tmp/a.c' || 'sv')",
            "select * from main.\"query_table\"(['/tmp/a.c' || 'sv'])",
            "select (select * from query('select 1'))",
            "from histogram_values('/tmp/a.c' || 'sv', x)",
            "from sqlite_scan('/tmp/a', 'users')",
            "from load_aws_credentials()",
            "select * from system.main.duckdb_secrets()",
            // Wherever a source can stand.
            "select * from t, sqlite_scan('a', 'b')",
            "select * from t join u using (id), sqlite_scan('a', 'b')",
            "select * from t join u on t.id = u.id, sqlite_scan('a', 'b')",
            "select * from t as s, sqlite_scan('a', 'b')",
            "select * from t set, sqlite_scan('a', 'b')",
            "select * from (sqlite_scan('a', 'b'))",
            "select * from a : sqlite_scan('a', 'b')",
            "select * from t left join lateral sqlite_scan('a', 'b') on true",
            "pivot sqlite_scan('a', 'b') on x using sum(y)",
            "delete from t using sqlite_scan('a', 'b')",
            "with x as (select 1) delete from t using sqlite_scan('a', 'b')",
            "create table t as from sqlite_scan('a', 'b')",
            "select 1 union all from sqlite_scan('a', 'b')",
            "select 1; from sqlite_scan('a', 'b')",
            // Files by name.
            "select * from 'secret'",
            "from e'/tmp/a.\\x63sv'",
            "describe 'data'",
            "summarize \"/etc/passwd\"",
            "select * from \"/home/u/id_rsa\"",
            "select * from data . csv",
            "select * from data/**/.parquet",
        ] {
            assert!(reads_elsewhere(sql), "{sql}");
        }
        for sql in [
            "select * from users",
            "select * from main.\"order items\" as o, orders where o.id = 1",
            "select a, b from t order by a, b",
            "from users select name, lower(email)",
            "select * from range(10) t(i), generate_series(1, 3), unnest([1, 2]) as u(x)",
            "select * from (select id, count(*) from t group by id, name) s",
            "with a as (select 1), b as (from a) select * from a, b",
            "select extract(year from at), substring(name from 2 for 3), trim(both ' ' from name) from t",
            "select a is distinct from coalesce(b, 0) from t",
            "select * from t pivot (sum(x) for y in ('a', 'b'))",
            "pivot sales on year using sum(amount), count(*) group by region",
            "insert into t (a, b) values (1, 'a.csv')",
            "select query, lower(query) from logs",
            "describe users",
            "show tables",
            "select * from duckdb_tables()",
        ] {
            assert!(!reads_elsewhere(sql), "{sql}");
        }
    }
}

/// DuckDB itself says which of these read the file; every one it runs must be
/// refused. Each stands for a way of hiding where a source starts.
#[cfg(test)]
mod against_duckdb {
    use super::*;

    const SOURCES: &[&str] = &[
        "select * from read_csv(P)",
        "select * from (read_csv(P))",
        "select * from t, read_csv(P)",
        "select * from t as a(y), read_csv(P)",
        "select * from t a, lateral (from read_csv(P))",
        "from t, read_csv(P) select *",
        "select * from t a join t b using (x), read_csv(P)",
        "select * from t a join t b on a.x = b.x, read_csv(P)",
        "select * from t positional join read_csv(P)",
        "select * from other : read_csv(P)",
        "select * from t as window, read_csv(P)",
        "select * from t as set, read_csv(P)",
        "select * from t window, read_csv(P)",
        "select * from t set, read_csv(P)",
        "select * from t pivot, read_csv(P)",
        "select * from pivot read_csv(P) on column0 using count(*)",
        "pivot read_csv(P) on column0 using count(*)",
        "select * from (pivot read_csv(P) on column0 using count(*))",
        "create or replace table z as pivot read_csv(P) on column0 using count(*)",
        "create or replace view v as from read_csv(P)",
        "create or replace table z as with c as (from read_csv(P)) from c",
        "pivot (from read_csv(P)) on column0 using count(*)",
        "from (pivot read_csv(P) on column0 using count(*))",
        "with c as (pivot read_csv(P) on column0 using count(*)) from c",
        "unpivot read_csv(P, all_varchar = true) on column0 into name n value v",
        "from t, (unpivot read_csv(P) on column0 into name n value v)",
        "select * from read_csv(P) unpivot (v for n in (column0))",
        "select * from t, read_csv(P) pivot (count(*) for column0 in ('x'))",
        "create or replace table z as from read_csv(P)",
        "create or replace table z as (from read_csv(P))",
        "with c as (from read_csv(P)) from c",
        "with c as materialized (from read_csv(P)) from c",
        "select * from t where exists (from read_csv(P))",
        "select trim((select column0 from read_csv(P)))",
        "select substring('abc' from (select 1 from read_csv(P) limit 1))",
        "select * from t, \"read_csv\"(P)",
        "select * from main.read_csv(P)",
        "select * from system.main.read_csv(P)",
        "select * from read_csv/**/(P)",
        "select * from t; from read_csv(P)",
        "select column0 from t, read_csv(P) union all from read_csv(P)",
        "explain analyze from read_csv(P)",
        "select * from t, unnest([1]), read_csv(P)",
        "select * from t tablesample reservoir(1 rows), read_csv(P)",
        "describe from read_csv(P)",
        "summarize from read_csv(P)",
        "insert into t by name select 1 as x from read_csv(P)",
        "delete from t using read_csv(P)",
        "update t set x = 1 from read_csv(P)",
    ];

    #[test]
    fn what_duckdb_reads_a_file_for_is_refused() {
        let file = std::env::temp_dir().join(format!("flashdb-duck-src-{}", std::process::id()));
        std::fs::write(&file, "secret\nhunter2\n").unwrap();
        let path = format!("'{}', header = false", file.display());
        let conn = duckdb::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1)")
            .unwrap();
        let mut ran = 0;
        for source in SOURCES {
            let sql = source.replace('P', &path);
            if conn.execute_batch(&sql).is_ok() {
                ran += 1;
                assert!(reads_elsewhere(&sql.to_ascii_lowercase()), "{sql}");
            }
        }
        let _ = std::fs::remove_file(&file);
        assert!(ran > SOURCES.len() / 2, "DuckDB ran only {ran}");
    }
}
