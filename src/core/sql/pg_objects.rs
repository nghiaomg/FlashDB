//! PostgreSQL objects that pgAdmin creates and edits: views, functions, policies,
//! publications and the rest. Each builder returns one script, or the key of the
//! first field that is missing or wrong. The UI opens the script in a query tab
//! so it can be read before it runs. A subscription's password is the one
//! exception: its script is previewed with the password masked and run directly.

use crate::core::model::driver::Driver;
use crate::core::sql::dialect::{quote_ident, quote_qualified};
use crate::core::sql::quote::string_literal;
use std::collections::BTreeMap;

/// The values of a form, keyed by field.
pub type Values = BTreeMap<String, String>;

/// What a field takes: a single line of text, a longer text, or one of a fixed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Text,
    Long,
    Choice(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub key: &'static str,
    pub input: Input,
    pub required: bool,
}

/// Every object kind the create form can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    View,
    MaterializedView,
    Function,
    Procedure,
    Trigger,
    Sequence,
    EnumType,
    Schema,
    Database,
    Extension,
    Policy,
    RowLevelSecurity,
    Publication,
    Subscription,
    Tablespace,
    Collation,
    Domain,
    Cast,
    Rule,
    EventTrigger,
    ForeignServer,
    ForeignTable,
    Partition,
    DependencyReport,
}

impl Kind {
    pub const ALL: [Kind; 24] = [
        Kind::View,
        Kind::MaterializedView,
        Kind::Function,
        Kind::Procedure,
        Kind::Trigger,
        Kind::Sequence,
        Kind::EnumType,
        Kind::Schema,
        Kind::Database,
        Kind::Extension,
        Kind::Policy,
        Kind::RowLevelSecurity,
        Kind::Publication,
        Kind::Subscription,
        Kind::Tablespace,
        Kind::Collation,
        Kind::Domain,
        Kind::Cast,
        Kind::Rule,
        Kind::EventTrigger,
        Kind::ForeignServer,
        Kind::ForeignTable,
        Kind::Partition,
        Kind::DependencyReport,
    ];

    /// The name used in translation keys, such as `pgobj.kind.view`.
    pub fn key(self) -> &'static str {
        match self {
            Kind::View => "view",
            Kind::MaterializedView => "materialized_view",
            Kind::Function => "function",
            Kind::Procedure => "procedure",
            Kind::Trigger => "trigger",
            Kind::Sequence => "sequence",
            Kind::EnumType => "enum_type",
            Kind::Schema => "schema",
            Kind::Database => "database",
            Kind::Extension => "extension",
            Kind::Policy => "policy",
            Kind::RowLevelSecurity => "row_level_security",
            Kind::Publication => "publication",
            Kind::Subscription => "subscription",
            Kind::Tablespace => "tablespace",
            Kind::Collation => "collation",
            Kind::Domain => "domain",
            Kind::Cast => "cast",
            Kind::Rule => "rule",
            Kind::EventTrigger => "event_trigger",
            Kind::ForeignServer => "foreign_server",
            Kind::ForeignTable => "foreign_table",
            Kind::Partition => "partition",
            Kind::DependencyReport => "dependency_report",
        }
    }

    /// The fields the form shows for this kind, in order.
    pub fn fields(self) -> &'static [Field] {
        match self {
            Kind::View => &[SCHEMA, NAME, REPLACE, SELECT],
            Kind::MaterializedView => &[SCHEMA, NAME, SELECT],
            Kind::Function => &[SCHEMA, NAME, ARGUMENTS, RETURNS, LANGUAGE, BODY, REPLACE],
            Kind::Procedure => &[SCHEMA, NAME, ARGUMENTS, LANGUAGE, BODY, REPLACE],
            Kind::Trigger => &[
                SCHEMA, TABLE, NAME, TIMING, EVENTS, EACH_FIELD, FUNCTION, WHEN,
            ],
            Kind::Sequence => &[SCHEMA, NAME, START, INCREMENT],
            Kind::EnumType => &[SCHEMA, NAME, LABELS],
            Kind::Schema => &[NAME, OWNER],
            Kind::Database => &[NAME, OWNER],
            Kind::Extension => &[NAME, SCHEMA],
            Kind::Policy => &[
                SCHEMA,
                TABLE,
                NAME,
                COMMAND,
                PERMISSIVE_FIELD,
                ROLES,
                USING,
                CHECK,
            ],
            Kind::RowLevelSecurity => &[SCHEMA, TABLE, FORCE],
            Kind::Publication => &[NAME, TABLES, PUBLISH],
            Kind::Subscription => &[NAME, CONNECTION, PUBLICATION],
            Kind::Tablespace => &[NAME, LOCATION, OWNER],
            Kind::Collation => &[SCHEMA, NAME, LOCALE],
            Kind::Domain => &[SCHEMA, NAME, BASE, NOT_NULL, DEFAULT, CHECK],
            Kind::Cast => &[SOURCE, TARGET, MODE, FUNCTION, CONTEXT],
            Kind::Rule => &[SCHEMA, TABLE, NAME, EVENT, INSTEAD_FIELD, WHERE, ACTIONS],
            Kind::EventTrigger => &[NAME, EVENT_TRIGGER_EVENT, TAGS, FUNCTION],
            Kind::ForeignServer => &[NAME, WRAPPER, HOST, PORT, DBNAME],
            Kind::ForeignTable => &[SCHEMA, NAME, COLUMNS, SERVER, REMOTE_SCHEMA, REMOTE_TABLE],
            Kind::Partition => &[SCHEMA, NAME, PARENT, BOUND],
            Kind::DependencyReport => &[SCHEMA, NAME],
        }
    }
}

const YES_NO: &[&str] = &["no", "yes"];
const LANGUAGES: &[&str] = &["plpgsql", "sql"];
const TIMINGS: &[&str] = &["BEFORE", "AFTER", "INSTEAD OF"];
const EACH: &[&str] = &["ROW", "STATEMENT"];
const COMMANDS: &[&str] = &["ALL", "SELECT", "INSERT", "UPDATE", "DELETE"];
const PERMISSIVE: &[&str] = &["PERMISSIVE", "RESTRICTIVE"];
const RULE_EVENTS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE"];
const INSTEAD: &[&str] = &["ALSO", "INSTEAD"];
const EVENT_TRIGGER_EVENTS: &[&str] = &[
    "ddl_command_start",
    "ddl_command_end",
    "sql_drop",
    "table_rewrite",
];
const CAST_MODES: &[&str] = &["WITH FUNCTION", "WITHOUT FUNCTION", "WITH INOUT"];
const CAST_CONTEXTS: &[&str] = &["EXPLICIT", "ASSIGNMENT", "IMPLICIT"];
const MANAGE_ACTIONS: &[&str] = &["owner", "comment", "drop"];

/// Object types the change form can name, as SQL keywords.
pub const TYPE_KEYWORDS: &[&str] = &[
    "TABLE",
    "VIEW",
    "MATERIALIZED VIEW",
    "SEQUENCE",
    "FUNCTION",
    "PROCEDURE",
    "TYPE",
    "DOMAIN",
    "COLLATION",
    "FOREIGN TABLE",
    "SCHEMA",
    "DATABASE",
    "TABLESPACE",
    "EXTENSION",
    "PUBLICATION",
    "SUBSCRIPTION",
    "SERVER",
];

/// Types whose name sits in a schema; the rest have a name of their own.
const SCHEMA_SCOPED: &[&str] = &[
    "TABLE",
    "VIEW",
    "MATERIALIZED VIEW",
    "SEQUENCE",
    "FUNCTION",
    "PROCEDURE",
    "TYPE",
    "DOMAIN",
    "COLLATION",
    "FOREIGN TABLE",
];

const SCHEMA: Field = Field {
    key: "schema",
    input: Input::Text,
    required: false,
};
const NAME: Field = Field {
    key: "name",
    input: Input::Text,
    required: true,
};
const TABLE: Field = Field {
    key: "table",
    input: Input::Text,
    required: true,
};
const SELECT: Field = Field {
    key: "select",
    input: Input::Long,
    required: true,
};
const REPLACE: Field = Field {
    key: "replace",
    input: Input::Choice(YES_NO),
    required: false,
};
const ARGUMENTS: Field = Field {
    key: "arguments",
    input: Input::Text,
    required: false,
};
const RETURNS: Field = Field {
    key: "returns",
    input: Input::Text,
    required: true,
};
const LANGUAGE: Field = Field {
    key: "language",
    input: Input::Choice(LANGUAGES),
    required: true,
};
const BODY: Field = Field {
    key: "body",
    input: Input::Long,
    required: true,
};
const TIMING: Field = Field {
    key: "timing",
    input: Input::Choice(TIMINGS),
    required: true,
};
const EVENTS: Field = Field {
    key: "events",
    input: Input::Text,
    required: true,
};
const EACH_FIELD: Field = Field {
    key: "each",
    input: Input::Choice(EACH),
    required: true,
};
const FUNCTION: Field = Field {
    key: "function",
    input: Input::Text,
    required: true,
};
const WHEN: Field = Field {
    key: "when",
    input: Input::Long,
    required: false,
};
const START: Field = Field {
    key: "start",
    input: Input::Text,
    required: false,
};
const INCREMENT: Field = Field {
    key: "increment",
    input: Input::Text,
    required: false,
};
const LABELS: Field = Field {
    key: "labels",
    input: Input::Long,
    required: true,
};
const OWNER: Field = Field {
    key: "owner",
    input: Input::Text,
    required: false,
};
const COMMAND: Field = Field {
    key: "command",
    input: Input::Choice(COMMANDS),
    required: true,
};
const PERMISSIVE_FIELD: Field = Field {
    key: "permissive",
    input: Input::Choice(PERMISSIVE),
    required: true,
};
const ROLES: Field = Field {
    key: "roles",
    input: Input::Text,
    required: false,
};
const USING: Field = Field {
    key: "using",
    input: Input::Long,
    required: false,
};
const CHECK: Field = Field {
    key: "check",
    input: Input::Long,
    required: false,
};
const FORCE: Field = Field {
    key: "force",
    input: Input::Choice(YES_NO),
    required: true,
};
const TABLES: Field = Field {
    key: "tables",
    input: Input::Long,
    required: false,
};
const PUBLISH: Field = Field {
    key: "publish",
    input: Input::Text,
    required: false,
};
const CONNECTION: Field = Field {
    key: "connection",
    input: Input::Text,
    required: true,
};
const PUBLICATION: Field = Field {
    key: "publication",
    input: Input::Text,
    required: true,
};
const LOCATION: Field = Field {
    key: "location",
    input: Input::Text,
    required: true,
};
const LOCALE: Field = Field {
    key: "locale",
    input: Input::Text,
    required: true,
};
const BASE: Field = Field {
    key: "base",
    input: Input::Text,
    required: true,
};
const NOT_NULL: Field = Field {
    key: "not_null",
    input: Input::Choice(YES_NO),
    required: false,
};
const DEFAULT: Field = Field {
    key: "default",
    input: Input::Text,
    required: false,
};
const SOURCE: Field = Field {
    key: "source",
    input: Input::Text,
    required: true,
};
const TARGET: Field = Field {
    key: "target",
    input: Input::Text,
    required: true,
};
const MODE: Field = Field {
    key: "mode",
    input: Input::Choice(CAST_MODES),
    required: true,
};
const CONTEXT: Field = Field {
    key: "context",
    input: Input::Choice(CAST_CONTEXTS),
    required: true,
};
const EVENT: Field = Field {
    key: "event",
    input: Input::Choice(RULE_EVENTS),
    required: true,
};
const INSTEAD_FIELD: Field = Field {
    key: "instead",
    input: Input::Choice(INSTEAD),
    required: true,
};
const WHERE: Field = Field {
    key: "where",
    input: Input::Long,
    required: false,
};
const ACTIONS: Field = Field {
    key: "actions",
    input: Input::Long,
    required: true,
};
const EVENT_TRIGGER_EVENT: Field = Field {
    key: "event",
    input: Input::Choice(EVENT_TRIGGER_EVENTS),
    required: true,
};
const TAGS: Field = Field {
    key: "tags",
    input: Input::Text,
    required: false,
};
const WRAPPER: Field = Field {
    key: "wrapper",
    input: Input::Text,
    required: true,
};
const HOST: Field = Field {
    key: "host",
    input: Input::Text,
    required: false,
};
const PORT: Field = Field {
    key: "port",
    input: Input::Text,
    required: false,
};
const DBNAME: Field = Field {
    key: "dbname",
    input: Input::Text,
    required: false,
};
const COLUMNS: Field = Field {
    key: "columns",
    input: Input::Long,
    required: true,
};
const SERVER: Field = Field {
    key: "server",
    input: Input::Text,
    required: true,
};
const REMOTE_SCHEMA: Field = Field {
    key: "remote_schema",
    input: Input::Text,
    required: true,
};
const REMOTE_TABLE: Field = Field {
    key: "remote_table",
    input: Input::Text,
    required: true,
};
const PARENT: Field = Field {
    key: "parent",
    input: Input::Text,
    required: true,
};
const BOUND: Field = Field {
    key: "bound",
    input: Input::Long,
    required: true,
};

/// The fields of the change form: pick an action, a type, and the object.
pub const CHANGE_FIELDS: &[Field] = &[
    Field {
        key: "action",
        input: Input::Choice(MANAGE_ACTIONS),
        required: true,
    },
    Field {
        key: "type",
        input: Input::Choice(TYPE_KEYWORDS),
        required: true,
    },
    SCHEMA,
    NAME,
    Field {
        key: "value",
        input: Input::Text,
        required: false,
    },
    Field {
        key: "cascade",
        input: Input::Choice(YES_NO),
        required: false,
    },
];

fn val<'a>(values: &'a Values, key: &str) -> &'a str {
    values.get(key).map(|v| v.trim()).unwrap_or("")
}

/// A required value. The error is the field's key, so the UI can name it.
fn need<'a>(values: &'a Values, key: &'static str) -> Result<&'a str, &'static str> {
    let value = val(values, key);
    if value.is_empty() {
        Err(key)
    } else {
        Ok(value)
    }
}

fn is_yes(values: &Values, key: &str) -> bool {
    val(values, key) == "yes"
}

/// One of `options`, exactly as written; anything else names the field.
fn choice(
    values: &Values,
    key: &'static str,
    options: &[&'static str],
) -> Result<&'static str, &'static str> {
    let value = val(values, key);
    options
        .iter()
        .copied()
        .find(|option| *option == value)
        .ok_or(key)
}

fn ident(name: &str) -> String {
    quote_ident(Driver::Postgres, name.trim())
}

/// `schema.name`, or only the name when the schema is empty.
fn qualified(schema: &str, name: &str) -> String {
    if schema.trim().is_empty() {
        ident(name)
    } else {
        quote_qualified(Driver::Postgres, schema.trim(), name.trim())
    }
}

fn literal(value: &str) -> String {
    string_literal(Driver::Postgres, value)
}

fn or_replace(values: &Values) -> &'static str {
    if is_yes(values, "replace") {
        "OR REPLACE "
    } else {
        ""
    }
}

fn no_semicolon(sql: &str) -> &str {
    sql.trim().trim_end_matches(';').trim_end()
}

/// `fn(args)` as the server wants a routine name: the name quoted, and the
/// argument list kept as typed (an empty one when none was typed).
fn routine(text: &str) -> Option<String> {
    let text = text.trim();
    let (name, args) = match text.split_once('(') {
        Some((name, rest)) => (name.trim(), format!("({rest}")),
        None => (text, "()".to_string()),
    };
    if name.is_empty() {
        return None;
    }
    Some(format!("{}{args}", ident(name)))
}

/// Trigger events, joined with OR: `insert, update` becomes `INSERT OR UPDATE`.
fn trigger_events(text: &str) -> Option<String> {
    let mut events: Vec<String> = Vec::new();
    for token in text.replace(',', " ").split_whitespace() {
        if token.eq_ignore_ascii_case("or") {
            continue;
        }
        let token = token.to_ascii_uppercase();
        if !["INSERT", "UPDATE", "DELETE", "TRUNCATE"].contains(&token.as_str()) {
            return None;
        }
        if !events.contains(&token) {
            events.push(token);
        }
    }
    (!events.is_empty()).then(|| events.join(" OR "))
}

fn integer(values: &Values, key: &'static str, default: &str) -> Result<String, &'static str> {
    let value = val(values, key);
    let value = if value.is_empty() { default } else { value };
    value
        .parse::<i64>()
        .map(|number| number.to_string())
        .map_err(|_| key)
}

/// The script for one new object of `kind`.
pub fn build(kind: Kind, values: &Values) -> Result<String, &'static str> {
    let schema = val(values, "schema");
    match kind {
        Kind::View => {
            let name = need(values, "name")?;
            let select = need(values, "select")?;
            Ok(format!(
                "CREATE {}VIEW {} AS\n{};",
                or_replace(values),
                qualified(schema, name),
                no_semicolon(select)
            ))
        }
        Kind::MaterializedView => {
            let name = need(values, "name")?;
            let select = need(values, "select")?;
            Ok(format!(
                "CREATE MATERIALIZED VIEW {} AS\n{} WITH DATA;",
                qualified(schema, name),
                no_semicolon(select)
            ))
        }
        Kind::Function | Kind::Procedure => {
            let name = need(values, "name")?;
            let body = need(values, "body")?;
            if body.contains("$flashdb$") {
                return Err("body");
            }
            let language = choice(values, "language", LANGUAGES)?;
            let arguments = val(values, "arguments");
            let (keyword, returns) = if kind == Kind::Function {
                let returns = need(values, "returns")?;
                ("FUNCTION", format!(" RETURNS {returns}"))
            } else {
                ("PROCEDURE", String::new())
            };
            Ok(format!(
                "CREATE {}{keyword} {}({arguments}){returns} LANGUAGE {language} AS $flashdb$\n{body}\n$flashdb$;",
                or_replace(values),
                qualified(schema, name)
            ))
        }
        Kind::Trigger => {
            let table = need(values, "table")?;
            let name = need(values, "name")?;
            let timing = choice(values, "timing", TIMINGS)?;
            let events = trigger_events(val(values, "events")).ok_or("events")?;
            let each = choice(values, "each", EACH)?;
            let function = routine(need(values, "function")?).ok_or("function")?;
            let when = val(values, "when");
            let when = if when.is_empty() {
                String::new()
            } else {
                format!(" WHEN ({when})")
            };
            Ok(format!(
                "CREATE TRIGGER {} {timing} {events} ON {} FOR EACH {each}{when} EXECUTE FUNCTION {function};",
                ident(name),
                qualified(schema, table)
            ))
        }
        Kind::Sequence => {
            let name = need(values, "name")?;
            let start = integer(values, "start", "1")?;
            let increment = integer(values, "increment", "1")?;
            Ok(format!(
                "CREATE SEQUENCE {} START WITH {start} INCREMENT BY {increment};",
                qualified(schema, name)
            ))
        }
        Kind::EnumType => {
            let name = need(values, "name")?;
            let labels: Vec<String> = val(values, "labels")
                .split(',')
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(literal)
                .collect();
            if labels.is_empty() {
                return Err("labels");
            }
            Ok(format!(
                "CREATE TYPE {} AS ENUM ({});",
                qualified(schema, name),
                labels.join(", ")
            ))
        }
        Kind::Schema => {
            let name = need(values, "name")?;
            let owner = val(values, "owner");
            let owner = if owner.is_empty() {
                String::new()
            } else {
                format!(" AUTHORIZATION {}", ident(owner))
            };
            Ok(format!("CREATE SCHEMA {}{owner};", ident(name)))
        }
        Kind::Database => {
            let name = need(values, "name")?;
            let owner = val(values, "owner");
            let owner = if owner.is_empty() {
                String::new()
            } else {
                format!(" OWNER {}", ident(owner))
            };
            Ok(format!("CREATE DATABASE {}{owner};", ident(name)))
        }
        Kind::Extension => {
            let name = need(values, "name")?;
            let target = val(values, "schema");
            let target = if target.is_empty() {
                String::new()
            } else {
                format!(" SCHEMA {}", ident(target))
            };
            Ok(format!(
                "CREATE EXTENSION IF NOT EXISTS {}{target};",
                ident(name)
            ))
        }
        Kind::Policy => {
            let table = need(values, "table")?;
            let name = need(values, "name")?;
            let command = choice(values, "command", COMMANDS)?;
            let permissive = choice(values, "permissive", PERMISSIVE)?;
            let using = val(values, "using");
            let check = val(values, "check");
            // A policy for INSERT takes only WITH CHECK; SELECT and DELETE take only USING.
            if !using.is_empty() && command == "INSERT" {
                return Err("using");
            }
            if !check.is_empty() && (command == "SELECT" || command == "DELETE") {
                return Err("check");
            }
            let roles = roles_list(val(values, "roles"));
            let mut sql = format!(
                "CREATE POLICY {} ON {} AS {permissive} FOR {command} TO {roles}",
                ident(name),
                qualified(schema, table)
            );
            if !using.is_empty() {
                sql += &format!(" USING ({using})");
            }
            if !check.is_empty() {
                sql += &format!(" WITH CHECK ({check})");
            }
            Ok(sql + ";")
        }
        Kind::RowLevelSecurity => {
            let table = need(values, "table")?;
            let target = qualified(schema, table);
            let mut sql = format!("ALTER TABLE {target} ENABLE ROW LEVEL SECURITY;");
            if is_yes(values, "force") {
                sql += &format!("\nALTER TABLE {target} FORCE ROW LEVEL SECURITY;");
            }
            Ok(sql)
        }
        Kind::Publication => {
            let name = need(values, "name")?;
            let tables: Vec<String> = val(values, "tables")
                .split(',')
                .map(str::trim)
                .filter(|table| !table.is_empty())
                .map(ident)
                .collect();
            let target = if tables.is_empty() {
                "FOR ALL TABLES".to_string()
            } else {
                format!("FOR TABLE {}", tables.join(", "))
            };
            let publish = publish_actions(val(values, "publish"))?;
            Ok(format!(
                "CREATE PUBLICATION {} {target} WITH (publish = {});",
                ident(name),
                literal(&publish)
            ))
        }
        Kind::Subscription => {
            let name = need(values, "name")?;
            // The connection string carries no password: scripts are kept in
            // query history, so credentials come from the server's pgpass file.
            let connection = need(values, "connection")?;
            // Any spelling of a password, or a URI with userinfo, is refused: the
            // script is kept in query history as typed.
            let lower = connection.to_ascii_lowercase();
            if lower.contains("password") || connection.contains('@') || connection.contains("://")
            {
                return Err("connection");
            }
            let publications = name_list(val(values, "publication"));
            if publications.is_empty() {
                return Err("publication");
            }
            Ok(format!(
                "CREATE SUBSCRIPTION {} CONNECTION {} PUBLICATION {};",
                ident(name),
                literal(connection),
                publications.join(", ")
            ))
        }
        Kind::Tablespace => {
            let name = need(values, "name")?;
            let location = need(values, "location")?;
            let owner = val(values, "owner");
            let owner = if owner.is_empty() {
                String::new()
            } else {
                format!(" OWNER {}", ident(owner))
            };
            Ok(format!(
                "CREATE TABLESPACE {}{owner} LOCATION {};",
                ident(name),
                literal(location)
            ))
        }
        Kind::Collation => {
            let name = need(values, "name")?;
            let locale = need(values, "locale")?;
            Ok(format!(
                "CREATE COLLATION {} (LOCALE = {});",
                qualified(schema, name),
                literal(locale)
            ))
        }
        Kind::Domain => {
            let name = need(values, "name")?;
            let base = need(values, "base")?;
            let mut sql = format!("CREATE DOMAIN {} AS {base}", qualified(schema, name));
            if is_yes(values, "not_null") {
                sql += " NOT NULL";
            }
            let default = val(values, "default");
            if !default.is_empty() {
                sql += &format!(" DEFAULT {default}");
            }
            let check = val(values, "check");
            if !check.is_empty() {
                sql += &format!(" CHECK ({check})");
            }
            Ok(sql + ";")
        }
        Kind::Cast => {
            let source = need(values, "source")?;
            let target = need(values, "target")?;
            let mode = choice(values, "mode", CAST_MODES)?;
            let context = choice(values, "context", CAST_CONTEXTS)?;
            let mut sql = format!("CREATE CAST ({source} AS {target}) ");
            match mode {
                "WITH FUNCTION" => {
                    let function = routine(need(values, "function")?).ok_or("function")?;
                    sql += &format!("WITH FUNCTION {function} ");
                }
                "WITHOUT FUNCTION" => sql += "WITHOUT FUNCTION ",
                _ => sql += "WITH INOUT ",
            }
            if context != "EXPLICIT" {
                sql += &format!("AS {context} ");
            }
            Ok(sql.trim_end().to_string() + ";")
        }
        Kind::Rule => {
            let table = need(values, "table")?;
            let name = need(values, "name")?;
            let event = choice(values, "event", RULE_EVENTS)?;
            let instead = choice(values, "instead", INSTEAD)?;
            let actions = need(values, "actions")?;
            let mut sql = format!(
                "CREATE RULE {} AS ON {event} TO {}",
                ident(name),
                qualified(schema, table)
            );
            let condition = val(values, "where");
            if !condition.is_empty() {
                sql += &format!(" WHERE ({condition})");
            }
            if actions.eq_ignore_ascii_case("nothing") {
                sql += &format!(" DO {instead} NOTHING");
            } else {
                sql += &format!(" DO {instead} ({actions})");
            }
            Ok(sql + ";")
        }
        Kind::EventTrigger => {
            let name = need(values, "name")?;
            let event = choice(values, "event", EVENT_TRIGGER_EVENTS)?;
            let function = routine(need(values, "function")?).ok_or("function")?;
            let tags: Vec<String> = val(values, "tags")
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(|tag| literal(&tag.to_ascii_uppercase()))
                .collect();
            let tags = if tags.is_empty() {
                String::new()
            } else {
                format!(" WHEN TAG IN ({})", tags.join(", "))
            };
            Ok(format!(
                "CREATE EVENT TRIGGER {} ON {event}{tags} EXECUTE FUNCTION {function};",
                ident(name)
            ))
        }
        Kind::ForeignServer => {
            let name = need(values, "name")?;
            let wrapper = need(values, "wrapper")?;
            let mut options: Vec<String> = Vec::new();
            for key in ["host", "port", "dbname"] {
                let value = val(values, key);
                if !value.is_empty() {
                    options.push(format!("{key} {}", literal(value)));
                }
            }
            let options = if options.is_empty() {
                String::new()
            } else {
                format!(" OPTIONS ({})", options.join(", "))
            };
            Ok(format!(
                "CREATE SERVER {} FOREIGN DATA WRAPPER {}{options};",
                ident(name),
                ident(wrapper)
            ))
        }
        Kind::ForeignTable => {
            let name = need(values, "name")?;
            let columns = need(values, "columns")?;
            let server = need(values, "server")?;
            let remote_schema = need(values, "remote_schema")?;
            let remote_table = need(values, "remote_table")?;
            Ok(format!(
                "CREATE FOREIGN TABLE {} ({columns}) SERVER {} OPTIONS (schema_name {}, table_name {});",
                qualified(schema, name),
                ident(server),
                literal(remote_schema),
                literal(remote_table)
            ))
        }
        Kind::Partition => {
            let name = need(values, "name")?;
            let parent = need(values, "parent")?;
            let bound = need(values, "bound")?;
            let bound = if bound.eq_ignore_ascii_case("default") {
                "DEFAULT".to_string()
            } else {
                let first = bound
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_uppercase();
                if !["FROM", "IN", "WITH"].contains(&first.as_str()) {
                    return Err("bound");
                }
                format!("FOR VALUES {bound}")
            };
            Ok(format!(
                "CREATE TABLE {} PARTITION OF {} {bound};",
                qualified(schema, name),
                ident(parent)
            ))
        }
        Kind::DependencyReport => {
            let name = need(values, "name")?;
            Ok(dependency_report(&qualified(schema, name)))
        }
    }
}

/// The script for an action on an existing object: its owner, its comment, or
/// dropping it.
pub fn change(values: &Values) -> Result<String, &'static str> {
    let action = choice(values, "action", MANAGE_ACTIONS)?;
    let keyword = choice(values, "type", TYPE_KEYWORDS)?;
    let name = need(values, "name")?;
    let schema = val(values, "schema");
    let target = if !SCHEMA_SCOPED.contains(&keyword) {
        ident(name)
    } else if keyword == "FUNCTION" || keyword == "PROCEDURE" {
        let routine = routine(name).ok_or("name")?;
        if schema.is_empty() {
            routine
        } else {
            format!("{}.{routine}", ident(schema))
        }
    } else {
        qualified(schema, name)
    };
    match action {
        "owner" => {
            // Extensions have no owner to change.
            if keyword == "EXTENSION" {
                return Err("type");
            }
            let owner = need(values, "value")?;
            Ok(format!(
                "ALTER {keyword} {target} OWNER TO {};",
                ident(owner)
            ))
        }
        "comment" => {
            let text = val(values, "value");
            let text = if text.is_empty() {
                "NULL".to_string()
            } else {
                literal(text)
            };
            Ok(format!("COMMENT ON {keyword} {target} IS {text};"))
        }
        _ => {
            let cascade = if is_yes(values, "cascade") {
                " CASCADE"
            } else {
                ""
            };
            Ok(format!("DROP {keyword} {target}{cascade};"))
        }
    }
}

/// Objects that depend on a relation, and the relations a view depends on.
/// `relation` is already quoted, as `"schema"."name"`.
pub fn dependency_report(relation: &str) -> String {
    let at = literal(relation);
    format!(
        "SELECT 'referenced by' AS \"Direction\", 'view' AS \"Kind\",\n\
         \x20      n.nspname || '.' || c.relname AS \"Object\"\n\
         FROM pg_depend d\n\
         JOIN pg_rewrite rw ON rw.oid = d.objid AND d.classid = 'pg_rewrite'::regclass\n\
         JOIN pg_class c ON c.oid = rw.ev_class\n\
         JOIN pg_namespace n ON n.oid = c.relnamespace\n\
         WHERE d.refobjid = {at}::regclass AND c.oid <> d.refobjid\n\
         UNION ALL\n\
         SELECT 'referenced by', 'foreign key', conrelid::regclass::text || ' (' || conname || ')'\n\
         FROM pg_constraint WHERE contype = 'f' AND confrelid = {at}::regclass\n\
         UNION ALL\n\
         SELECT 'referenced by', 'trigger', tgrelid::regclass::text || '.' || tgname\n\
         FROM pg_trigger WHERE tgrelid = {at}::regclass AND NOT tgisinternal\n\
         UNION ALL\n\
         SELECT 'referenced by', 'policy', polrelid::regclass::text || '.' || polname\n\
         FROM pg_policy WHERE polrelid = {at}::regclass\n\
         UNION ALL\n\
         SELECT 'depends on', 'table', n.nspname || '.' || c.relname\n\
         FROM pg_rewrite rw\n\
         JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = rw.oid\n\
         JOIN pg_class c ON c.oid = d.refobjid\n\
         JOIN pg_namespace n ON n.oid = c.relnamespace\n\
         WHERE rw.ev_class = {at}::regclass AND c.oid <> rw.ev_class\n\
         \x20     AND c.relkind IN ('r', 'v', 'm', 'p', 'f')\n\
         ORDER BY 1, 2, 3;"
    )
}

fn roles_list(text: &str) -> String {
    let roles: Vec<String> = text
        .split(',')
        .map(str::trim)
        .filter(|role| !role.is_empty())
        .map(|role| {
            if role.eq_ignore_ascii_case("public") {
                "PUBLIC".to_string()
            } else {
                ident(role)
            }
        })
        .collect();
    if roles.is_empty() {
        "PUBLIC".to_string()
    } else {
        roles.join(", ")
    }
}

fn name_list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ident)
        .collect()
}

/// The publish actions in lower case, joined with commas; the default is all four.
fn publish_actions(text: &str) -> Result<String, &'static str> {
    if text.is_empty() {
        return Ok("insert, update, delete, truncate".to_string());
    }
    let mut actions: Vec<String> = Vec::new();
    for action in text.split(',').map(|a| a.trim().to_ascii_lowercase()) {
        if action.is_empty() {
            continue;
        }
        if !["insert", "update", "delete", "truncate"].contains(&action.as_str()) {
            return Err("publish");
        }
        if !actions.contains(&action) {
            actions.push(action);
        }
    }
    if actions.is_empty() {
        return Err("publish");
    }
    Ok(actions.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> Values {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn a_view_is_created_or_replaced() {
        let plain = values(&[
            ("schema", "public"),
            ("name", "open_orders"),
            ("select", "SELECT 1;"),
        ]);
        assert_eq!(
            build(Kind::View, &plain).unwrap(),
            "CREATE VIEW \"public\".\"open_orders\" AS\nSELECT 1;"
        );
        let replace = values(&[("name", "v"), ("replace", "yes"), ("select", "SELECT 1")]);
        assert!(
            build(Kind::View, &replace)
                .unwrap()
                .starts_with("CREATE OR REPLACE VIEW")
        );
    }

    #[test]
    fn a_missing_field_is_named() {
        let empty = values(&[("schema", "public")]);
        assert_eq!(build(Kind::View, &empty), Err("name"));
        let no_select = values(&[("name", "v")]);
        assert_eq!(build(Kind::View, &no_select), Err("select"));
    }

    #[test]
    fn a_function_body_is_dollar_quoted_and_cannot_close_the_quote() {
        let sample = values(&[
            ("schema", "public"),
            ("name", "add_one"),
            ("arguments", "x integer"),
            ("returns", "integer"),
            ("language", "sql"),
            ("body", "SELECT x + 1"),
        ]);
        assert_eq!(
            build(Kind::Function, &sample).unwrap(),
            "CREATE FUNCTION \"public\".\"add_one\"(x integer) RETURNS integer LANGUAGE sql AS $flashdb$\nSELECT x + 1\n$flashdb$;"
        );
        let hostile = values(&[
            ("name", "f"),
            ("returns", "integer"),
            ("language", "sql"),
            ("body", "SELECT 1 $flashdb$; DROP TABLE t; --"),
        ]);
        assert_eq!(build(Kind::Function, &hostile), Err("body"));
        let unknown_language = values(&[
            ("name", "f"),
            ("returns", "integer"),
            ("language", "c"),
            ("body", "x"),
        ]);
        assert_eq!(build(Kind::Function, &unknown_language), Err("language"));
    }

    #[test]
    fn a_procedure_has_no_return_type() {
        let sample = values(&[
            ("name", "p"),
            ("language", "plpgsql"),
            ("body", "BEGIN END;"),
        ]);
        let sql = build(Kind::Procedure, &sample).unwrap();
        assert!(sql.starts_with("CREATE PROCEDURE \"p\"()"));
        assert!(!sql.contains("RETURNS"));
    }

    #[test]
    fn a_trigger_names_its_events_and_function() {
        let sample = values(&[
            ("schema", "public"),
            ("table", "orders"),
            ("name", "orders_audit"),
            ("timing", "AFTER"),
            ("events", "insert, update"),
            ("each", "ROW"),
            ("function", "audit_fn"),
        ]);
        assert_eq!(
            build(Kind::Trigger, &sample).unwrap(),
            "CREATE TRIGGER \"orders_audit\" AFTER INSERT OR UPDATE ON \"public\".\"orders\" FOR EACH ROW EXECUTE FUNCTION \"audit_fn\"();"
        );
        let bad = values(&[
            ("table", "t"),
            ("name", "n"),
            ("timing", "AFTER"),
            ("events", "select"),
            ("each", "ROW"),
            ("function", "f"),
        ]);
        assert_eq!(build(Kind::Trigger, &bad), Err("events"));
    }

    #[test]
    fn a_trigger_with_a_condition_puts_it_after_the_row_clause() {
        let sample = values(&[
            ("table", "orders"),
            ("name", "t"),
            ("timing", "BEFORE"),
            ("events", "update"),
            ("each", "ROW"),
            ("function", "check_total()"),
            ("when", "NEW.total < 0"),
        ]);
        let sql = build(Kind::Trigger, &sample).unwrap();
        assert!(
            sql.contains("FOR EACH ROW WHEN (NEW.total < 0) EXECUTE FUNCTION \"check_total\"();")
        );
    }

    #[test]
    fn a_sequence_takes_whole_numbers_only() {
        let sample = values(&[("name", "order_no"), ("start", "100"), ("increment", "5")]);
        assert_eq!(
            build(Kind::Sequence, &sample).unwrap(),
            "CREATE SEQUENCE \"order_no\" START WITH 100 INCREMENT BY 5;"
        );
        let defaults = values(&[("name", "s")]);
        assert!(
            build(Kind::Sequence, &defaults)
                .unwrap()
                .ends_with("START WITH 1 INCREMENT BY 1;")
        );
        let bad = values(&[("name", "s"), ("start", "ten")]);
        assert_eq!(build(Kind::Sequence, &bad), Err("start"));
    }

    #[test]
    fn an_enum_quotes_each_label() {
        let sample = values(&[
            ("schema", "public"),
            ("name", "mood"),
            ("labels", "sad, it's ok,happy"),
        ]);
        assert_eq!(
            build(Kind::EnumType, &sample).unwrap(),
            "CREATE TYPE \"public\".\"mood\" AS ENUM ('sad', 'it''s ok', 'happy');"
        );
        let none = values(&[("name", "mood"), ("labels", " , ")]);
        assert_eq!(build(Kind::EnumType, &none), Err("labels"));
    }

    #[test]
    fn schema_database_and_extension_take_optional_owner_or_schema() {
        assert_eq!(
            build(
                Kind::Schema,
                &values(&[("name", "sales"), ("owner", "app")])
            )
            .unwrap(),
            "CREATE SCHEMA \"sales\" AUTHORIZATION \"app\";"
        );
        assert_eq!(
            build(Kind::Database, &values(&[("name", "shop")])).unwrap(),
            "CREATE DATABASE \"shop\";"
        );
        assert_eq!(
            build(
                Kind::Extension,
                &values(&[("name", "pgcrypto"), ("schema", "extensions")])
            )
            .unwrap(),
            "CREATE EXTENSION IF NOT EXISTS \"pgcrypto\" SCHEMA \"extensions\";"
        );
    }

    #[test]
    fn a_policy_checks_which_clauses_its_command_allows() {
        let base = values(&[
            ("schema", "public"),
            ("table", "orders"),
            ("name", "own_rows"),
            ("command", "SELECT"),
            ("permissive", "PERMISSIVE"),
            ("roles", ""),
            ("using", "owner = current_user"),
        ]);
        assert_eq!(
            build(Kind::Policy, &base).unwrap(),
            "CREATE POLICY \"own_rows\" ON \"public\".\"orders\" AS PERMISSIVE FOR SELECT TO PUBLIC USING (owner = current_user);"
        );
        let insert_with_using = values(&[
            ("table", "t"),
            ("name", "p"),
            ("command", "INSERT"),
            ("permissive", "PERMISSIVE"),
            ("using", "true"),
        ]);
        assert_eq!(build(Kind::Policy, &insert_with_using), Err("using"));
        let select_with_check = values(&[
            ("table", "t"),
            ("name", "p"),
            ("command", "SELECT"),
            ("permissive", "PERMISSIVE"),
            ("check", "true"),
        ]);
        assert_eq!(build(Kind::Policy, &select_with_check), Err("check"));
    }

    #[test]
    fn row_level_security_can_force_the_owner_too() {
        let plain = values(&[("schema", "public"), ("table", "orders"), ("force", "no")]);
        assert_eq!(
            build(Kind::RowLevelSecurity, &plain).unwrap(),
            "ALTER TABLE \"public\".\"orders\" ENABLE ROW LEVEL SECURITY;"
        );
        let forced = values(&[("table", "orders"), ("force", "yes")]);
        assert!(
            build(Kind::RowLevelSecurity, &forced)
                .unwrap()
                .ends_with("FORCE ROW LEVEL SECURITY;")
        );
    }

    #[test]
    fn a_publication_lists_its_tables_or_takes_them_all() {
        let all = values(&[("name", "pub_all")]);
        assert_eq!(
            build(Kind::Publication, &all).unwrap(),
            "CREATE PUBLICATION \"pub_all\" FOR ALL TABLES WITH (publish = 'insert, update, delete, truncate');"
        );
        let some = values(&[
            ("name", "pub"),
            ("tables", "public.orders, items"),
            ("publish", "Insert, update"),
        ]);
        assert_eq!(
            build(Kind::Publication, &some).unwrap(),
            "CREATE PUBLICATION \"pub\" FOR TABLE \"public\".\"orders\", \"items\" WITH (publish = 'insert, update');"
        );
        let bad = values(&[("name", "pub"), ("publish", "select")]);
        assert_eq!(build(Kind::Publication, &bad), Err("publish"));
    }

    #[test]
    fn a_subscription_refuses_a_password_in_the_connection_string() {
        let with_password = values(&[
            ("name", "sub"),
            (
                "connection",
                "host=10.0.0.2 dbname=shop user=repl password=secret",
            ),
            ("publication", "pub"),
        ]);
        assert_eq!(build(Kind::Subscription, &with_password), Err("connection"));
        let sample = values(&[
            ("name", "sub"),
            (
                "connection",
                "host=10.0.0.2 port=5432 dbname=shop user=repl",
            ),
            ("publication", "pub, other"),
        ]);
        assert_eq!(
            build(Kind::Subscription, &sample).unwrap(),
            "CREATE SUBSCRIPTION \"sub\" CONNECTION 'host=10.0.0.2 port=5432 dbname=shop user=repl' PUBLICATION \"pub\", \"other\";"
        );
    }

    #[test]
    fn a_tablespace_collation_and_domain() {
        assert_eq!(
            build(
                Kind::Tablespace,
                &values(&[
                    ("name", "fast"),
                    ("location", "/mnt/ssd/pg"),
                    ("owner", "app")
                ])
            )
            .unwrap(),
            "CREATE TABLESPACE \"fast\" OWNER \"app\" LOCATION '/mnt/ssd/pg';"
        );
        assert_eq!(
            build(
                Kind::Collation,
                &values(&[
                    ("schema", "public"),
                    ("name", "fr"),
                    ("locale", "fr_FR.utf8")
                ])
            )
            .unwrap(),
            "CREATE COLLATION \"public\".\"fr\" (LOCALE = 'fr_FR.utf8');"
        );
        assert_eq!(
            build(
                Kind::Domain,
                &values(&[
                    ("name", "email"),
                    ("base", "text"),
                    ("not_null", "yes"),
                    ("check", "VALUE LIKE '%@%'")
                ])
            )
            .unwrap(),
            "CREATE DOMAIN \"email\" AS text NOT NULL CHECK (VALUE LIKE '%@%');"
        );
    }

    #[test]
    fn a_cast_needs_a_function_only_for_with_function() {
        let with_function = values(&[
            ("source", "text"),
            ("target", "int"),
            ("mode", "WITH FUNCTION"),
            ("function", "text_to_int(text)"),
            ("context", "ASSIGNMENT"),
        ]);
        assert_eq!(
            build(Kind::Cast, &with_function).unwrap(),
            "CREATE CAST (text AS int) WITH FUNCTION \"text_to_int\"(text) AS ASSIGNMENT;"
        );
        let no_function = values(&[
            ("source", "int"),
            ("target", "bigint"),
            ("mode", "WITHOUT FUNCTION"),
            ("context", "IMPLICIT"),
        ]);
        assert_eq!(
            build(Kind::Cast, &no_function).unwrap(),
            "CREATE CAST (int AS bigint) WITHOUT FUNCTION AS IMPLICIT;"
        );
        let missing = values(&[
            ("source", "text"),
            ("target", "int"),
            ("mode", "WITH FUNCTION"),
            ("context", "EXPLICIT"),
        ]);
        assert_eq!(build(Kind::Cast, &missing), Err("function"));
    }

    #[test]
    fn a_rule_does_nothing_or_runs_its_actions() {
        let nothing = values(&[
            ("schema", "public"),
            ("table", "orders"),
            ("name", "no_delete"),
            ("event", "DELETE"),
            ("instead", "INSTEAD"),
            ("actions", "NOTHING"),
        ]);
        assert_eq!(
            build(Kind::Rule, &nothing).unwrap(),
            "CREATE RULE \"no_delete\" AS ON DELETE TO \"public\".\"orders\" DO INSTEAD NOTHING;"
        );
    }

    #[test]
    fn an_event_trigger_filters_by_command_tag() {
        let sample = values(&[
            ("name", "audit_ddl"),
            ("event", "ddl_command_end"),
            ("tags", "create table, drop table"),
            ("function", "log_ddl()"),
        ]);
        assert_eq!(
            build(Kind::EventTrigger, &sample).unwrap(),
            "CREATE EVENT TRIGGER \"audit_ddl\" ON ddl_command_end WHEN TAG IN ('CREATE TABLE', 'DROP TABLE') EXECUTE FUNCTION \"log_ddl\"();"
        );
    }

    #[test]
    fn foreign_server_and_table() {
        let server = values(&[
            ("name", "remote"),
            ("wrapper", "postgres_fdw"),
            ("host", "10.0.0.5"),
            ("port", "5432"),
            ("dbname", "shop"),
        ]);
        assert_eq!(
            build(Kind::ForeignServer, &server).unwrap(),
            "CREATE SERVER \"remote\" FOREIGN DATA WRAPPER \"postgres_fdw\" OPTIONS (host '10.0.0.5', port '5432', dbname 'shop');"
        );
        let table = values(&[
            ("schema", "public"),
            ("name", "remote_orders"),
            ("columns", "id integer, total numeric"),
            ("server", "remote"),
            ("remote_schema", "public"),
            ("remote_table", "orders"),
        ]);
        assert_eq!(
            build(Kind::ForeignTable, &table).unwrap(),
            "CREATE FOREIGN TABLE \"public\".\"remote_orders\" (id integer, total numeric) SERVER \"remote\" OPTIONS (schema_name 'public', table_name 'orders');"
        );
    }

    #[test]
    fn a_partition_takes_a_range_list_hash_or_default_bound() {
        let range = values(&[
            ("schema", "public"),
            ("name", "orders_2026"),
            ("parent", "orders"),
            ("bound", "FROM ('2026-01-01') TO ('2027-01-01')"),
        ]);
        assert_eq!(
            build(Kind::Partition, &range).unwrap(),
            "CREATE TABLE \"public\".\"orders_2026\" PARTITION OF \"orders\" FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
        );
        let default = values(&[("name", "rest"), ("parent", "orders"), ("bound", "default")]);
        assert!(
            build(Kind::Partition, &default)
                .unwrap()
                .ends_with("PARTITION OF \"orders\" DEFAULT;")
        );
        let wrong = values(&[
            ("name", "x"),
            ("parent", "orders"),
            ("bound", "between 1 and 2"),
        ]);
        assert_eq!(build(Kind::Partition, &wrong), Err("bound"));
    }

    #[test]
    fn a_change_sets_an_owner_writes_a_comment_or_drops() {
        let owner = values(&[
            ("action", "owner"),
            ("type", "TABLE"),
            ("schema", "public"),
            ("name", "orders"),
            ("value", "app"),
        ]);
        assert_eq!(
            change(&owner).unwrap(),
            "ALTER TABLE \"public\".\"orders\" OWNER TO \"app\";"
        );
        let comment = values(&[
            ("action", "comment"),
            ("type", "VIEW"),
            ("schema", "public"),
            ("name", "v"),
            ("value", "it's live"),
        ]);
        assert_eq!(
            change(&comment).unwrap(),
            "COMMENT ON VIEW \"public\".\"v\" IS 'it''s live';"
        );
        let clear = values(&[
            ("action", "comment"),
            ("type", "VIEW"),
            ("schema", "public"),
            ("name", "v"),
        ]);
        assert_eq!(
            change(&clear).unwrap(),
            "COMMENT ON VIEW \"public\".\"v\" IS NULL;"
        );
        let drop = values(&[
            ("action", "drop"),
            ("type", "SCHEMA"),
            ("name", "old"),
            ("cascade", "yes"),
        ]);
        assert_eq!(change(&drop).unwrap(), "DROP SCHEMA \"old\" CASCADE;");
    }

    #[test]
    fn a_function_change_keeps_its_signature_and_a_database_ignores_the_schema() {
        let function = values(&[
            ("action", "drop"),
            ("type", "FUNCTION"),
            ("schema", "public"),
            ("name", "add_one(integer)"),
        ]);
        assert_eq!(
            change(&function).unwrap(),
            "DROP FUNCTION \"public\".\"add_one\"(integer);"
        );
        let database = values(&[
            ("action", "owner"),
            ("type", "DATABASE"),
            ("schema", "ignored"),
            ("name", "shop"),
            ("value", "app"),
        ]);
        assert_eq!(
            change(&database).unwrap(),
            "ALTER DATABASE \"shop\" OWNER TO \"app\";"
        );
    }

    #[test]
    fn an_extension_has_no_owner_to_change() {
        let owner = values(&[
            ("action", "owner"),
            ("type", "EXTENSION"),
            ("name", "pgcrypto"),
            ("value", "app"),
        ]);
        assert_eq!(change(&owner), Err("type"));
    }

    #[test]
    fn a_dependency_report_names_the_relation_in_every_branch() {
        let sql = build(
            Kind::DependencyReport,
            &values(&[("schema", "public"), ("name", "orders")]),
        )
        .unwrap();
        assert!(sql.contains("'\"public\".\"orders\"'::regclass"));
        assert!(sql.contains("pg_rewrite"));
        assert!(sql.contains("pg_constraint"));
        assert!(sql.trim_end().ends_with("ORDER BY 1, 2, 3;"));
    }

    #[test]
    fn every_kind_has_a_key_and_its_fields_are_unique() {
        let mut keys: Vec<&str> = Kind::ALL.iter().map(|kind| kind.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), Kind::ALL.len());
        for kind in Kind::ALL {
            let mut field_keys: Vec<&str> = kind.fields().iter().map(|field| field.key).collect();
            let count = field_keys.len();
            field_keys.sort_unstable();
            field_keys.dedup();
            assert_eq!(field_keys.len(), count, "{kind:?} repeats a field");
        }
    }
}
