use crate::core::engine::types::TlsSettings;
use crate::core::model::driver::ConnectionConfig;
use crate::core::model::query::{Field, QueryOutput};
use mongodb::bson::{Bson, Document, doc, to_bson};
use mongodb::error::ErrorKind;
use mongodb::options::{ClientOptions, FindOptions};
use mongodb::results::CollectionType;
use mongodb::{Client, Database};
use serde_json::{Map, Number, Value};
use std::time::Duration;

const MAX_CURSOR_DOCS: usize = 1000;
const MAX_DUMP_DOCS: usize = 200_000;
const SAMPLE_DOCS: i64 = 25;

/// Redact credential-bearing text before it crosses the IPC boundary.
fn driver_error<E: std::fmt::Display>(error: E) -> String {
    crate::core::security::redact::redact_credentials(&error.to_string())
}

pub struct MongoSession {
    client: Client,
    default_database: String,
}

/// The client certificate and its key in one file, which goes when this is
/// dropped.
struct Bundle(std::path::PathBuf);

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// MongoDB expects a single certificate/key bundle; combine the two PEM files
/// into a temporary file that only this user can read, from its first byte.
fn mtls_bundle(tls: &TlsSettings) -> Result<Option<Bundle>, String> {
    if !tls.requires_client_certificate() {
        return Ok(None);
    }
    let cert = std::fs::read(&tls.client_cert_path)
        .map_err(|_| "client certificate could not be read".to_string())?;
    let key = std::fs::read(&tls.client_key_path)
        .map_err(|_| "client key could not be read".to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "flashdb-mongo-mtls-{}-{}.pem",
        std::process::id(),
        stamp
    ));
    let mut combined = cert;
    combined.push(b'\n');
    combined.extend_from_slice(&key);
    let failed = |_| "client certificate bundle could not be written".to_string();
    let mut options = std::fs::OpenOptions::new();
    // Never a file, or a link, that somebody else put there.
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(failed)?;
    let bundle = Bundle(path);
    std::io::Write::write_all(&mut file, &combined).map_err(failed)?;
    Ok(Some(bundle))
}

/// The command that makes the collection `name` with the options a backup
/// holds. The file is not trusted: nothing in it may say what is created.
/// Options a restored collection may keep. A view's `viewOn` and `pipeline`
/// are left out: a file could then create a view that runs stages on restore.
const CREATE_OPTIONS: [&str; 13] = [
    "capped",
    "size",
    "max",
    "collation",
    "validator",
    "validationLevel",
    "validationAction",
    "storageEngine",
    "indexOptionDefaults",
    "changeStreamPreAndPostImages",
    "clusteredIndex",
    "expireAfterSeconds",
    "timeseries",
];

fn create_command(name: &str, options: Document) -> Document {
    let mut create = doc! { "create": name };
    create.extend(
        options
            .into_iter()
            .filter(|(key, _)| CREATE_OPTIONS.contains(&key.as_str())),
    );
    create
}

#[cfg(test)]
mod create_command_tests {
    use super::*;

    #[test]
    fn a_restored_view_is_created_without_its_pipeline() {
        let options = doc! {
            "viewOn": "users",
            "pipeline": [{ "$out": "stolen" }],
            "capped": true,
            "size": 4096,
            "create": "other",
        };
        let command = create_command("v", options);
        assert_eq!(command.get_str("create").unwrap(), "v");
        assert!(command.get("viewOn").is_none());
        assert!(command.get("pipeline").is_none());
        assert!(command.get_bool("capped").unwrap());
        assert_eq!(command.get_i32("size").unwrap(), 4096);
    }
}

impl MongoSession {
    pub async fn open(config: &ConnectionConfig) -> Result<MongoSession, String> {
        let tls = TlsSettings::from_config(config);
        tls.validate()?;
        let bundle = mtls_bundle(&tls)?;
        let uri = mongo_uri(config, &tls, bundle.as_ref().map(|b| b.0.as_path()))?;
        let mut options = ClientOptions::parse(&uri).await.map_err(driver_error)?;
        if options.app_name.is_none() {
            options.app_name = Some("FlashDB".to_string());
        }
        let timeout = Duration::from_millis(config.connection_timeout_millis.unwrap_or(5000));
        options.connect_timeout = Some(timeout);
        options.server_selection_timeout = Some(timeout);
        let client = Client::with_options(options).map_err(driver_error)?;
        // The driver reads the certificate as the client is built, so the file
        // need not outlive that, nor be left behind by a crash.
        drop(bundle);
        let default_database = {
            let database = config.database.trim();
            if database.is_empty() {
                "test".to_string()
            } else {
                database.to_string()
            }
        };
        Ok(MongoSession {
            client,
            default_database,
        })
    }

    pub async fn server_version(&self) -> Result<String, String> {
        let out = self
            .client
            .database("admin")
            .run_command(doc! { "buildInfo": 1 })
            .await
            .map_err(driver_error)?;
        Ok(out.get_str("version").unwrap_or("MongoDB").to_string())
    }

    pub async fn databases(&self) -> Result<Vec<String>, String> {
        let mut names = self
            .client
            .list_database_names()
            .await
            .map_err(driver_error)?;
        names.sort();
        Ok(names)
    }

    pub async fn tables(&self, schema: &str) -> Result<Vec<Map<String, Value>>, String> {
        let mut names = self
            .client
            .database(schema)
            .list_collection_names()
            .await
            .map_err(driver_error)?;
        names.sort();
        Ok(names
            .into_iter()
            .map(|name| {
                let mut row = Map::new();
                row.insert(
                    "table_schema".to_string(),
                    Value::String(schema.to_string()),
                );
                row.insert("table_name".to_string(), Value::String(name));
                row.insert(
                    "table_type".to_string(),
                    Value::String("COLLECTION".to_string()),
                );
                row
            })
            .collect())
    }

    pub async fn columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let collection = self.client.database(schema).collection::<Document>(table);
        let options = FindOptions::builder().limit(Some(SAMPLE_DOCS)).build();
        let mut cursor = collection
            .find(doc! {})
            .with_options(options)
            .await
            .map_err(driver_error)?;
        let mut order: Vec<String> = vec!["_id".to_string()];
        let mut types: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        let mut nullable: std::collections::BTreeMap<String, bool> =
            std::collections::BTreeMap::new();
        let mut sampled = 0usize;
        while cursor.advance().await.map_err(driver_error)? {
            let document = cursor.deserialize_current().map_err(driver_error)?;
            sampled += 1;
            for (name, value) in &document {
                if !types.contains_key(name) {
                    // `_id` leads the list already.
                    if name != "_id" {
                        order.push(name.clone());
                    }
                    types.insert(name.clone(), bson_type_name(value).to_string());
                } else if types.get(name).map(String::as_str) != Some(bson_type_name(value)) {
                    types.insert(name.clone(), "mixed".to_string());
                }
                if matches!(value, Bson::Null) {
                    nullable.insert(name.clone(), true);
                }
            }
        }
        let _ = sampled;
        if types.is_empty() {
            types.insert("_id".to_string(), "objectId".to_string());
        }
        Ok(order
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let mut row = Map::new();
                row.insert("column_name".to_string(), Value::String(name.clone()));
                row.insert(
                    "data_type".to_string(),
                    Value::String(
                        types
                            .get(&name)
                            .cloned()
                            .unwrap_or_else(|| "unknown".to_string()),
                    ),
                );
                let is_nullable = name != "_id" && nullable.get(&name).copied().unwrap_or(false);
                row.insert(
                    "is_nullable".to_string(),
                    Value::String(if is_nullable { "YES" } else { "NO" }.to_string()),
                );
                row.insert("column_default".to_string(), Value::Null);
                row.insert("character_maximum_length".to_string(), Value::Null);
                row.insert(
                    "ordinal_position".to_string(),
                    Value::from((index + 1) as i64),
                );
                row
            })
            .collect())
    }

    pub async fn indexes(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let collection = self.client.database(schema).collection::<Document>(table);
        let mut cursor = collection.list_indexes().await.map_err(driver_error)?;
        let mut rows = Vec::new();
        while cursor.advance().await.map_err(driver_error)? {
            let model = cursor.deserialize_current().map_err(driver_error)?;
            let name = model
                .options
                .as_ref()
                .and_then(|options| options.name.clone())
                .unwrap_or_else(|| "index".to_string());
            let mut definition = Map::new();
            definition.insert(
                "key".to_string(),
                bson_to_json(&Bson::Document(model.keys.clone())),
            );
            if let Some(options) = &model.options
                && let Ok(bson) = to_bson(options)
                && let Value::Object(extra) = bson_to_json(&bson)
            {
                for (key, value) in extra {
                    definition.insert(key, value);
                }
            }
            let mut row = Map::new();
            row.insert("indexname".to_string(), Value::String(name));
            row.insert(
                "indexdef".to_string(),
                Value::String(
                    serde_json::to_string_pretty(&Value::Object(definition)).unwrap_or_default(),
                ),
            );
            rows.push(row);
        }
        Ok(rows)
    }

    pub async fn primary_keys(
        &self,
        _schema: &str,
        _table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let mut row = Map::new();
        row.insert("column_name".to_string(), Value::String("_id".to_string()));
        Ok(vec![row])
    }

    pub async fn count(
        &self,
        schema: &str,
        table: &str,
        where_clause: Option<&str>,
        _join_clause: Option<&str>,
    ) -> Result<i64, String> {
        let filter = parse_filter(where_clause)?;
        let collection = self.client.database(schema).collection::<Document>(table);
        collection
            .count_documents(filter)
            .await
            .map(|count| count as i64)
            .map_err(driver_error)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn preview(
        &self,
        schema: &str,
        table: &str,
        limit: i64,
        offset: i64,
        order_by: Option<&str>,
        order_dir: &str,
        where_clause: Option<&str>,
        select_fields: Option<&[String]>,
        _join_clause: Option<&str>,
    ) -> Result<QueryOutput, String> {
        let filter = parse_filter(where_clause)?;
        let collection = self.client.database(schema).collection::<Document>(table);
        let mut options = FindOptions::default();
        options.limit = Some(limit.clamp(1, 1000));
        options.skip = Some(offset.max(0) as u64);
        if let Some(order_by) = order_by.map(str::trim).filter(|value| !value.is_empty()) {
            if order_by.contains('$') || order_by.contains('\0') {
                return Err("Invalid sort field".to_string());
            }
            let direction = if order_dir.eq_ignore_ascii_case("DESC") {
                -1
            } else {
                1
            };
            options.sort = Some(doc! { order_by: direction });
        }
        if let Some(fields) = select_fields.filter(|fields| !fields.is_empty()) {
            let mut projection = Document::new();
            for field in fields {
                if field != "ctid" {
                    projection.insert(field.clone(), Bson::Int32(1));
                }
            }
            if !projection.is_empty() {
                options.projection = Some(projection);
            }
        }
        let mut cursor = collection
            .find(filter)
            .with_options(options)
            .await
            .map_err(driver_error)?;
        let rows = collect_documents(&mut cursor, MAX_CURSOR_DOCS).await?;
        Ok(documents_output(rows, "FIND"))
    }

    /// Runs a command written as Extended JSON and answers in relaxed Extended
    /// JSON, so types survive the round trip: the documents of a cursor, or
    /// the one reply. Rejected writes are errors.
    pub async fn command(&self, database: &str, command: Value) -> Result<Vec<Value>, String> {
        let Value::Object(map) = command else {
            return Err("Expected a JSON command object".to_string());
        };
        let command = Document::try_from(map).map_err(driver_error)?;
        let db = self.client.database(database);
        let response = db.run_command(command).await.map_err(driver_error)?;
        if let Some(first) = response
            .get_array("writeErrors")
            .ok()
            .and_then(|errors| errors.first())
            .and_then(Bson::as_document)
        {
            return Err(first
                .get_str("errmsg")
                .unwrap_or("Write failed")
                .to_string());
        }
        let documents = match response.get_document("cursor") {
            Ok(cursor) => collect_command_cursor(&db, cursor).await?,
            Err(_) => vec![response],
        };
        Ok(documents
            .into_iter()
            .map(|document| Bson::Document(document).into_relaxed_extjson())
            .collect())
    }

    /// Every collection of `database` with its options, indexes and documents,
    /// in canonical Extended JSON so that each value keeps its BSON type.
    pub async fn dump(&self, database: &str) -> Result<Vec<Value>, String> {
        let db = self.client.database(database);
        let mut collections = db.list_collections().await.map_err(driver_error)?;
        let mut specs = Vec::new();
        while collections.advance().await.map_err(driver_error)? {
            let spec = collections.deserialize_current().map_err(driver_error)?;
            let view = matches!(spec.collection_type, CollectionType::View);
            if !view && !spec.name.starts_with("system.") {
                specs.push(spec);
            }
        }
        let canonical = |document: Document| Bson::Document(document).into_canonical_extjson();
        let mut objects = Vec::new();
        let mut total = 0;
        for spec in specs {
            let options = match to_bson(&spec.options).map_err(driver_error)? {
                Bson::Document(options) => canonical(options),
                _ => Value::Object(Map::new()),
            };
            let list = db
                .run_command(doc! { "listIndexes": &spec.name })
                .await
                .map_err(driver_error)?;
            let indexes: Vec<Value> = list
                .get_document("cursor")
                .and_then(|cursor| cursor.get_array("firstBatch"))
                .into_iter()
                .flatten()
                .filter_map(Bson::as_document)
                .filter(|index| index.get_str("name") != Ok("_id_"))
                .map(|index| {
                    let mut index = index.clone();
                    index.remove("v");
                    index.remove("ns");
                    canonical(index)
                })
                .collect();
            let mut cursor = db
                .collection::<Document>(&spec.name)
                .find(doc! {})
                .await
                .map_err(driver_error)?;
            let mut documents = Vec::new();
            while cursor.advance().await.map_err(driver_error)? {
                total += 1;
                if total > MAX_DUMP_DOCS {
                    return Err(format!(
                        "more than {MAX_DUMP_DOCS} documents; use mongodump"
                    ));
                }
                let document = cursor.deserialize_current().map_err(driver_error)?;
                documents.push(canonical(document));
            }
            objects.push(serde_json::json!({
                "name": spec.name,
                "options": options,
                "indexes": indexes,
                "documents": documents,
            }));
        }
        Ok(objects)
    }

    /// Writes the collections of [`MongoSession::dump`] back. Returns how many
    /// documents went in and how many were already there.
    pub async fn restore(
        &self,
        database: &str,
        objects: &[Value],
        drop_first: bool,
    ) -> Result<(u64, u64), String> {
        let db = self.client.database(database);
        let document = |value: &Value| match Bson::try_from(value.clone()) {
            Ok(Bson::Document(document)) => Ok(document),
            _ => Err("The backup holds something that is not a document".to_string()),
        };
        let (mut inserted, mut skipped) = (0, 0);
        for object in objects {
            let name = object["name"].as_str().unwrap_or_default();
            if name.is_empty() || name.starts_with("system.") {
                return Err(format!("invalid collection name: {name}"));
            }
            // Everything from the file is read before anything is dropped, so a
            // damaged document cannot leave the collection gone and half-written.
            let options = create_command(name, document(&object["options"])?);
            let documents = object["documents"]
                .as_array()
                .into_iter()
                .flatten()
                .map(document)
                .collect::<Result<Vec<_>, _>>()?;
            let collection = db.collection::<Document>(name);
            if drop_first {
                collection.drop().await.map_err(driver_error)?;
            }
            let exists = db
                .list_collection_names()
                .await
                .map_err(driver_error)?
                .iter()
                .any(|existing| existing == name);
            if !exists {
                db.run_command(options).await.map_err(driver_error)?;
            }
            for batch in documents.chunks(500) {
                match collection.insert_many(batch).ordered(false).await {
                    Ok(result) => inserted += result.inserted_ids.len() as u64,
                    Err(error) => match error.kind.as_ref() {
                        ErrorKind::InsertMany(failed)
                            if failed
                                .write_errors
                                .iter()
                                .flatten()
                                .all(|e| e.code == 11000) =>
                        {
                            let duplicates =
                                failed.write_errors.as_ref().map_or(0, Vec::len) as u64;
                            skipped += duplicates;
                            inserted += batch.len() as u64 - duplicates;
                        }
                        _ => return Err(driver_error(error)),
                    },
                }
            }
            let indexes = object["indexes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(document)
                .collect::<Result<Vec<_>, _>>()?;
            if !indexes.is_empty() {
                db.run_command(doc! { "createIndexes": name, "indexes": indexes })
                    .await
                    .map_err(driver_error)?;
            }
        }
        Ok((inserted, skipped))
    }

    pub async fn run_query(&self, text: &str) -> Result<QueryOutput, String> {
        let statements = split_json_statements(text);
        if statements.is_empty() {
            return Ok(QueryOutput::default());
        }
        let mut last = QueryOutput::default();
        for statement in statements {
            last = self.run_statement(&statement).await?;
        }
        Ok(last)
    }

    /// Multi-document transactions are not available on standalone MongoDB
    /// servers and this connection has no `ClientSession`. Running commands in
    /// a loop would silently present non-atomic writes as a transaction, so we
    /// fail closed instead.
    pub(crate) fn mongo_transaction_unsupported() -> String {
        "MongoDB transactions require a replica set or sharded cluster with an explicit session; this connection cannot guarantee atomicity. Run commands individually instead.".to_string()
    }

    pub async fn transaction(&self, _statements: &[String]) -> Result<Vec<u64>, String> {
        Err(Self::mongo_transaction_unsupported())
    }

    async fn run_statement(&self, text: &str) -> Result<QueryOutput, String> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| format!("Invalid JSON command: {e}"))?;
        match value {
            Value::Object(map) => self.run_command_object(map, text).await,
            Value::Array(items) => {
                let mut last = QueryOutput::default();
                for item in items {
                    match item {
                        Value::Object(map) => {
                            last = self.run_command_object(map, "").await?;
                        }
                        _ => return Err("JSON command arrays may only contain objects".to_string()),
                    }
                }
                Ok(last)
            }
            _ => Err("Expected a JSON command object".to_string()),
        }
    }

    async fn run_command_object(
        &self,
        mut map: Map<String, Value>,
        raw_text: &str,
    ) -> Result<QueryOutput, String> {
        let database = map
            .remove("database")
            .and_then(|value| value.as_str().map(str::to_string))
            .or_else(|| {
                map.get("$db")
                    .and_then(|value| value.as_str().map(str::to_string))
            })
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| self.default_database.clone());
        map.remove("$db");

        let operation = map
            .remove("operation")
            .and_then(|value| value.as_str().map(str::to_string));
        if let Some(operation) = operation {
            let collection = map
                .remove("collection")
                .and_then(|value| value.as_str().map(str::to_string))
                .ok_or_else(|| "\"collection\" is required for convenience commands".to_string())?;
            let (command, label, admin) =
                build_convenience_command(&operation, &collection, &database, map)?;
            return self
                .run_raw_command(&database, command, &label, admin)
                .await;
        }

        let command_name = first_json_key(raw_text)
            .or_else(|| map.keys().next().cloned())
            .ok_or_else(|| "MongoDB command document is empty".to_string())?;
        let command_value = map
            .remove(&command_name)
            .ok_or_else(|| format!("MongoDB command \"{command_name}\" is empty"))?;
        let mut command = Document::new();
        command.insert(
            command_name.clone(),
            Bson::try_from(command_value).map_err(driver_error)?,
        );
        for (key, value) in map {
            command.insert(key, Bson::try_from(value).map_err(driver_error)?);
        }
        let admin = is_admin_command(&command_name);
        let label = command_name.to_ascii_uppercase();
        self.run_raw_command(&database, command, &label, admin)
            .await
    }

    async fn run_raw_command(
        &self,
        database: &str,
        command: Document,
        label: &str,
        admin: bool,
    ) -> Result<QueryOutput, String> {
        let db_name = if admin { "admin" } else { database };
        let db = self.client.database(db_name);
        let response = db.run_command(command).await.map_err(driver_error)?;
        if let Ok(cursor) = response.get_document("cursor") {
            let rows = collect_command_cursor(&db, cursor).await?;
            return Ok(documents_output(rows, label));
        }
        let json = bson_to_json(&Bson::Document(response));
        let row = match json {
            Value::Object(map) => map,
            other => {
                let mut map = Map::new();
                map.insert("value".to_string(), other);
                map
            }
        };
        let mut output = rows_output(vec![row], label);
        if output.rows.is_empty() {
            output.rows.push(Map::new());
        }
        Ok(output)
    }
}

fn first_json_key(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut index = chars.iter().position(|c| *c == '{')? + 1;
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    if chars.get(index) != Some(&'"') {
        return None;
    }
    let start = index;
    index += 1;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '"' => {
                let raw: String = chars[start..=index].iter().collect();
                return serde_json::from_str(&raw).ok();
            }
            _ => index += 1,
        }
    }
    None
}

fn mongo_uri(
    config: &ConnectionConfig,
    tls: &TlsSettings,
    bundle: Option<&std::path::Path>,
) -> Result<String, String> {
    let use_srv = config
        .option("srv")
        .map(|value| value.eq_ignore_ascii_case("true") || value == "1")
        .unwrap_or(false);
    let ssl_enabled = config.tls_policy() != crate::core::model::driver::TlsPolicy::Disabled;
    // Blocks TLS-downgrade options and percent-encodes all option values.
    let mut params = crate::core::engine::uri::sanitize_uri_options(config, ssl_enabled)?
        .into_iter()
        .filter(|(key, _)| !key.eq_ignore_ascii_case("srv"))
        .collect::<Vec<_>>();
    if tls.requests_tls()
        && !params
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("tls"))
    {
        params.push(("tls".to_string(), "true".to_string()));
    }
    if !tls.ca_cert_path.is_empty() {
        params.push((
            "tlsCAFile".to_string(),
            crate::core::engine::uri::uri_encode(&tls.ca_cert_path),
        ));
    }
    if let Some(path) = bundle {
        params.push((
            "tlsCertificateKeyFile".to_string(),
            crate::core::engine::uri::uri_encode(&path.to_string_lossy()),
        ));
    }
    let mut uri = String::from(if use_srv {
        "mongodb+srv://"
    } else {
        "mongodb://"
    });
    if !config.user.is_empty() {
        uri.push_str(&crate::core::engine::uri::uri_encode(&config.user));
        if !config.password.is_empty() {
            uri.push(':');
            uri.push_str(&crate::core::engine::uri::uri_encode(&config.password));
        }
        uri.push('@');
    }
    if use_srv {
        uri.push_str(&crate::core::engine::uri::uri_encode(config.host.trim()));
    } else {
        if config.host.contains(':') && !config.host.starts_with('[') {
            uri.push('[');
            uri.push_str(&crate::core::engine::uri::uri_encode(&config.host));
            uri.push(']');
        } else {
            uri.push_str(&crate::core::engine::uri::uri_encode(&config.host));
        }
        if config.port != 0 {
            uri.push(':');
            uri.push_str(&config.port.to_string());
        }
    }
    uri.push('/');
    uri.push_str(&crate::core::engine::uri::uri_encode(
        config.database.trim(),
    ));

    if !params.is_empty() {
        uri.push('?');
        let query = params
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        uri.push_str(&query);
    }
    Ok(uri)
}

fn is_admin_command(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "listdatabases"
            | "renamecollection"
            | "currentop"
            | "killop"
            | "setparameter"
            | "getparameter"
            | "shutdown"
            | "fsync"
            | "fsyncunlock"
            | "replsetgetstatus"
            | "serverstatus"
            | "top"
            | "hostinfo"
            | "connectionstatus"
    )
}

fn build_convenience_command(
    operation: &str,
    collection: &str,
    database: &str,
    mut map: Map<String, Value>,
) -> Result<(Document, String, bool), String> {
    let op = operation.to_ascii_lowercase();
    let label = op.to_ascii_uppercase();
    let filter = take_document(&mut map, "filter")?;
    let projection = take_document(&mut map, "projection")?;
    let sort = take_document(&mut map, "sort")?;
    let limit = map
        .remove("limit")
        .and_then(|value| value.as_i64())
        .unwrap_or(100)
        .clamp(1, 10000);
    let skip = map
        .remove("skip")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);

    match op.as_str() {
        "find" | "findone" => {
            let mut command = Document::new();
            command.insert("find", Bson::String(collection.to_string()));
            command.insert("filter", Bson::Document(filter));
            if !projection.is_empty() {
                command.insert("projection", Bson::Document(projection));
            }
            if !sort.is_empty() {
                command.insert("sort", Bson::Document(sort));
            }
            if skip > 0 {
                command.insert("skip", Bson::Int64(skip as i64));
            }
            command.insert(
                "limit",
                Bson::Int64(if op == "findone" { 1 } else { limit }),
            );
            Ok((command, label, false))
        }
        "aggregate" => {
            let pipeline = take_document_array(&mut map, "pipeline")?;
            let mut command = doc! {
                "aggregate": collection,
                "pipeline": pipeline,
                "cursor": Bson::Document(Document::new()),
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "count" => {
            let mut command = doc! {
                "count": collection,
                "query": Bson::Document(filter),
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "distinct" => {
            let field = take_string(&mut map, "field")?
                .ok_or_else(|| "\"field\" is required for distinct".to_string())?;
            let mut command = doc! {
                "distinct": collection,
                "key": field,
                "query": Bson::Document(filter),
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "insertone" | "insertmany" => {
            let documents = if op == "insertmany" {
                take_document_array(&mut map, "documents")?
            } else {
                let document = take_document(&mut map, "document")?;
                if document.is_empty() {
                    return Err("\"document\" is required for insertOne".to_string());
                }
                vec![document]
            };
            if documents.is_empty() {
                return Err("No documents to insert".to_string());
            }
            let mut command = doc! {
                "insert": collection,
                "documents": documents,
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "updateone" | "updatemany" | "replaceone" => {
            let update = take_document(&mut map, "update")?;
            if update.is_empty() {
                return Err("\"update\" is required".to_string());
            }
            let upsert = map
                .remove("upsert")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let multi = op == "updatemany";
            let mut statement = Document::new();
            statement.insert("q", Bson::Document(filter));
            statement.insert("u", Bson::Document(update));
            statement.insert("multi", Bson::Boolean(multi));
            statement.insert("upsert", Bson::Boolean(upsert));
            let mut command = doc! {
                "update": collection,
                "updates": [Bson::Document(statement)],
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "deleteone" | "deletemany" => {
            let multi = op == "deletemany";
            let mut statement = Document::new();
            statement.insert("q", Bson::Document(filter));
            statement.insert("limit", Bson::Int32(if multi { 0 } else { 1 }));
            let mut command = doc! {
                "delete": collection,
                "deletes": [Bson::Document(statement)],
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "drop" => {
            let mut command = doc! { "drop": collection };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "rename" => {
            let new_name = take_string(&mut map, "newName")?
                .or_else(|| take_string(&mut map, "to").ok().flatten())
                .ok_or_else(|| "\"newName\" is required for rename".to_string())?;
            let from = format!("{database}.{collection}");
            let to = format!("{database}.{new_name}");
            let mut command = doc! {
                "renameCollection": from,
                "to": to,
                "dropTarget": false,
            };
            let _ = &mut command;
            Ok((command, label, true))
        }
        "listindexes" => {
            let mut command = doc! { "listIndexes": collection };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "createindex" => {
            let keys = take_document(&mut map, "keys")?;
            if keys.is_empty() {
                return Err("\"keys\" is required for createIndex".to_string());
            }
            let mut spec = Document::new();
            spec.insert("key", Bson::Document(keys));
            if let Some(name) = take_string(&mut map, "name")? {
                spec.insert("name", Bson::String(name));
            }
            if let Some(unique) = map.remove("unique").and_then(|value| value.as_bool()) {
                spec.insert("unique", Bson::Boolean(unique));
            }
            if let Some(sparse) = map.remove("sparse").and_then(|value| value.as_bool()) {
                spec.insert("sparse", Bson::Boolean(sparse));
            }
            let mut command = doc! {
                "createIndexes": collection,
                "indexes": [Bson::Document(spec)],
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        "dropindexes" | "dropindex" => {
            let index = take_string(&mut map, "index")?.unwrap_or_else(|| "*".to_string());
            let mut command = doc! {
                "dropIndexes": collection,
                "index": index,
            };
            let _ = &mut command;
            Ok((command, label, false))
        }
        _ => Err(format!(
            "Unsupported MongoDB operation \"{operation}\". Supported operations: find, findOne, aggregate, count, distinct, insertOne, insertMany, updateOne, updateMany, replaceOne, deleteOne, deleteMany, drop, rename, listIndexes, createIndex, dropIndexes."
        )),
    }
}

fn take_document(map: &mut Map<String, Value>, key: &str) -> Result<Document, String> {
    match map.remove(key) {
        None | Some(Value::Null) => Ok(Document::new()),
        Some(Value::Object(object)) => {
            Document::try_from(object).map_err(|e| format!("Invalid \"{key}\": {e}"))
        }
        Some(_) => Err(format!("\"{key}\" must be an object")),
    }
}

fn take_document_array(map: &mut Map<String, Value>, key: &str) -> Result<Vec<Document>, String> {
    match map.remove(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                Value::Object(object) => {
                    Document::try_from(object).map_err(|e| format!("Invalid \"{key}\": {e}"))
                }
                _ => Err(format!("\"{key}\" must contain objects")),
            })
            .collect(),
        Some(_) => Err(format!("\"{key}\" must be an array")),
    }
}

fn take_string(map: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match map.remove(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(format!("\"{key}\" must be a string")),
    }
}

fn parse_filter(where_clause: Option<&str>) -> Result<Document, String> {
    let text = where_clause.map(str::trim).unwrap_or_default();
    if text.is_empty() {
        return Ok(Document::new());
    }
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("Invalid MongoDB filter: {e}"))?;
    match value {
        Value::Object(object) => {
            Document::try_from(object).map_err(|e| format!("Invalid MongoDB filter: {e}"))
        }
        _ => Err("MongoDB filters must be JSON objects".to_string()),
    }
}

async fn collect_documents(
    cursor: &mut mongodb::Cursor<Document>,
    cap: usize,
) -> Result<Vec<Document>, String> {
    let mut rows = Vec::new();
    while cursor.advance().await.map_err(driver_error)? {
        rows.push(cursor.deserialize_current().map_err(driver_error)?);
        if rows.len() >= cap {
            break;
        }
    }
    Ok(rows)
}

async fn collect_command_cursor(db: &Database, cursor: &Document) -> Result<Vec<Document>, String> {
    let mut rows: Vec<Document> = Vec::new();
    let mut cursor_id = cursor.get_i64("id").unwrap_or(0);
    let collection = cursor
        .get_str("ns")
        .ok()
        .and_then(|ns| ns.split_once('.').map(|(_, name)| name.to_string()));
    for key in ["firstBatch", "nextBatch"] {
        if let Ok(batch) = cursor.get_array(key) {
            for item in batch {
                if let Some(document) = item.as_document() {
                    rows.push(document.clone());
                    if rows.len() >= MAX_CURSOR_DOCS {
                        break;
                    }
                }
            }
        }
    }
    while cursor_id != 0 && rows.len() < MAX_CURSOR_DOCS {
        let Some(collection) = collection.as_deref() else {
            break;
        };
        let response = db
            .run_command(doc! { "getMore": cursor_id, "collection": collection })
            .await
            .map_err(driver_error)?;
        let next = response
            .get_document("cursor")
            .map_err(|_| "MongoDB getMore returned no cursor".to_string())?;
        cursor_id = next.get_i64("id").unwrap_or(0);
        if let Ok(batch) = next.get_array("nextBatch") {
            for item in batch {
                if let Some(document) = item.as_document() {
                    rows.push(document.clone());
                    if rows.len() >= MAX_CURSOR_DOCS {
                        break;
                    }
                }
            }
        }
    }
    if cursor_id != 0
        && let Some(collection) = collection.as_deref()
    {
        let _ = db
            .run_command(doc! { "killCursors": collection, "cursors": [cursor_id] })
            .await;
    }
    Ok(rows)
}

fn documents_output(documents: Vec<Document>, command: &str) -> QueryOutput {
    let rows = documents
        .into_iter()
        .map(|document| match bson_to_json(&Bson::Document(document)) {
            Value::Object(map) => map,
            _ => Map::new(),
        })
        .collect::<Vec<_>>();
    rows_output(rows, command)
}

fn rows_output(rows: Vec<Map<String, Value>>, command: &str) -> QueryOutput {
    let mut names: Vec<String> = Vec::new();
    for row in &rows {
        for key in row.keys() {
            if !names.contains(key) {
                names.push(key.clone());
            }
        }
    }
    QueryOutput {
        fields: names
            .into_iter()
            .map(|name| Field {
                name,
                data_type_id: 0,
            })
            .collect(),
        rows,
        affected: 0,
        command: command.to_string(),
    }
}

pub fn bson_to_json(value: &Bson) -> Value {
    match value {
        Bson::Double(value) => Number::from_f64(*value)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Bson::String(value) => Value::String(value.clone()),
        Bson::Array(items) => Value::Array(items.iter().map(bson_to_json).collect()),
        Bson::Document(document) => Value::Object(
            document
                .iter()
                .map(|(key, value)| (key.clone(), bson_to_json(value)))
                .collect(),
        ),
        Bson::Boolean(value) => Value::Bool(*value),
        Bson::Null => Value::Null,
        Bson::RegularExpression(regex) => {
            Value::String(format!("/{}/{}", regex.pattern, regex.options))
        }
        Bson::JavaScriptCode(code) => Value::String(code.clone()),
        Bson::JavaScriptCodeWithScope(code) => Value::String(code.code.clone()),
        Bson::Int32(value) => Value::from(*value),
        Bson::Int64(value) => {
            if value.unsigned_abs() <= 9_007_199_254_740_991 {
                Value::from(*value)
            } else {
                Value::String(value.to_string())
            }
        }
        Bson::Timestamp(timestamp) => {
            serde_json::json!({ "time": timestamp.time, "increment": timestamp.increment })
        }
        Bson::Binary(binary) => {
            let hex = binary
                .bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            Value::String(hex)
        }
        Bson::ObjectId(id) => Value::String(id.to_hex()),
        Bson::DateTime(date) => Value::String(
            date.try_to_rfc3339_string()
                .unwrap_or_else(|_| date.to_string()),
        ),
        Bson::Symbol(symbol) => Value::String(symbol.clone()),
        Bson::Decimal128(decimal) => Value::String(decimal.to_string()),
        Bson::Undefined => Value::Null,
        Bson::MaxKey => Value::String("MaxKey".to_string()),
        Bson::MinKey => Value::String("MinKey".to_string()),
        Bson::DbPointer(pointer) => serde_json::to_value(pointer).unwrap_or(Value::Null),
    }
}

fn bson_type_name(value: &Bson) -> &'static str {
    match value {
        Bson::Double(_) => "double",
        Bson::String(_) => "string",
        Bson::Array(_) => "array",
        Bson::Document(_) => "object",
        Bson::Boolean(_) => "bool",
        Bson::Null => "null",
        Bson::RegularExpression(_) => "regex",
        Bson::JavaScriptCode(_) | Bson::JavaScriptCodeWithScope(_) => "javascript",
        Bson::Int32(_) => "int",
        Bson::Int64(_) => "long",
        Bson::Timestamp(_) => "timestamp",
        Bson::Binary(_) => "binData",
        Bson::ObjectId(_) => "objectId",
        Bson::DateTime(_) => "date",
        Bson::Symbol(_) => "symbol",
        Bson::Decimal128(_) => "decimal",
        Bson::Undefined => "undefined",
        Bson::MaxKey => "maxKey",
        Bson::MinKey => "minKey",
        Bson::DbPointer(_) => "dbPointer",
    }
}

pub fn split_json_statements(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        match ch {
            '"' => quote = Some('"'),
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ';' if depth == 0 => {
                let statement: String = chars[start..index].iter().collect();
                if !statement.trim().is_empty() {
                    out.push(statement.trim().to_string());
                }
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    let tail: String = chars[start..].iter().collect();
    if !tail.trim().is_empty() {
        out.push(tail.trim().to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::oid::ObjectId;

    #[test]
    fn a_backup_cannot_say_what_is_created() {
        let options = doc! { "capped": true, "create": "other", "$db": "admin", "size": 10 };
        let command = create_command("orders", options);
        assert_eq!(
            command,
            doc! { "create": "orders", "capped": true, "size": 10 }
        );
    }

    #[test]
    fn the_certificate_file_is_private_and_does_not_stay() {
        let dir = std::env::temp_dir().join(format!("flashdb-mtls-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
        std::fs::write(&cert, "CERT").unwrap();
        std::fs::write(&key, "KEY").unwrap();
        let tls = TlsSettings {
            mode: "require".to_string(),
            ca_cert_path: String::new(),
            client_cert_path: cert.display().to_string(),
            client_key_path: key.display().to_string(),
        };
        let bundle = mtls_bundle(&tls).unwrap().unwrap();
        let path = bundle.0.clone();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "CERT\nKEY");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        drop(bundle);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn splits_json_commands_on_top_level_semicolons() {
        let input = r#"{"find":"a","filter":{"name":"x;y"}}; {"count":"a"}"#;
        let parts = split_json_statements(input);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].contains("x;y"));
        assert_eq!(first_json_key(&parts[1]).as_deref(), Some("count"));
        assert_eq!(split_json_statements("  "), Vec::<String>::new());
    }

    #[test]
    fn convenience_find_document() {
        let map = serde_json::json!({
            "filter": {"active": true},
            "projection": {"name": 1},
            "sort": {"name": -1},
            "limit": 5,
        });
        let map = map.as_object().unwrap().clone();
        let (command, label, admin) =
            build_convenience_command("find", "users", "app", map).unwrap();
        assert_eq!(label, "FIND");
        assert!(!admin);
        assert_eq!(command.get_str("find").unwrap(), "users");
        assert_eq!(command.get_i64("limit").unwrap(), 5);
        assert!(command.get_document("sort").unwrap().contains_key("name"));
    }

    #[test]
    fn convenience_rename_requires_admin() {
        let map = serde_json::json!({"newName": "users_v2"});
        let (command, _, admin) =
            build_convenience_command("rename", "users", "app", map.as_object().unwrap().clone())
                .unwrap();
        assert!(admin);
        assert_eq!(command.get_str("renameCollection").unwrap(), "app.users");
        assert_eq!(command.get_str("to").unwrap(), "app.users_v2");
    }

    #[test]
    fn convenience_updates_and_deletes_build_valid_commands() {
        let update = serde_json::json!({
            "filter": {"_id": "1"},
            "update": {"$set": {"name": "new"}},
            "upsert": true,
        });
        let (command, label, _) = build_convenience_command(
            "updateOne",
            "users",
            "app",
            update.as_object().unwrap().clone(),
        )
        .unwrap();
        assert_eq!(label, "UPDATEONE");
        let updates = command.get_array("updates").unwrap();
        assert_eq!(updates.len(), 1);
        let entry = updates[0].as_document().unwrap();
        assert!(entry.get_bool("upsert").unwrap());
        assert!(!entry.get_bool("multi").unwrap());

        let delete = serde_json::json!({"filter": {}});
        let (command, _, _) = build_convenience_command(
            "deleteMany",
            "users",
            "app",
            delete.as_object().unwrap().clone(),
        )
        .unwrap();
        let deletes = command.get_array("deletes").unwrap();
        let entry = deletes[0].as_document().unwrap();
        assert_eq!(entry.get_i32("limit").unwrap(), 0);
    }

    #[test]
    fn bson_values_convert_readably() {
        let id = ObjectId::parse_str("65f0c2d6a7c1f4e5b6d7c8a9").unwrap();
        assert_eq!(
            bson_to_json(&Bson::ObjectId(id)),
            serde_json::json!("65f0c2d6a7c1f4e5b6d7c8a9")
        );
        assert_eq!(
            bson_to_json(&Bson::Document(doc! {"name": "x", "n": 2})),
            serde_json::json!({"name": "x", "n": 2})
        );
        assert_eq!(
            bson_to_json(&Bson::Int64(9_007_199_254_740_993)),
            serde_json::json!("9007199254740993")
        );
        assert_eq!(bson_type_name(&Bson::Null), "null");
        assert_eq!(bson_type_name(&Bson::ObjectId(id)), "objectId");
    }

    #[test]
    fn filters_parse_as_json_documents() {
        assert!(parse_filter(None).unwrap().is_empty());
        assert!(parse_filter(Some("  ")).unwrap().is_empty());
        let parsed = parse_filter(Some(r#"{"active":true}"#)).unwrap();
        assert!(parsed.get_bool("active").unwrap());
        assert!(parse_filter(Some("[1,2]")).is_err());
    }

    #[test]
    fn mongo_uris_include_credentials_and_tls() {
        let config = ConnectionConfig {
            driver: crate::core::model::driver::Driver::MongoDb,
            host: "db.local".to_string(),
            port: 27017,
            database: "app".to_string(),
            user: "user".to_string(),
            password: "p@ss".to_string(),
            ssl: Some(crate::core::model::driver::SslSetting::Bool(true)),
            ..Default::default()
        };
        let uri = mongo_uri(&config, &TlsSettings::from_config(&config), None).unwrap();
        assert!(uri.starts_with("mongodb://user:p%40ss@db.local:27017/app?"));
        assert!(uri.contains("tls=true"));
    }

    #[test]
    fn mongo_uri_blocks_tls_downgrade_and_encodes_host() {
        let mut config = ConnectionConfig {
            driver: crate::core::model::driver::Driver::MongoDb,
            host: "db.local?tls=false".to_string(),
            port: 27017,
            ssl: Some(crate::core::model::driver::SslSetting::Bool(true)),
            ..Default::default()
        };
        let uri = mongo_uri(&config, &TlsSettings::from_config(&config), None).unwrap();
        assert!(uri.contains("db.local%3Ftls%3Dfalse"));
        assert!(uri.contains("tls=true"));

        config.options.insert(
            "tlsAllowInvalidCertificates".to_string(),
            "true".to_string(),
        );
        assert!(mongo_uri(&config, &TlsSettings::from_config(&config), None).is_err());
    }

    #[test]
    fn mongo_transaction_fails_closed_without_session() {
        let error = MongoSession::mongo_transaction_unsupported();
        assert!(error.contains("transactions require a replica set"));
        assert!(error.contains("cannot guarantee atomicity"));
    }
}
