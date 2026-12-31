//! Redis key actions the table tab and the explorer call: a key's type and expiry,
//! and the key listing. Writes go through `query_transaction`, which records them.

use super::{Backend, active_connection, fail};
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
