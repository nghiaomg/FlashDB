//! The chat's MongoDB and Redis paths against real servers.

use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::service::{self, Backend};
use crate::core::storage::store::Store;
use crate::features::chat::commands::{only_reads, refusal};
use crate::features::chat::outline;
use crate::features::chat::prompt::change_report;
use serde_json::{Map, Value, json};

async fn connect(tag: &str, driver: Driver, variable: &str, port: u16, database: &str) -> Backend {
    let config = ConnectionConfig {
        id: tag.to_string(),
        driver,
        host: std::env::var(variable).expect(variable),
        port,
        database: database.to_string(),
        ..ConnectionConfig::default()
    };
    let path = std::env::temp_dir().join(format!("flashdb-chat-{tag}-{}.json", std::process::id()));
    let backend = Backend::new(Store::open(path).expect("store"));
    backend
        .store
        .set("connections", json!([config]))
        .expect("save profile");
    let reply = service::connection_connect(&backend, tag).await;
    assert_eq!(reply["ok"], true, "{reply}");
    backend
}

fn rows(reply: &Value) -> Vec<Map<String, Value>> {
    assert_eq!(reply["ok"], true, "{reply}");
    reply["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row.as_object().cloned())
        .collect()
}

/// Set `FLASHDB_TEST_REDIS` to a server without a password.
#[tokio::test]
#[ignore = "needs a Redis server"]
async fn redis_is_described_by_key_shapes_and_read_without_writing() {
    let backend = connect("chat-redis", Driver::Redis, "FLASHDB_TEST_REDIS", 6379, "9").await;
    let run = |command: &'static str| service::query_run(&backend, "chat-redis", command);
    rows(&run("FLUSHDB").await);
    for id in 1..=3 {
        let command = format!("HSET person:{id}:card name Jane{id} email jane{id}@example.com");
        rows(&service::query_run(&backend, "chat-redis", &command).await);
    }
    rows(&run("SET \"greeting\" hello-there").await);

    let outline = outline::redis(&backend, "chat-redis", 9)
        .await
        .expect("outline");
    assert!(
        outline.contains("person:*:card (3 keys) hash, fields: name, email"),
        "{outline}"
    );
    assert!(outline.contains("greeting (1 keys) string"), "{outline}");
    for value in ["Jane", "example.com", "hello-there"] {
        assert!(!outline.contains(value), "{value}: {outline}");
    }

    let read = service::query_read_only(&backend, "chat-redis", "GET greeting").await;
    assert_eq!(rows(&read)[0]["result"], "hello-there");
    let write = service::query_read_only(&backend, "chat-redis", "SET greeting bye").await;
    assert_eq!(write["ok"], false, "{write}");
    assert_eq!(rows(&run("GET greeting").await)[0]["result"], "hello-there");
    rows(&run("FLUSHDB").await);
}

/// Set `FLASHDB_TEST_MONGO` to a server without a password.
#[tokio::test]
#[ignore = "needs a MongoDB server"]
async fn mongodb_is_described_by_field_names_and_read_without_writing() {
    let database = "flashdb_chat";
    let backend = connect(
        "chat-mongo",
        Driver::MongoDb,
        "FLASHDB_TEST_MONGO",
        27017,
        database,
    )
    .await;
    let command = |operation: &str, more: Value| {
        let mut command = json!({
            "operation": operation, "database": database, "collection": "orders"
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            command[key] = value.clone();
        }
        command.to_string()
    };
    // Whatever an earlier run left behind.
    service::query_run(&backend, "chat-mongo", &command("drop", json!({}))).await;
    let insert = command(
        "insertOne",
        json!({ "document": { "total": 7, "buyer": "jane@example.com" } }),
    );
    assert_eq!(refusal(Driver::MongoDb, &insert), None);
    assert!(!only_reads(Driver::MongoDb, &insert));
    let report = change_report(&rows(
        &service::query_run(&backend, "chat-mongo", &insert).await,
    ));
    assert!(report.contains("n: 1"), "{report}");

    let outline = outline::mongo(&backend, "chat-mongo", database)
        .await
        .expect("outline");
    assert!(
        outline.contains("flashdb_chat.orders (_id, total, buyer)"),
        "{outline}"
    );
    assert!(!outline.contains("jane@example.com"), "{outline}");
    assert!(!outline.contains("admin"), "{outline}");

    let find = command("find", json!({}));
    assert!(only_reads(Driver::MongoDb, &find));
    let found = rows(&service::query_read_only(&backend, "chat-mongo", &find).await);
    assert_eq!(found[0]["buyer"], "jane@example.com");
    let delete = command("deleteMany", json!({}));
    let refused = service::query_read_only(&backend, "chat-mongo", &delete).await;
    assert_eq!(refused["ok"], false, "{refused}");
    let found = rows(&service::query_read_only(&backend, "chat-mongo", &find).await);
    assert_eq!(found.len(), 1);
    rows(&service::query_run(&backend, "chat-mongo", &command("drop", json!({}))).await);
}
