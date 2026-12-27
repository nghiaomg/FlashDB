//! Compass-style analysis for MongoDB. Port of `mongoCompass.ts` and the
//! aggregation builder of `nosqlBuilders.ts`. Documents are relaxed Extended
//! JSON, so `{"$oid": …}` and `{"$date": …}` keep their types.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const SAMPLE_SIZE: u32 = 500;

/// Pipeline stages with the body a new one starts from. Stages that write
/// (`$out`, `$merge`) are left out.
pub const STAGES: [(&str, &str); 9] = [
    ("$match", "{}"),
    ("$project", "{ \"_id\": 1 }"),
    ("$group", "{ \"_id\": null, \"count\": { \"$sum\": 1 } }"),
    ("$sort", "{ \"_id\": 1 }"),
    ("$limit", "10"),
    ("$skip", "0"),
    ("$unwind", "\"$field\""),
    (
        "$lookup",
        "{ \"from\": \"\", \"localField\": \"\", \"foreignField\": \"_id\", \"as\": \"joined\" }",
    ),
    ("$count", "\"count\""),
];

/// The pipeline of the stages in order; the error names the first bad one.
pub fn build_pipeline(stages: &[(&str, String)]) -> Result<Value, (usize, String)> {
    let mut pipeline = Vec::new();
    for (index, (operator, body)) in stages.iter().enumerate() {
        let body: Value = serde_json::from_str(body).map_err(|error| (index, error.to_string()))?;
        let mut stage = Map::new();
        stage.insert(operator.to_string(), body);
        pipeline.push(Value::Object(stage));
    }
    Ok(Value::Array(pipeline))
}

/// A JSON object typed by the user; blank text is the empty one.
pub fn parse_object(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if value.is_object() {
        Ok(value)
    } else {
        Err("expected a JSON object".to_string())
    }
}

pub fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "double",
        Value::Number(_) => "int",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(map) => match map.keys().next().map(String::as_str) {
            Some("$oid") => "objectId",
            Some("$date") => "date",
            Some("$numberDecimal") => "decimal",
            Some("$numberLong") => "long",
            Some("$binary" | "$uuid") => "binary",
            _ => "object",
        },
    }
}

pub struct IndexOptions {
    pub unique: bool,
    pub sparse: bool,
    /// Documents expire this long after the date in the indexed field.
    pub ttl_seconds: Option<u64>,
}

/// One entry of `createIndexes`, named the way the server would name it.
pub fn index_spec(keys: &Value, options: &IndexOptions) -> Value {
    let name = keys
        .as_object()
        .into_iter()
        .flatten()
        .map(|(field, order)| {
            let order = order
                .as_str()
                .map_or_else(|| order.to_string(), String::from);
            format!("{field}_{order}")
        })
        .collect::<Vec<_>>()
        .join("_");
    let mut spec = serde_json::json!({ "key": keys, "name": name });
    if options.unique {
        spec["unique"] = true.into();
    }
    if options.sparse {
        spec["sparse"] = true.into();
    }
    if let Some(seconds) = options.ttl_seconds {
        spec["expireAfterSeconds"] = seconds.into();
    }
    spec
}

/// The options of an index from `listIndexes`, for display.
pub fn index_flags(index: &Value) -> Vec<String> {
    let mut flags: Vec<String> = ["unique", "sparse"]
        .iter()
        .filter(|flag| index[**flag].as_bool() == Some(true))
        .map(|flag| flag.to_string())
        .collect();
    if let Some(seconds) = index["expireAfterSeconds"].as_u64() {
        flags.push(format!("TTL {seconds}s"));
    }
    flags
}

#[derive(Debug, PartialEq)]
pub struct Field {
    /// Dotted path; embedded documents are followed.
    pub path: String,
    pub count: usize,
    pub percent: u32,
    pub types: BTreeMap<&'static str, usize>,
    /// The first few different values, as text; none for objects and arrays.
    pub samples: Vec<String>,
}

const SAMPLES: usize = 3;

/// A scalar as shown in the schema, without its Extended JSON wrapper.
fn sample(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Array(_) => None,
        Value::String(text) => Some(text.clone()),
        Value::Object(map) => match type_name(value) {
            "object" | "binary" => None,
            _ => map.values().next().and_then(sample),
        },
        other => Some(other.to_string()),
    }
}

fn walk(document: &Map<String, Value>, prefix: &str, out: &mut BTreeMap<String, Field>) {
    for (key, value) in document {
        let path = format!("{prefix}{key}");
        let name = type_name(value);
        let field = out.entry(path.clone()).or_insert_with(|| Field {
            path: path.clone(),
            count: 0,
            percent: 0,
            types: BTreeMap::new(),
            samples: Vec::new(),
        });
        field.count += 1;
        *field.types.entry(name).or_default() += 1;
        if field.samples.len() < SAMPLES
            && let Some(text) = sample(value)
            && !field.samples.contains(&text)
        {
            field.samples.push(text);
        }
        if let (Value::Object(inner), "object") = (value, name) {
            walk(inner, &format!("{path}."), out);
        }
    }
}

/// How often each field is present, and as which types.
pub fn analyze_schema(documents: &[Value]) -> Vec<Field> {
    let mut fields = BTreeMap::new();
    for document in documents.iter().filter_map(Value::as_object) {
        walk(document, "", &mut fields);
    }
    fields
        .into_values()
        .map(|mut field| {
            field.percent = ((field.count * 100) / documents.len().max(1)) as u32;
            field
        })
        .collect()
}

#[derive(Debug, Default, PartialEq)]
pub struct Explain {
    /// Outermost first, each with its depth in the tree.
    pub stages: Vec<Stage>,
    pub returned: u64,
    pub keys_examined: u64,
    pub docs_examined: u64,
    pub millis: u64,
    pub collection_scan: bool,
}

#[derive(Debug, PartialEq)]
pub struct Stage {
    pub depth: usize,
    pub name: String,
    pub returned: u64,
    pub index: Option<String>,
}

fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value["$numberLong"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

fn stages(node: &Value, depth: usize, out: &mut Explain) {
    let Some(name) = node["stage"].as_str() else {
        return;
    };
    out.collection_scan |= name.eq_ignore_ascii_case("COLLSCAN");
    out.stages.push(Stage {
        depth,
        name: name.to_string(),
        returned: number(&node["nReturned"]),
        index: node["indexName"].as_str().map(str::to_string),
    });
    stages(&node["inputStage"], depth + 1, out);
    for child in node["inputStages"].as_array().into_iter().flatten() {
        stages(child, depth + 1, out);
    }
}

/// Reads an `explain` reply taken with `executionStats`.
pub fn analyze_explain(reply: &Value) -> Explain {
    let stats = &reply["executionStats"];
    let mut explain = Explain {
        returned: number(&stats["nReturned"]),
        keys_examined: number(&stats["totalKeysExamined"]),
        docs_examined: number(&stats["totalDocsExamined"]),
        millis: number(&stats["executionTimeMillis"]),
        ..Explain::default()
    };
    stages(&stats["executionStages"], 0, &mut explain);
    explain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_follows_embedded_documents_and_keeps_bson_types() {
        let documents = [
            json!({ "_id": { "$oid": "a" }, "who": { "age": 3 }, "at": { "$date": "x" } }),
            json!({ "_id": { "$oid": "b" }, "who": { "age": "3" } }),
        ];
        let fields = analyze_schema(&documents);
        let paths: Vec<&str> = fields.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["_id", "at", "who", "who.age"]);
        assert_eq!(fields[1].percent, 50);
        assert_eq!(fields[3].types.len(), 2);
        assert_eq!(fields[0].types["objectId"], 2);
        assert_eq!(fields[0].samples, ["a", "b"]);
        assert!(fields[2].samples.is_empty());
    }

    #[test]
    fn explain_reads_the_stage_tree() {
        let reply = json!({ "executionStats": {
            "nReturned": 2, "totalDocsExamined": 40, "executionTimeMillis": 1,
            "executionStages": { "stage": "SORT", "nReturned": 2,
                "inputStage": { "stage": "COLLSCAN", "nReturned": 2 } } } });
        let explain = analyze_explain(&reply);
        assert!(explain.collection_scan);
        assert_eq!(explain.docs_examined, 40);
        assert_eq!(explain.stages[1].depth, 1);
    }

    #[test]
    fn pipeline_reports_the_bad_stage() {
        let good = build_pipeline(&[("$limit", "5".to_string())]).unwrap();
        assert_eq!(good, json!([{ "$limit": 5 }]));
        let bad = build_pipeline(&[("$limit", "5".to_string()), ("$match", "{".to_string())]);
        assert_eq!(bad.unwrap_err().0, 1);
        assert!(parse_object("[1]").is_err());
        assert_eq!(parse_object(" ").unwrap(), json!({}));
    }

    #[test]
    fn index_spec_names_keys_and_keeps_options() {
        let options = IndexOptions {
            unique: false,
            sparse: true,
            ttl_seconds: Some(60),
        };
        let spec = index_spec(&serde_json::json!({ "at": 1, "$**": "text" }), &options);
        assert_eq!(spec["name"], "at_1_$**_text");
        assert_eq!(index_flags(&spec), ["sparse", "TTL 60s"]);
    }
}
