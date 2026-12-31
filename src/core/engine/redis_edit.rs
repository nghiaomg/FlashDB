//! Redis writes made from the grid. Each edit, deleted row and added row
//! becomes Redis commands, quoted so that `redis_driver::tokenize` reads back
//! exactly the text the grid shows. Redis has no NULL and no table of its own:
//! the key a table shows is the key itself, and its rows are named by the key's
//! primary-key column.

use crate::core::security::secrets::is_secret_name;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// The kind of a key, which the grid shows as a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Text,
    Hash,
    List,
    Set,
    SortedSet,
    Stream,
}

impl Shape {
    /// The kind of a key of the type `TYPE` reports.
    pub fn of_type(key_type: &str) -> Option<Shape> {
        match key_type {
            "string" => Some(Shape::Text),
            "hash" => Some(Shape::Hash),
            "list" => Some(Shape::List),
            "set" => Some(Shape::Set),
            "zset" => Some(Shape::SortedSet),
            "stream" => Some(Shape::Stream),
            _ => None,
        }
    }

    /// The column that names a row, when rows can be changed or deleted by it.
    /// A list item is named by its index, and a stream entry by its ID. Each
    /// write to either is guarded by the value the grid showed, so a row that
    /// changed is refused, not overwritten (see `list_update_command` and
    /// `stream_update_commands`).
    pub fn primary_key(self) -> Option<&'static str> {
        match self {
            Shape::Text => Some("key"),
            Shape::Hash => Some("field"),
            Shape::Set | Shape::SortedSet => Some("member"),
            Shape::List => Some("index"),
            Shape::Stream => Some("id"),
        }
    }

    /// Whether the grid can add a row to a key of this kind.
    pub fn takes_rows(self) -> bool {
        matches!(
            self,
            Shape::Hash | Shape::List | Shape::Set | Shape::SortedSet | Shape::Stream
        )
    }
}

/// The kind of a key from the column names the grid shows.
pub fn shape_of_columns<S: AsRef<str>>(columns: &[S]) -> Option<Shape> {
    let has = |name: &str| columns.iter().any(|column| column.as_ref() == name);
    if has("field") {
        Some(Shape::Hash)
    } else if has("index") {
        Some(Shape::List)
    } else if has("member") && has("score") {
        Some(Shape::SortedSet)
    } else if has("member") {
        Some(Shape::Set)
    } else if has("id") {
        Some(Shape::Stream)
    } else if has("value") {
        Some(Shape::Text)
    } else {
        None
    }
}

/// The kind of a row's key from its primary-key column and the grid's columns.
/// A set and a sorted set both name their rows by member; the score column
/// tells them apart.
fn shape_of_row(primary_key: &str, columns: &[&str]) -> Option<Shape> {
    match primary_key {
        "key" => Some(Shape::Text),
        "field" => Some(Shape::Hash),
        "index" => Some(Shape::List),
        "id" => Some(Shape::Stream),
        "member" if columns.contains(&"score") => Some(Shape::SortedSet),
        "member" => Some(Shape::Set),
        _ => None,
    }
}

/// The text the grid shows for a value. Redis has no NULL, so NULL is empty.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Whether text is the `\x` hex form the grid shows for binary data.
pub fn is_hex_form(text: &str) -> bool {
    text.strip_prefix("\\x").is_some_and(|hex| {
        !hex.is_empty()
            && hex.len().is_multiple_of(2)
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

/// A key or row name. Names are read as text, so a name that is not valid
/// UTF-8 shows replacement characters, and the grid cannot address it.
fn identity<'a>(text: &'a str, what: &str) -> Result<&'a str, String> {
    if text.contains('\u{FFFD}') {
        return Err(format!(
            "{what} is not valid text, so the grid cannot address it"
        ));
    }
    Ok(text)
}

/// A value to write. The grid shows binary data as `\x` hex, and writing that
/// text back would store the hex characters in place of the bytes.
fn writable(text: &str) -> Result<&str, String> {
    if is_hex_form(text) {
        return Err(
            "this value is binary data, which the grid cannot write back; change it in the console"
                .to_string(),
        );
    }
    Ok(text)
}

/// The text typed into a form column, or empty when there is none.
fn typed<'a>(values: &'a HashMap<String, String>, column: &str) -> &'a str {
    values.get(column).map(String::as_str).unwrap_or_default()
}

/// The text typed into a form column that must name the row.
fn required<'a>(values: &'a HashMap<String, String>, column: &str) -> Result<&'a str, String> {
    let text = typed(values, column);
    if text.is_empty() {
        return Err(format!("`{column}` is required"));
    }
    identity(text, "This name")
}

/// Wraps `text` in double quotes, escaping what `tokenize` reads as escapes, so
/// that the value reads back unchanged and never ends a command line early.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// A score as `ZADD` takes it: a number, `inf` or `-inf`.
pub fn score_text(text: &str) -> Result<String, String> {
    let trimmed = writable(text.trim())?;
    match trimmed.parse::<f64>() {
        Ok(number) if !number.is_nan() => Ok(trimmed.to_string()),
        _ => Err(format!("`{text}` is not a score")),
    }
}

/// The command that writes one cell of a row. `key` is the table's key,
/// `primary_key` and `pk_value` name the row, and `column` is the edited column.
pub fn update_command(
    key: &str,
    primary_key: &str,
    pk_value: &str,
    column: &str,
    new_value: &str,
) -> Result<String, String> {
    let key = identity(key, "This key")?;
    let row = identity(pk_value, "This row")?;
    match (primary_key, column) {
        ("key", "value") if row != key => Err("this row does not belong to the key".to_string()),
        // KEEPTTL keeps the expiry the key already has.
        ("key", "value") => Ok(format!(
            "SET {} {} KEEPTTL",
            quote(key),
            quote(writable(new_value)?)
        )),
        ("field", "value") => Ok(format!(
            "HSET {} {} {}",
            quote(key),
            quote(row),
            quote(writable(new_value)?)
        )),
        ("member", "score") => Ok(format!(
            "ZADD {} {} {}",
            quote(key),
            quote(&score_text(new_value)?),
            quote(row)
        )),
        _ => Err(format!("column `{column}` cannot be edited in place")),
    }
}

/// The command that deletes the row named `pk_value` from the key `key`.
/// `columns` are the grid's columns, which tell a sorted set from a set.
pub fn delete_command(
    key: &str,
    primary_key: &str,
    pk_value: &str,
    columns: &[&str],
) -> Result<String, String> {
    let key = identity(key, "This key")?;
    let row = identity(pk_value, "This row")?;
    let shape = shape_of_row(primary_key, columns)
        .ok_or_else(|| "rows of this key cannot be deleted from the grid".to_string())?;
    match shape {
        Shape::Text if row == key => Ok(format!("UNLINK {}", quote(key))),
        Shape::Text => Err("this row does not belong to the key".to_string()),
        Shape::Hash => Ok(format!("HDEL {} {}", quote(key), quote(row))),
        Shape::Set => Ok(format!("SREM {} {}", quote(key), quote(row))),
        Shape::SortedSet => Ok(format!("ZREM {} {}", quote(key), quote(row))),
        Shape::List => Err(
            "a list item is deleted only with the value it holds, see `list_delete_command`"
                .to_string(),
        ),
        Shape::Stream => Err(
            "a stream entry is deleted only with the fields it holds, see `stream_delete_command`"
                .to_string(),
        ),
    }
}

/// The commands that put back one row the grid deleted from a Redis key, or
/// `None` when the grid cannot put it back. `ttl_ms` is the key's expiry as the
/// grid last read it: -1 when the key has none, and `None` when it is not known.
/// A list item is positional and a stream entry keeps its ID, so neither comes
/// back, and nor does binary data or a name that holds a secret. Every command
/// only adds: a value that exists stays as it is, and so does an expiry that is
/// already set (`PEXPIRE ... NX` needs Redis 7.0 or later).
pub fn restore_commands(
    key: &str,
    primary_key: &str,
    row: &Map<String, Value>,
    ttl_ms: Option<i64>,
) -> Result<Option<Vec<String>>, String> {
    let Some(ttl_ms) = ttl_ms.filter(|ttl| *ttl >= -1) else {
        return Ok(None);
    };
    let key = identity(key, "This key")?;
    let columns: Vec<&str> = row.keys().map(String::as_str).collect();
    let Some(shape) = shape_of_row(primary_key, &columns) else {
        return Ok(None);
    };
    let name = row.get(primary_key).map(value_text).unwrap_or_default();
    let name = identity(&name, "This row")?;
    let value = row.get("value").map(value_text).unwrap_or_default();
    if is_hex_form(name) || is_hex_form(&value) || is_secret_name(key) || is_secret_name(name) {
        return Ok(None);
    }
    let mut commands = match shape {
        Shape::List | Shape::Stream => return Ok(None),
        Shape::Text => {
            if name != key {
                return Err("this row does not belong to the key".to_string());
            }
            // The key is its own row, so its value and its expiry go back in one command.
            let mut set = format!("SET {} {} NX", quote(key), quote(&value));
            if ttl_ms > 0 {
                set.push_str(&format!(" PX {ttl_ms}"));
            }
            return Ok(Some(vec![set]));
        }
        Shape::Hash => vec![format!(
            "HSETNX {} {} {}",
            quote(key),
            quote(name),
            quote(&value)
        )],
        Shape::Set => vec![format!("SADD {} {}", quote(key), quote(name))],
        Shape::SortedSet => {
            let score = row.get("score").map(value_text).unwrap_or_default();
            vec![format!(
                "ZADD {} NX {} {}",
                quote(key),
                score_text(&score)?,
                quote(name)
            )]
        }
    };
    // Deleting the last item removes the key and its expiry with it, so the expiry
    // goes back on the recreated key. On a key that still exists, NX leaves it alone.
    if ttl_ms > 0 {
        commands.push(format!("PEXPIRE {} {ttl_ms} NX", quote(key)));
    }
    Ok(Some(commands))
}

/// The command that adds one row to the key `key`. `columns` are the form's
/// columns and `values` the text typed into each, by name. A hash field that
/// already exists is overwritten, and a list item is appended to the end.
pub fn insert_command(
    key: &str,
    columns: &[String],
    values: &HashMap<String, String>,
) -> Result<String, String> {
    let key = identity(key, "This key")?;
    let shape = shape_of_columns(columns)
        .filter(|shape| shape.takes_rows())
        .ok_or_else(|| {
            "rows can be added to hashes, lists, sets, sorted sets and streams only".to_string()
        })?;
    Ok(match shape {
        Shape::Hash => format!(
            "HSET {} {} {}",
            quote(key),
            quote(required(values, "field")?),
            quote(writable(typed(values, "value"))?)
        ),
        Shape::Set => format!("SADD {} {}", quote(key), quote(required(values, "member")?)),
        Shape::SortedSet => format!(
            "ZADD {} {} {}",
            quote(key),
            quote(&score_text(required(values, "score")?)?),
            quote(required(values, "member")?)
        ),
        Shape::List => format!(
            "RPUSH {} {}",
            quote(key),
            quote(writable(typed(values, "value"))?)
        ),
        Shape::Stream => {
            // The form's fields are JSON text, as the grid shows an entry's fields.
            let fields = Value::String(typed(values, "fields").to_string());
            return stream_add_command(key, typed(values, "id"), &fields);
        }
        Shape::Text => {
            return Err(
                "rows can be added to hashes, lists, sets, sorted sets and streams only"
                    .to_string(),
            );
        }
    })
}

/// Seconds for `EXPIRE`, as typed: a whole number of at least 1. The value is
/// parsed here, so the command carries an integer and nothing else.
pub fn parse_seconds(text: &str) -> Result<i64, String> {
    match text.trim().parse::<i64>() {
        Ok(seconds) if seconds >= 1 => Ok(seconds),
        _ => Err("the expiry must be a whole number of seconds, at least 1".to_string()),
    }
}

/// `EXPIRE` gives a key `seconds` more to live.
pub fn expire_command(key: &str, seconds: i64) -> Result<String, String> {
    if seconds < 1 {
        return Err("the expiry must be at least 1 second".to_string());
    }
    Ok(format!("EXPIRE {} {seconds}", quote(identity(key, "key")?)))
}

/// `PERSIST` removes a key's expiry, so it lives until it is deleted.
pub fn persist_command(key: &str) -> Result<String, String> {
    Ok(format!("PERSIST {}", quote(identity(key, "key")?)))
}

/// `RENAMENX` renames a key only when the new name is free, so a rename never
/// replaces another key. The key keeps its expiry.
pub fn rename_command(key: &str, new_name: &str) -> Result<String, String> {
    let key = identity(key, "key")?;
    let new_name = identity(new_name, "the new key name")?;
    if new_name.trim().is_empty() {
        return Err("the new key name is empty".to_string());
    }
    if new_name == key {
        return Err("the new key name is the same as the old one".to_string());
    }
    Ok(format!("RENAMENX {} {}", quote(key), quote(new_name)))
}

/// `UNLINK` deletes a whole key. The server frees its memory in the background.
pub fn unlink_command(key: &str) -> Result<String, String> {
    Ok(format!("UNLINK {}", quote(identity(key, "key")?)))
}

/// The position of a list item, as the grid numbers it.
fn list_index(text: &str) -> Result<String, String> {
    text.parse::<u64>()
        .map(|index| index.to_string())
        .map_err(|_| "this item has no position in the list".to_string())
}

/// `LSETIF` sets the item at `index` to `new_value`, but only while the item still
/// holds `expected`, the value the grid showed. The driver checks that under WATCH,
/// so an item another client moved or changed is refused, not overwritten.
pub fn list_update_command(
    key: &str,
    index: &str,
    expected: &str,
    new_value: &str,
) -> Result<String, String> {
    let key = identity(key, "This key")?;
    Ok(format!(
        "LSETIF {} {} {} {}",
        quote(key),
        list_index(index)?,
        quote(writable(expected)?),
        quote(writable(new_value)?)
    ))
}

/// `LREMIF` removes the item at `index`, but only while it still holds `expected`.
/// It is guarded the same way as `list_update_command`.
pub fn list_delete_command(key: &str, index: &str, expected: &str) -> Result<String, String> {
    let key = identity(key, "This key")?;
    Ok(format!(
        "LREMIF {} {} {}",
        quote(key),
        list_index(index)?,
        quote(writable(expected)?)
    ))
}

/// The message for fields that are neither a JSON object nor a flat list of names
/// and values.
const FIELDS_HINT: &str = "the fields are a JSON object of names and values, such as {\"name\": \"value\"}, or a flat list of names and values";

/// A field's name or value as text. Redis has no NULL, and a field holds text.
fn field_text(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(_) | Value::Bool(_) => Ok(value.to_string()),
        _ => Err("a field holds text, not null, a list or an object".to_string()),
    }
}

/// Whether text is a whole number that fits in 64 bits, as a stream ID needs.
fn is_number(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && text.parse::<u64>().is_ok()
}

/// A stream entry's ID as Redis writes it: `milliseconds-sequence`, or only
/// `milliseconds`.
pub fn stream_entry_id(text: &str) -> Result<&str, String> {
    let well_formed = match text.split_once('-') {
        Some((milliseconds, sequence)) => is_number(milliseconds) && is_number(sequence),
        None => is_number(text),
    };
    if well_formed {
        Ok(text)
    } else {
        Err(format!(
            "`{text}` is not a stream entry ID, such as 1700000000000-0"
        ))
    }
}

/// The `(name, value)` pairs of a stream entry, in the order the grid shows them.
/// The grid shows an entry's fields as a JSON object, or as the flat list of names
/// and values when a name repeats, since an object would drop one. Either form may
/// also come as the JSON text the grid holds.
pub fn stream_pairs(fields: &Value) -> Result<Vec<(String, String)>, String> {
    let from_text;
    let fields = match fields {
        Value::String(text) => {
            from_text = serde_json::from_str::<Value>(text).map_err(|_| FIELDS_HINT.to_string())?;
            &from_text
        }
        other => other,
    };
    let pairs = match fields {
        Value::Object(map) => map
            .iter()
            .map(|(name, value)| Ok((name.clone(), field_text(value)?)))
            .collect::<Result<Vec<_>, String>>()?,
        Value::Array(items) if items.len() % 2 == 0 => items
            .chunks(2)
            .map(|pair| Ok((field_text(&pair[0])?, field_text(&pair[1])?)))
            .collect::<Result<Vec<_>, String>>()?,
        _ => return Err(FIELDS_HINT.to_string()),
    };
    if pairs.is_empty() {
        return Err("a stream entry needs at least one field".to_string());
    }
    for (name, value) in &pairs {
        identity(name, "A field name")?;
        writable(name)?;
        writable(value)?;
    }
    Ok(pairs)
}

/// `XDELIF` deletes the entry `id` of the stream `key`, but only while the entry
/// still holds exactly `fields`, the fields the grid showed. The driver checks that
/// under WATCH, so an entry that changed or went is refused.
pub fn stream_delete_command(key: &str, id: &str, fields: &Value) -> Result<String, String> {
    let key = identity(key, "This key")?;
    let id = stream_entry_id(identity(id, "This row")?)?;
    let mut tokens = vec!["XDELIF".to_string(), quote(key), quote(id)];
    for (name, value) in stream_pairs(fields)? {
        tokens.push(quote(&name));
        tokens.push(quote(&value));
    }
    Ok(tokens.join(" "))
}

/// `XADD` adds an entry to the end of the stream `key`. A blank ID, or `*`, has the
/// server choose the ID, which is greater than every ID already in the stream.
pub fn stream_add_command(key: &str, id: &str, fields: &Value) -> Result<String, String> {
    let key = identity(key, "This key")?;
    let id = match id.trim() {
        "" | "*" => "*",
        text => stream_entry_id(text)?,
    };
    let mut tokens = vec!["XADD".to_string(), quote(key), quote(id)];
    for (name, value) in stream_pairs(fields)? {
        tokens.push(quote(&name));
        tokens.push(quote(&value));
    }
    Ok(tokens.join(" "))
}

/// Replaces the entry `id` of the stream `key` with one that holds `new_fields`. An
/// entry cannot change in place, and Redis refuses an ID that is not past the stream's
/// last, so the old ID cannot come back: the new entry takes a new ID from the server.
/// The delete is guarded by `old_fields`, so when the entry changed since the grid
/// read it, nothing is written.
pub fn stream_update_commands(
    key: &str,
    id: &str,
    old_fields: &Value,
    new_fields: &Value,
) -> Result<Vec<String>, String> {
    Ok(vec![
        stream_delete_command(key, id, old_fields)?,
        stream_add_command(key, "", new_fields)?,
    ])
}

/// The text the grid runs for `commands`, one per line, against database `db`.
/// The first line selects the database, so the commands never run in whichever
/// database the connection happened to use last.
pub fn statement(db: u32, commands: &[String]) -> String {
    let mut text = format!("SELECT {db}");
    for command in commands {
        text.push('\n');
        text.push_str(command);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::engine::redis_driver::{
        prepare_transaction_commands, split_redis_commands, tokenize,
    };

    fn args(command: &str) -> Vec<String> {
        tokenize(command)
    }

    fn form(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect()
    }

    fn names(columns: &[&str]) -> Vec<String> {
        columns.iter().map(|column| column.to_string()).collect()
    }

    #[test]
    fn quoting_reads_back_the_same_text() {
        for text in [
            "plain",
            "with spaces",
            "quote \" and 'single'",
            "back\\slash",
            "line\nbreak\r\nand\ttab",
            "ends with backslash\\",
            "# not a comment",
            "semi; colon;",
            "unicode: đà nẵng 🙂",
            "",
        ] {
            assert_eq!(args(&format!("SET k {}", quote(text)))[2], text, "{text:?}");
        }
    }

    #[test]
    fn a_quoted_value_never_splits_a_command_line() {
        let command = format!("SET k {}", quote("one\ntwo"));
        assert_eq!(split_redis_commands(&command).len(), 1);
    }

    #[test]
    fn string_values_are_set_and_keep_their_ttl() {
        let command = update_command("user:1", "key", "user:1", "value", "Anna").unwrap();
        assert_eq!(args(&command), ["SET", "user:1", "Anna", "KEEPTTL"]);
    }

    #[test]
    fn hash_and_sorted_set_edits_name_the_row() {
        let hash = update_command("h", "field", "name", "value", "Bo b").unwrap();
        assert_eq!(args(&hash), ["HSET", "h", "name", "Bo b"]);
        let zset = update_command("z", "member", "m", "score", "1.5").unwrap();
        assert_eq!(args(&zset), ["ZADD", "z", "1.5", "m"]);
    }

    #[test]
    fn names_and_set_members_are_never_edited_in_place() {
        assert!(update_command("h", "field", "f", "key", "x").is_err());
        assert!(update_command("s", "member", "m", "member", "x").is_err());
        assert!(update_command("k", "key", "other", "value", "x").is_err());
    }

    #[test]
    fn scores_are_checked_before_they_are_sent() {
        assert!(score_text("inf").is_ok());
        assert!(score_text("-1e3").is_ok());
        assert!(score_text("nan").is_err());
        assert!(score_text("high").is_err());
    }

    #[test]
    fn binary_values_and_names_are_refused_rather_than_written_as_text() {
        assert!(is_hex_form("\\x00ff"));
        assert!(!is_hex_form("\\x0"));
        assert!(!is_hex_form("\\xzz"));
        assert!(!is_hex_form("\\x"));
        assert!(update_command("k", "key", "k", "value", "\\x00ff").is_err());
        let hash = names(&["field", "value"]);
        assert!(
            insert_command("h", &hash, &form(&[("field", "f"), ("value", "\\x00ff")])).is_err()
        );
        assert!(update_command("k", "key", "k\u{FFFD}", "value", "x").is_err());
        assert!(delete_command("h", "field", "\u{FFFD}", &["key", "field", "value"]).is_err());
    }

    #[test]
    fn each_kind_of_row_is_deleted_by_its_own_command() {
        assert_eq!(
            args(&delete_command("k", "key", "k", &["key", "value"]).unwrap()),
            ["UNLINK", "k"]
        );
        assert_eq!(
            args(&delete_command("h", "field", "f", &["key", "field", "value"]).unwrap()),
            ["HDEL", "h", "f"]
        );
        assert_eq!(
            args(&delete_command("s", "member", "m", &["key", "member"]).unwrap()),
            ["SREM", "s", "m"]
        );
        assert_eq!(
            args(&delete_command("z", "member", "m", &["key", "member", "score"]).unwrap()),
            ["ZREM", "z", "m"]
        );
    }

    #[test]
    fn list_items_and_stream_entries_are_not_deleted_by_position() {
        assert!(delete_command("l", "index", "3", &["key", "index", "value"]).is_err());
        assert!(delete_command("x", "id", "1-0", &["key", "id", "fields"]).is_err());
    }

    #[test]
    fn added_rows_match_their_kind() {
        assert_eq!(
            args(
                &insert_command(
                    "h",
                    &names(&["field", "value"]),
                    &form(&[("field", "a"), ("value", "1")])
                )
                .unwrap()
            ),
            ["HSET", "h", "a", "1"]
        );
        assert_eq!(
            args(
                &insert_command(
                    "z",
                    &names(&["member", "score"]),
                    &form(&[("member", "m"), ("score", "2")])
                )
                .unwrap()
            ),
            ["ZADD", "z", "2", "m"]
        );
        assert_eq!(
            args(&insert_command("s", &names(&["member"]), &form(&[("member", "m")])).unwrap()),
            ["SADD", "s", "m"]
        );
        assert_eq!(
            args(
                &insert_command("l", &names(&["index", "value"]), &form(&[("value", "x")]))
                    .unwrap()
            ),
            ["RPUSH", "l", "x"]
        );
    }

    #[test]
    fn added_rows_need_their_name_and_a_kind_that_takes_rows() {
        let hash = names(&["field", "value"]);
        assert!(insert_command("h", &hash, &HashMap::new()).is_err());
        assert!(insert_command("k", &names(&["value"]), &HashMap::new()).is_err());
        assert!(insert_command("x", &names(&["id", "fields"]), &HashMap::new()).is_err());
        let zset = names(&["member", "score"]);
        assert!(insert_command("z", &zset, &form(&[("member", "m"), ("score", "x")])).is_err());
    }

    #[test]
    fn a_kind_follows_its_columns() {
        assert_eq!(shape_of_columns(&["key", "value"]), Some(Shape::Text));
        assert_eq!(
            shape_of_columns(&["key", "field", "value"]),
            Some(Shape::Hash)
        );
        assert_eq!(
            shape_of_columns(&["key", "index", "value"]),
            Some(Shape::List)
        );
        assert_eq!(shape_of_columns(&["key", "member"]), Some(Shape::Set));
        assert_eq!(
            shape_of_columns(&["key", "member", "score"]),
            Some(Shape::SortedSet)
        );
        assert_eq!(
            shape_of_columns(&["key", "id", "fields"]),
            Some(Shape::Stream)
        );
        assert_eq!(Shape::of_type("zset"), Some(Shape::SortedSet));
        assert_eq!(Shape::of_type("none"), None);
        assert_eq!(Shape::List.primary_key(), Some("index"));
        assert_eq!(Shape::Set.primary_key(), Some("member"));
        assert_eq!(Shape::Stream.primary_key(), Some("id"));
    }

    #[test]
    fn a_statement_selects_its_database_before_the_commands() {
        let text = statement(3, &["HSET h a 1".to_string(), "HDEL h b".to_string()]);
        assert_eq!(text, "SELECT 3\nHSET h a 1\nHDEL h b");
    }

    #[test]
    fn generated_statements_pass_the_transaction_check() {
        let commands = [
            update_command("h", "field", "a", "value", "x y").unwrap(),
            delete_command("s", "member", "m", &["key", "member"]).unwrap(),
            insert_command(
                "l",
                &names(&["index", "value"]),
                &form(&[("value", "tail")]),
            )
            .unwrap(),
        ];
        let batch = prepare_transaction_commands(&[statement(2, &commands)]).unwrap();
        assert_eq!(batch.len(), 4);
        assert_eq!(batch[0], ["SELECT", "2"]);
        assert_eq!(batch[1], ["HSET", "h", "a", "x y"]);
    }

    #[test]
    fn key_commands_quote_their_names() {
        assert_eq!(expire_command("a b", 90).unwrap(), "EXPIRE \"a b\" 90");
        assert_eq!(persist_command("k").unwrap(), "PERSIST \"k\"");
        assert_eq!(
            rename_command("old", "new key").unwrap(),
            "RENAMENX \"old\" \"new key\""
        );
        assert_eq!(unlink_command("k").unwrap(), "UNLINK \"k\"");
    }

    #[test]
    fn an_expiry_is_a_whole_number_of_seconds() {
        assert_eq!(parse_seconds(" 30 ").unwrap(), 30);
        for bad in ["", "0", "-3", "1.5", "ten", "1e3", "+"] {
            assert!(parse_seconds(bad).is_err(), "{bad}");
        }
        assert!(expire_command("k", 0).is_err());
        assert!(expire_command("k", -1).is_err());
    }

    #[test]
    fn a_rename_refuses_a_blank_same_or_unreadable_name() {
        assert!(rename_command("a", "").is_err());
        assert!(rename_command("a", "   ").is_err());
        assert!(rename_command("a", "a").is_err());
        assert!(rename_command("a", "b\u{FFFD}").is_err());
        assert!(rename_command("a\u{FFFD}", "b").is_err());
        assert!(rename_command("a", " b").is_ok());
    }

    #[test]
    fn key_commands_pass_the_transaction_check() {
        let commands = [
            expire_command("k", 5).unwrap(),
            persist_command("k").unwrap(),
            rename_command("k", "j").unwrap(),
            unlink_command("k").unwrap(),
        ];
        let batch = prepare_transaction_commands(&[statement(1, &commands)]).unwrap();
        assert_eq!(batch.len(), 5);
        assert_eq!(batch[1], ["EXPIRE", "k", "5"]);
        assert_eq!(batch[4], ["UNLINK", "k"]);
    }
}

#[cfg(test)]
mod list_guard_tests {
    use super::*;
    use crate::core::engine::redis_driver::prepare_transaction_commands;

    #[test]
    fn a_list_item_is_named_by_its_index_and_guarded_by_its_value() {
        assert_eq!(Shape::List.primary_key(), Some("index"));
        assert_eq!(
            list_update_command("k", "3", "old", "new").unwrap(),
            "LSETIF \"k\" 3 \"old\" \"new\""
        );
        assert_eq!(
            list_delete_command("k", "3", "").unwrap(),
            "LREMIF \"k\" 3 \"\""
        );
        assert!(list_update_command("k", "-1", "a", "b").is_err());
        assert!(list_delete_command("k", "1x", "a").is_err());
        // Binary data is refused, as the grid refuses to write it back.
        assert!(list_delete_command("k", "0", "\\x0a1f").is_err());
        let batch = statement(
            5,
            &[
                list_update_command("k", "1", "b", "B").unwrap(),
                list_delete_command("k", "2", "c").unwrap(),
            ],
        );
        assert!(prepare_transaction_commands(&[batch]).is_ok());
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use crate::core::engine::redis_driver::prepare_transaction_commands;
    use serde_json::json;

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn a_stream_entry_is_named_by_its_id_and_replaced_by_a_new_one() {
        assert_eq!(Shape::Stream.primary_key(), Some("id"));
        assert!(Shape::Stream.takes_rows());
        assert_eq!(
            shape_of_row("id", &["key", "id", "fields"]),
            Some(Shape::Stream)
        );
        let commands = stream_update_commands(
            "s",
            "1700000000000-0",
            &json!({"a": "1", "b": "2"}),
            &json!({"c": "3"}),
        )
        .unwrap();
        assert_eq!(
            commands,
            [
                "XDELIF \"s\" \"1700000000000-0\" \"a\" \"1\" \"b\" \"2\"",
                "XADD \"s\" \"*\" \"c\" \"3\"",
            ]
        );
    }

    #[test]
    fn a_stream_entry_keeps_its_field_order_and_its_repeated_names() {
        assert_eq!(
            stream_pairs(&json!({"b": "2", "a": "1"})).unwrap(),
            pairs(&[("b", "2"), ("a", "1")])
        );
        assert_eq!(
            stream_pairs(&json!(["a", "1", "a", "2"])).unwrap(),
            pairs(&[("a", "1"), ("a", "2")])
        );
        assert_eq!(
            stream_pairs(&Value::String("{\"a\":\"1\"}".to_string())).unwrap(),
            pairs(&[("a", "1")])
        );
        assert_eq!(
            stream_pairs(&json!({"n": 7, "ok": true})).unwrap(),
            pairs(&[("n", "7"), ("ok", "true")])
        );
        for bad in [
            json!(null),
            json!("text"),
            json!({}),
            json!([]),
            json!(["a"]),
            json!({"a": ["x"]}),
            json!({"a": null}),
            json!({"\u{FFFD}": "1"}),
            json!({"a": "\\x00ff"}),
            Value::String("{".to_string()),
            Value::String("\"x\"".to_string()),
        ] {
            assert!(stream_pairs(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stream_add_takes_a_blank_or_an_explicit_id() {
        assert_eq!(
            stream_add_command("s", "", &json!({"a": "1"})).unwrap(),
            "XADD \"s\" \"*\" \"a\" \"1\""
        );
        assert_eq!(
            stream_add_command("s", " * ", &json!({"a": "1"})).unwrap(),
            "XADD \"s\" \"*\" \"a\" \"1\""
        );
        assert_eq!(
            stream_add_command("s", "1700000000000-3", &json!({"a": "1"})).unwrap(),
            "XADD \"s\" \"1700000000000-3\" \"a\" \"1\""
        );
        assert!(stream_add_command("s", "soon", &json!({"a": "1"})).is_err());
        assert!(stream_add_command("s", "", &json!({})).is_err());
    }

    #[test]
    fn a_stream_entry_id_is_milliseconds_with_an_optional_sequence() {
        for good in ["0", "1700000000000", "1700000000000-0", "5-12"] {
            assert!(stream_entry_id(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "-1",
            "1-",
            "-",
            "1-2-3",
            "a-1",
            "1.5",
            "99999999999999999999999",
        ] {
            assert!(stream_entry_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stream_form_takes_its_fields_as_json_text() {
        let columns: Vec<String> = ["key", "id", "fields"]
            .iter()
            .map(|column| column.to_string())
            .collect();
        let values: HashMap<String, String> = [
            ("id".to_string(), String::new()),
            ("fields".to_string(), "{\"a\":\"1\"}".to_string()),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            insert_command("s", &columns, &values).unwrap(),
            "XADD \"s\" \"*\" \"a\" \"1\""
        );
        let bad: HashMap<String, String> = [("fields".to_string(), "not json".to_string())]
            .into_iter()
            .collect();
        assert!(insert_command("s", &columns, &bad).is_err());
    }

    #[test]
    fn a_stream_batch_passes_the_transaction_check() {
        let mut commands =
            stream_update_commands("s", "1-0", &json!({"a": "1"}), &json!({"b": "2"})).unwrap();
        commands.push(stream_delete_command("s", "2-0", &json!({"c": "3"})).unwrap());
        let batch = prepare_transaction_commands(&[statement(2, &commands)]).unwrap();
        assert_eq!(batch.len(), 4);
        assert_eq!(batch[0], ["SELECT", "2"]);
    }

    #[test]
    fn a_stream_entry_holding_binary_data_is_not_deleted_or_written() {
        assert!(stream_delete_command("s", "1-0", &json!({"a": "\\x00ff"})).is_err());
        assert!(
            stream_update_commands("s", "1-0", &json!({"a": "1"}), &json!({"b": "\\x00ff"}))
                .is_err()
        );
        assert!(stream_delete_command("s", "not an id", &json!({"a": "1"})).is_err());
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;
    use serde_json::json;

    fn row(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_string_comes_back_with_its_expiry_and_never_overwrites() {
        let text = row(json!({"key": "page", "value": "<h1>"}));
        assert_eq!(
            restore_commands("page", "key", &text, Some(-1)).unwrap(),
            Some(vec!["SET \"page\" \"<h1>\" NX".to_string()])
        );
        assert_eq!(
            restore_commands("page", "key", &text, Some(5000)).unwrap(),
            Some(vec!["SET \"page\" \"<h1>\" NX PX 5000".to_string()])
        );
    }

    #[test]
    fn hash_set_and_sorted_set_rows_come_back_without_overwriting() {
        let field = row(json!({"field": "city", "value": "Hanoi"}));
        assert_eq!(
            restore_commands("user", "field", &field, Some(-1)).unwrap(),
            Some(vec!["HSETNX \"user\" \"city\" \"Hanoi\"".to_string()])
        );
        let member = row(json!({"member": "ann"}));
        assert_eq!(
            restore_commands("tags", "member", &member, Some(-1)).unwrap(),
            Some(vec!["SADD \"tags\" \"ann\"".to_string()])
        );
        let scored = row(json!({"member": "ann", "score": "2.5"}));
        assert_eq!(
            restore_commands("board", "member", &scored, Some(-1)).unwrap(),
            Some(vec!["ZADD \"board\" NX 2.5 \"ann\"".to_string()])
        );
    }

    #[test]
    fn a_key_with_an_expiry_gets_it_back_without_overriding_one() {
        let field = row(json!({"field": "city", "value": "Hanoi"}));
        assert_eq!(
            restore_commands("user", "field", &field, Some(2000)).unwrap(),
            Some(vec![
                "HSETNX \"user\" \"city\" \"Hanoi\"".to_string(),
                "PEXPIRE \"user\" 2000 NX".to_string(),
            ])
        );
    }

    #[test]
    fn a_row_that_cannot_come_back_gives_no_commands() {
        let item = row(json!({"index": "3", "value": "job"}));
        assert_eq!(
            restore_commands("queue", "index", &item, Some(-1)).unwrap(),
            None
        );
        let entry = row(json!({"id": "1-0", "fields": {"a": "1"}}));
        assert_eq!(
            restore_commands("events", "id", &entry, Some(-1)).unwrap(),
            None
        );
        let binary = row(json!({"key": "blob", "value": "\\x00ff"}));
        assert_eq!(
            restore_commands("blob", "key", &binary, Some(-1)).unwrap(),
            None
        );
        let secret_field = row(json!({"field": "password", "value": "hunter2"}));
        assert_eq!(
            restore_commands("login", "field", &secret_field, Some(-1)).unwrap(),
            None
        );
        let secret_key = row(json!({"field": "city", "value": "Hanoi"}));
        assert_eq!(
            restore_commands("api_token", "field", &secret_key, Some(-1)).unwrap(),
            None
        );
        let unknown_ttl = row(json!({"field": "city", "value": "Hanoi"}));
        assert_eq!(
            restore_commands("user", "field", &unknown_ttl, None).unwrap(),
            None
        );
    }

    #[test]
    fn a_name_comes_back_quoted_and_a_bad_score_is_refused() {
        let quoted = row(json!({"field": "a\"b", "value": "x y"}));
        assert_eq!(
            restore_commands("h", "field", &quoted, Some(-1)).unwrap(),
            Some(vec!["HSETNX \"h\" \"a\\\"b\" \"x y\"".to_string()])
        );
        let bad = row(json!({"member": "ann", "score": "soon"}));
        assert!(restore_commands("board", "member", &bad, Some(-1)).is_err());
    }
}
