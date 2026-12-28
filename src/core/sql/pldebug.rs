//! The statements that drive PostgreSQL's PL/pgSQL debugger (`pldbgapi`, from
//! the pldebugger package). One listener session waits for a target backend to
//! stop at a breakpoint; the calls here step, continue and read the stopped
//! function. Every statement is built from typed numbers and quoted names, so
//! the UI never writes SQL.
//!
//! Line numbers: the statements that stop the target (`wait`, `step`,
//! `continue`) report the line after the real one, so the UI reads the current
//! line from the stack instead, which is exact. Breakpoints use real lines.

use crate::core::model::driver::Driver;
use crate::core::sql::dialect::quote_qualified;
use crate::core::sql::quote::string_literal;
use serde_json::{Map, Value};

/// Separates the argument names of a routine in the listing.
const NAME_SEP: char = '\u{1f}';

/// How the target moves on from a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Over,
    Into,
    Continue,
}

/// A PL/pgSQL function that can be debugged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routine {
    pub oid: u32,
    pub schema: String,
    pub name: String,
    /// The argument list as PostgreSQL writes it, such as `a integer, b integer`.
    pub arguments: String,
    pub arg_names: Vec<String>,
}

impl Routine {
    pub fn label(&self) -> String {
        format!("{}.{}({})", self.schema, self.name, self.arguments)
    }
}

/// One frame of the stack, the innermost first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub level: u32,
    pub name: String,
    pub oid: u32,
    pub line: u32,
    pub args: String,
}

/// Whether a variable is an argument or a local of its frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarClass {
    Argument,
    Local,
}

/// One variable of the selected frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Var {
    pub name: String,
    pub class: VarClass,
    pub type_name: String,
    /// `None` for a NULL value.
    pub value: Option<String>,
}

/// The PL/pgSQL functions of the database, with their argument names.
/// Functions with OUT arguments are left out: the form only takes inputs.
pub const ROUTINES_SQL: &str = "\
SELECT p.oid::text AS oid, n.nspname AS schema, p.proname AS name, \
pg_get_function_identity_arguments(p.oid) AS arguments, \
array_to_string(COALESCE(p.proargnames, array_fill(''::text, ARRAY[p.pronargs])), chr(31)) AS arg_names \
FROM pg_proc p \
JOIN pg_namespace n ON n.oid = p.pronamespace \
JOIN pg_language l ON l.oid = p.prolang \
WHERE l.lanname = 'plpgsql' AND p.prokind = 'f' AND p.proargmodes IS NULL \
AND p.prorettype NOT IN ('trigger'::regtype, 'event_trigger'::regtype) \
AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
AND n.nspname NOT LIKE 'pg\\_toast%' \
ORDER BY 2, 3, p.oid";

pub const PID_SQL: &str = "SELECT pg_backend_pid()";
pub const LISTENER_SQL: &str = "SELECT pldbg_create_listener()";

/// The call that runs the routine under the debugger. Each argument is a text
/// literal that PostgreSQL converts to the parameter's type; an empty argument
/// is NULL.
pub fn call_sql(routine: &Routine, args: &[Option<String>]) -> String {
    let values: Vec<String> = args
        .iter()
        .map(|arg| match arg {
            Some(value) => string_literal(Driver::Postgres, value),
            None => "NULL".to_string(),
        })
        .collect();
    format!(
        "SELECT {}({})",
        quote_qualified(Driver::Postgres, &routine.schema, &routine.name),
        values.join(", ")
    )
}

/// Makes the listener wait for `target_pid` to reach `oid`'s first statement.
pub fn global_breakpoint_sql(listener: i64, oid: u32, target_pid: i64) -> String {
    format!("SELECT pldbg_set_global_breakpoint({listener}, {oid}::oid, NULL, {target_pid})")
}

pub fn wait_for_target_sql(listener: i64) -> String {
    format!("SELECT pldbg_wait_for_target({listener})")
}

pub fn wait_for_breakpoint_sql(session: i64) -> String {
    format!("SELECT * FROM pldbg_wait_for_breakpoint({session})")
}

pub fn step_sql(session: i64, step: Step) -> String {
    let function = match step {
        Step::Over => "pldbg_step_over",
        Step::Into => "pldbg_step_into",
        Step::Continue => "pldbg_continue",
    };
    format!("SELECT * FROM {function}({session})")
}

pub fn breakpoint_sql(session: i64, oid: u32, line: u32, on: bool) -> String {
    let function = if on {
        "pldbg_set_breakpoint"
    } else {
        "pldbg_drop_breakpoint"
    };
    format!("SELECT {function}({session}, {oid}::oid, {line})")
}

pub fn select_frame_sql(session: i64, level: u32) -> String {
    format!("SELECT * FROM pldbg_select_frame({session}, {level})")
}

pub fn stack_sql(session: i64) -> String {
    format!(
        "SELECT level::text AS level, targetname AS name, func::text AS oid, \
         linenumber::text AS line, args FROM pldbg_get_stack({session})"
    )
}

/// The variables of the selected frame.
pub fn variables_sql(session: i64) -> String {
    format!(
        "SELECT name, varclass::text AS class, format_type(dtype, NULL) AS type, value \
         FROM pldbg_get_variables({session})"
    )
}

pub fn source_sql(session: i64, oid: u32) -> String {
    format!("SELECT pldbg_get_source({session}, {oid}::oid)")
}

/// The text of one cell, or `None` for NULL.
pub fn cell(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

fn field(row: &Map<String, Value>, key: &str) -> Option<String> {
    row.get(key).and_then(cell)
}

/// Parses the listing of [`ROUTINES_SQL`].
pub fn parse_routines(rows: &[Map<String, Value>]) -> Vec<Routine> {
    rows.iter()
        .filter_map(|row| {
            let arg_names = field(row, "arg_names").unwrap_or_default();
            Some(Routine {
                oid: field(row, "oid")?.parse().ok()?,
                schema: field(row, "schema")?,
                name: field(row, "name")?,
                arguments: field(row, "arguments").unwrap_or_default(),
                arg_names: if arg_names.is_empty() {
                    Vec::new()
                } else {
                    arg_names.split(NAME_SEP).map(str::to_string).collect()
                },
            })
        })
        .collect()
}

pub fn parse_frames(rows: &[Map<String, Value>]) -> Vec<Frame> {
    rows.iter()
        .filter_map(|row| {
            Some(Frame {
                level: field(row, "level")?.parse().ok()?,
                name: field(row, "name").unwrap_or_default(),
                oid: field(row, "oid")?.parse().ok()?,
                line: field(row, "line")?.parse().ok()?,
                args: field(row, "args").unwrap_or_default(),
            })
        })
        .collect()
}

pub fn parse_vars(rows: &[Map<String, Value>]) -> Vec<Var> {
    rows.iter()
        .filter_map(|row| {
            let class = match field(row, "class")?.as_str() {
                "A" => VarClass::Argument,
                _ => VarClass::Local,
            };
            Some(Var {
                name: field(row, "name")?,
                class,
                type_name: field(row, "type").unwrap_or_default(),
                value: field(row, "value"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn routine() -> Routine {
        Routine {
            oid: 16525,
            schema: "public".into(),
            name: "dbg_add".into(),
            arguments: "a integer, b integer".into(),
            arg_names: vec!["a".into(), "b".into()],
        }
    }

    fn row(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect()
    }

    #[test]
    fn call_quotes_values_and_writes_null_for_empty() {
        let sql = call_sql(&routine(), &[Some("1".into()), None, Some("it's".into())]);
        assert_eq!(sql, "SELECT \"public\".\"dbg_add\"('1', NULL, 'it''s')");
    }

    #[test]
    fn call_quotes_names_that_need_it() {
        let mut odd = routine();
        odd.schema = "Sales Data".into();
        odd.name = "Load\"x".into();
        assert_eq!(call_sql(&odd, &[]), "SELECT \"Sales Data\".\"Load\"\"x\"()");
    }

    #[test]
    fn breakpoints_use_typed_numbers() {
        assert_eq!(
            global_breakpoint_sql(3, 16525, 6355),
            "SELECT pldbg_set_global_breakpoint(3, 16525::oid, NULL, 6355)"
        );
        assert_eq!(
            breakpoint_sql(3, 16525, 6, true),
            "SELECT pldbg_set_breakpoint(3, 16525::oid, 6)"
        );
        assert_eq!(
            breakpoint_sql(3, 16525, 6, false),
            "SELECT pldbg_drop_breakpoint(3, 16525::oid, 6)"
        );
    }

    #[test]
    fn steps_map_to_their_functions() {
        assert_eq!(step_sql(2, Step::Over), "SELECT * FROM pldbg_step_over(2)");
        assert_eq!(step_sql(2, Step::Into), "SELECT * FROM pldbg_step_into(2)");
        assert_eq!(
            step_sql(2, Step::Continue),
            "SELECT * FROM pldbg_continue(2)"
        );
    }

    #[test]
    fn parses_routines_with_and_without_names() {
        let rows = vec![
            row(&[
                ("oid", json!("16525")),
                ("schema", json!("public")),
                ("name", json!("dbg_add")),
                ("arguments", json!("a integer, b integer")),
                ("arg_names", json!("a\u{1f}b")),
            ]),
            row(&[
                ("oid", json!("16530")),
                ("schema", json!("public")),
                ("name", json!("now_value")),
                ("arguments", json!("")),
                ("arg_names", json!("")),
            ]),
        ];
        let parsed = parse_routines(&rows);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], routine());
        assert_eq!(parsed[0].label(), "public.dbg_add(a integer, b integer)");
        assert!(parsed[1].arg_names.is_empty());
    }

    #[test]
    fn drops_rows_without_an_oid() {
        let rows = vec![row(&[("oid", Value::Null), ("schema", json!("public"))])];
        assert!(parse_routines(&rows).is_empty());
    }

    #[test]
    fn parses_frames_with_numbers_sent_as_numbers_or_text() {
        let rows = vec![
            row(&[
                ("level", json!(0)),
                ("name", json!("dbg_inc(integer)")),
                ("oid", json!("16526")),
                ("line", json!("3")),
                ("args", json!("v=4")),
            ]),
            row(&[
                ("level", json!("1")),
                ("name", json!("dbg_outer(integer)")),
                ("oid", json!("16527")),
                ("line", json!(5)),
                ("args", Value::Null),
            ]),
        ];
        let frames = parse_frames(&rows);
        assert_eq!(frames[0].level, 0);
        assert_eq!(frames[0].line, 3);
        assert_eq!(frames[1].oid, 16527);
        assert_eq!(frames[1].args, "");
    }

    #[test]
    fn parses_variables_and_nulls() {
        let rows = vec![
            row(&[
                ("name", json!("a")),
                ("class", json!("A")),
                ("type", json!("integer")),
                ("value", json!("4")),
            ]),
            row(&[
                ("name", json!("y")),
                ("class", json!("L")),
                ("type", json!("integer")),
                ("value", Value::Null),
            ]),
        ];
        let vars = parse_vars(&rows);
        assert_eq!(vars[0].class, VarClass::Argument);
        assert_eq!(vars[0].value.as_deref(), Some("4"));
        assert_eq!(vars[1].class, VarClass::Local);
        assert_eq!(vars[1].value, None);
    }
}
