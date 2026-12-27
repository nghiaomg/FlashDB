//! What the model is told of a MongoDB server or a Redis database, as table and
//! column names are told of a SQL one: names of collections and fields, and the
//! shapes of key names. No value is in it.

use crate::core::security::nosql::{ordinary_collection, private_database};
use crate::core::service::{self, Backend};
use serde_json::Value;
use std::collections::HashMap;

const SHOWN_DATABASES: usize = 20;
const SHOWN_COLLECTIONS: usize = 100;
const SHOWN_PATTERNS: usize = 40;
const SHOWN_FIELDS: usize = 30;
const OUTLINE_CHARS: usize = 24_000;
/// What the key list of a database stops at.
const SCANNED_KEYS: usize = 2000;

fn rows(reply: Value) -> Result<Vec<Value>, String> {
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply["rows"].as_array().cloned().unwrap_or_default())
    } else {
        Err(reply["error"]
            .as_str()
            .unwrap_or("unknown error")
            .to_string())
    }
}

fn text(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_string()
}

/// Whether a field reads as a name someone chose. An address, an id or a token
/// used as a field is a value in all but place.
fn is_field_name(name: &str) -> bool {
    let id = name.len() >= 16 && name.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    name.len() <= 40
        && name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
        && !id
}

/// Field names as they may be told, with `*` for those held back.
fn told<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut held = false;
    let mut told = Vec::new();
    for name in names {
        if is_field_name(name) && told.len() < SHOWN_FIELDS {
            told.push(name.to_string());
        } else {
            held = true;
        }
    }
    if held {
        told.push("*".to_string());
    }
    told.join(", ")
}

/// The collections of the server's own databases, the connection's first.
pub async fn mongo(
    backend: &Backend,
    connection_id: &str,
    default: &str,
) -> Result<String, String> {
    // An account may be refused the list and still read its own database.
    let mut databases: Vec<String> = rows(service::schema_schemas(backend, connection_id).await)
        .map(|names| {
            names
                .iter()
                .filter_map(|name| name.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_else(|_| vec![default.to_string()]);
    databases.retain(|name| !private_database(name));
    databases.sort_by_key(|name| name != default);

    let mut outline = format!("Databases: {}\n", databases.join(", "));
    let mut left = SHOWN_COLLECTIONS;
    for database in databases.iter().take(SHOWN_DATABASES) {
        let collections = rows(service::schema_tables(backend, connection_id, database).await)?;
        for row in collections {
            let name = text(&row, "table_name");
            if !ordinary_collection(&name) {
                continue;
            }
            if left == 0 || outline.len() >= OUTLINE_CHARS {
                outline.push_str("(More collections exist.)\n");
                return Ok(outline);
            }
            left -= 1;
            // A view or a collection the account cannot read has no fields.
            let fields =
                rows(service::schema_columns(backend, connection_id, database, &name).await)
                    .unwrap_or_default();
            let names: Vec<String> = fields
                .iter()
                .map(|field| text(field, "column_name"))
                .collect();
            outline.push_str(&format!(
                "{database}.{name} ({})\n",
                told(names.iter().map(String::as_str))
            ));
        }
    }
    Ok(outline)
}

/// A key name split at its colons, with the parts that vary made `*`. A part
/// stays when it is a plain word and, past the first, several keys share it.
fn key_patterns(keys: &[String]) -> Vec<(String, usize, &str)> {
    const DEPTH: usize = 6;
    let word = |part: &str| {
        (1..=24).contains(&part.len())
            && part
                .chars()
                .all(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '-' | '.'))
    };
    let parts: Vec<Vec<&str>> = keys.iter().map(|key| key.split(':').collect()).collect();
    let mut patterns = vec![String::new(); keys.len()];
    for depth in 0..DEPTH {
        let mut shared: HashMap<(String, &str), usize> = HashMap::new();
        for (pattern, parts) in patterns.iter().zip(&parts) {
            if let Some(part) = parts.get(depth) {
                *shared.entry((pattern.clone(), part)).or_default() += 1;
            }
        }
        for (pattern, parts) in patterns.iter_mut().zip(&parts) {
            let Some(part) = parts.get(depth) else {
                continue;
            };
            let kept = word(part) && (depth == 0 || shared[&(pattern.clone(), *part)] >= 3);
            if depth > 0 {
                pattern.push(':');
            }
            pattern.push_str(if kept { part } else { "*" });
        }
    }
    let mut counted: Vec<(String, usize, &str)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (mut pattern, (key, parts)) in patterns.into_iter().zip(keys.iter().zip(&parts)) {
        if parts.len() > DEPTH {
            pattern.push_str(":*");
        }
        match at.get(&pattern) {
            Some(&index) => counted[index].1 += 1,
            None => {
                at.insert(pattern.clone(), counted.len());
                counted.push((pattern, 1, key));
            }
        }
    }
    counted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counted
}

/// A key as one word of a command; none for one that would not stay one line.
fn quoted(key: &str) -> Option<String> {
    (!key.contains(char::is_control))
        .then(|| format!("\"{}\"", key.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// The shapes of the key names of one database, with their types and the fields
/// of their hashes.
pub async fn redis(
    backend: &Backend,
    connection_id: &str,
    database: u32,
) -> Result<String, String> {
    let schema = format!("db{database}");
    let keys: Vec<String> = rows(service::schema_tables(backend, connection_id, &schema).await)?
        .iter()
        .map(|row| text(row, "table_name"))
        .collect();
    let mut outline = format!("Database {database}.\n");
    if keys.len() >= SCANNED_KEYS {
        outline.push_str(&format!("Only {SCANNED_KEYS} keys were looked at.\n"));
    }
    let patterns = key_patterns(&keys);
    for (pattern, count, example) in patterns.iter().take(SHOWN_PATTERNS) {
        let mut line = format!("{pattern} ({count} keys)");
        if let Some(key) = quoted(example) {
            let command = format!("TYPE {key}");
            let reply = service::query_read_only(backend, connection_id, &command).await;
            let kind = rows(reply)
                .ok()
                .and_then(|rows| rows.first().map(|row| text(row, "result")))
                .unwrap_or_default();
            line.push_str(&format!(" {kind}"));
            if kind == "hash" {
                let command = format!("HKEYS {key}");
                let reply = service::query_read_only(backend, connection_id, &command).await;
                let names: Vec<String> = rows(reply)
                    .unwrap_or_default()
                    .iter()
                    .map(|row| text(row, "value"))
                    .collect();
                line.push_str(&format!(
                    ", fields: {}",
                    told(names.iter().map(String::as_str))
                ));
            }
        }
        if outline.len() + line.len() >= OUTLINE_CHARS {
            break;
        }
        outline.push_str(&line);
        outline.push('\n');
    }
    if patterns.len() > SHOWN_PATTERNS {
        outline.push_str("(More key shapes exist. Use SCAN to see them.)\n");
    }
    Ok(outline)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_keep_their_shape_and_lose_their_values() {
        let keys: Vec<String> = [
            "user:41:profile",
            "user:42:profile",
            "user:43:profile",
            "session:9f8a7b6c5d4e",
            "session:abcdefgh",
            "cache:jane@example.com",
            "counter",
        ]
        .map(String::from)
        .to_vec();
        let patterns: Vec<(String, usize)> = key_patterns(&keys)
            .into_iter()
            .map(|(pattern, count, _)| (pattern, count))
            .collect();
        assert_eq!(
            patterns,
            [
                ("user:*:profile".to_string(), 3),
                ("session:*".to_string(), 2),
                ("cache:*".to_string(), 1),
                ("counter".to_string(), 1),
            ]
        );
    }

    #[test]
    fn a_field_that_is_really_a_value_is_held_back() {
        let names = [
            "_id",
            "created_at",
            "jane@example.com",
            "550e8400-e29b-41d4-a716-446655440000",
        ];
        assert_eq!(told(names.into_iter()), "_id, created_at, *");
    }

    #[test]
    fn a_key_stays_one_word_of_one_line() {
        assert_eq!(quoted("a \"b\"").as_deref(), Some(r#""a \"b\"""#));
        assert_eq!(quoted("a\nCONFIG GET *"), None);
    }
}
