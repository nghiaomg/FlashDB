//! Redis key actions the table tab and the explorer call: a key's type and expiry,
//! and the key listing. Writes go through `query_transaction`, which records them.

use super::{Backend, active_connection, fail, ok_rows};
use crate::core::security::secrets::Secrets;
use crate::core::storage::prefs;
use serde_json::{Value, json};

/// The type and expiry of one key. `ttlMs` is -1 when the key has no expiry and
/// -2 when it does not exist.
pub async fn redis_key_info(
    backend: &Backend,
    connection_id: &str,
    schema: &str,
    key: &str,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.redis_key_info(schema, key).await {
        Ok(info) => json!({ "ok": true, "type": info.key_type, "ttlMs": info.ttl_ms }),
        Err(error) => fail(error),
    }
}

/// The server figures the monitor shows. Passwords the app knows are masked in
/// the slow log, as they are in the activity log.
pub async fn redis_overview(backend: &Backend, connection_id: &str) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.redis_server_overview().await {
        Ok(mut overview) => {
            let profiles = prefs::connections(&backend.store);
            let secrets = Secrets::collect(profiles.iter().map(|profile| &profile.config), "");
            for entry in &mut overview.slowlog {
                entry.command = secrets.redact(&entry.command);
            }
            json!({ "ok": true, "overview": overview })
        }
        Err(error) => fail(error),
    }
}

/// The keys of a database that match `pattern`, as table rows. `truncated` is
/// true when more keys matched than the listing shows.
pub async fn redis_keys(
    backend: &Backend,
    connection_id: &str,
    schema: &str,
    pattern: Option<&str>,
) -> Value {
    let conn = match active_connection(backend, connection_id).await {
        Ok(conn) => conn,
        Err(error) => return error,
    };
    match conn.redis_keys(schema, pattern).await {
        Ok(listing) => {
            let mut reply = ok_rows(listing.rows);
            reply["truncated"] = json!(listing.truncated);
            reply
        }
        Err(error) => fail(error),
    }
}
