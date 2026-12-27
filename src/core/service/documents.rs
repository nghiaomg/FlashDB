//! MongoDB commands and whole-database copies of MongoDB and Redis.

use super::query::record;
use super::{Backend, active_connection, fail};
use serde_json::{Value, json};
use std::time::Instant;

const MONGO_CHANGES: [&str; 11] = [
    "insert",
    "update",
    "delete",
    "findAndModify",
    "create",
    "drop",
    "createIndexes",
    "dropIndexes",
    "collMod",
    "dropDatabase",
    "renameCollection",
];

/// A MongoDB command; `documents` holds the reply in Extended JSON.
pub async fn mongo_command(
    backend: &Backend,
    connection_id: &str,
    database: &str,
    command: Value,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    let start = Instant::now();
    // The command's name is its first key; only changes are worth a line.
    let changes = command
        .as_object()
        .and_then(|map| map.keys().next())
        .is_some_and(|name| MONGO_CHANGES.contains(&name.as_str()));
    let text = changes.then(|| command.to_string());
    let result = conn.mongo_command(database, command).await;
    if let Some(text) = text {
        let error = result.as_ref().err().map(String::as_str);
        record(backend, connection_id, &text, start, None, error);
    }
    match result {
        Ok(documents) => json!({ "ok": true, "documents": documents }),
        Err(error) => fail(error),
    }
}

pub async fn dump(
    backend: &Backend,
    connection_id: &str,
    database: &str,
) -> Result<Vec<Value>, String> {
    match active_connection(backend, connection_id).await {
        Ok(conn) => conn.dump(database).await,
        Err(error) => Err(error["error"].as_str().unwrap_or_default().to_string()),
    }
}

pub async fn restore_dump(
    backend: &Backend,
    connection_id: &str,
    database: &str,
    objects: &[Value],
    overwrite: bool,
) -> Result<(u64, u64), String> {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return Err(error["error"].as_str().unwrap_or_default().to_string()),
    };
    let start = Instant::now();
    let result = conn.restore_dump(database, objects, overwrite).await;
    record(
        backend,
        connection_id,
        &format!("RESTORE backup of {} objects", objects.len()),
        start,
        result.as_ref().ok().map(|(written, _)| *written),
        result.as_ref().err().map(String::as_str),
    );
    result
}
