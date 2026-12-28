//! `EXPLAIN`, with every engine's answer in one shape.

use super::mysql::one_mysql_statement;
use super::{Conn, ConnKind, driver_error};
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use serde_json::{Map, Value, json};

pub const EXPLAIN_ONE: &str = "EXPLAIN takes one statement at a time";

fn first_value(out: &QueryOutput) -> Value {
    out.rows
        .first()
        .and_then(|row| row.values().next())
        .cloned()
        .unwrap_or(Value::Null)
}

fn json_candidate(row: &Map<String, Value>) -> Option<Value> {
    row.values().find_map(|value| match value {
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(|parsed| parsed.is_object() || parsed.is_array()),
        other if other.is_object() || other.is_array() => Some(other.clone()),
        _ => None,
    })
}

pub fn title_case_operator(name: &str) -> String {
    name.split(|c| c == '_' || c == ' ')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let lower = word.to_ascii_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn duckdb_node_type(name: &str) -> String {
    if name.eq_ignore_ascii_case("EXPLAIN") {
        "Query Plan".to_string()
    } else {
        title_case_operator(name)
    }
}

fn json_number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn duckdb_plan_node(node: &Value) -> Value {
    let name = node
        .get("name")
        .or_else(|| node.get("operator"))
        .or_else(|| node.get("operator_type"))
        .and_then(|value| value.as_str())
        .unwrap_or("Operator");
    let extra = node.get("extra_info").cloned();
    let plan_rows = json_number(node.get("operator_cardinality"))
        .or_else(|| json_number(node.get("estimated_cardinality")))
        .or_else(|| {
            extra
                .as_ref()
                .and_then(|info| info.get("Estimated Cardinality"))
                .and_then(|value| json_number(Some(value)))
        })
        .unwrap_or(0.0);
    let total_cost = json_number(node.get("operator_cost"))
        .or_else(|| {
            extra
                .as_ref()
                .and_then(|info| info.get("Operator Cost").or_else(|| info.get("Total Cost")))
                .and_then(|value| json_number(Some(value)))
        })
        .unwrap_or(0.0);
    let relation = node
        .get("table_name")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .or_else(|| {
            extra
                .as_ref()
                .and_then(|info| info.get("Table"))
                .and_then(|value| value.as_str())
                .map(|table| table.rsplit('.').next().unwrap_or(table).to_string())
        });
    let children = node
        .get("children")
        .and_then(|value| value.as_array())
        .map(|items| items.iter().map(duckdb_plan_node).collect::<Vec<_>>())
        .unwrap_or_default();

    let mut map = Map::new();
    map.insert("Node Type".to_string(), json!(duckdb_node_type(name)));
    map.insert("Total Cost".to_string(), json!(total_cost));
    map.insert("Plan Rows".to_string(), json!(plan_rows as i64));
    map.insert("Plan Width".to_string(), json!(0));
    if let Some(relation) = relation {
        map.insert("Relation Name".to_string(), json!(relation));
    }
    if let Some(extra) = extra {
        if extra.is_object() {
            map.insert("Extra Info".to_string(), extra);
        }
    }
    if !children.is_empty() {
        map.insert("Plans".to_string(), Value::Array(children));
    }
    Value::Object(map)
}

pub fn normalize_duckdb_plan(raw: &Value) -> Value {
    let root = match raw {
        Value::Array(items) => items.first().unwrap_or(raw),
        other => other,
    };
    json!([{ "Plan": duckdb_plan_node(root) }])
}

fn mysql_cost(value: &Value) -> Option<f64> {
    if let Some(cost_info) = value.get("cost_info") {
        for key in ["query_cost", "prefix_cost", "read_cost", "eval_cost"] {
            if let Some(cost) = json_number(cost_info.get(key)) {
                return Some(cost);
            }
        }
    }
    json_number(value.get("cost"))
}

fn mysql_table_node(table: &Value) -> Value {
    let access = table
        .get("access_type")
        .and_then(|value| value.as_str())
        .unwrap_or("ALL");
    let node_type = if access.eq_ignore_ascii_case("ALL") || access.eq_ignore_ascii_case("fulltext")
    {
        "Seq Scan"
    } else {
        "Index Scan"
    };
    let rows = json_number(table.get("rows_examined_per_scan"))
        .or_else(|| json_number(table.get("rows_produced_per_join")))
        .unwrap_or(0.0);
    let mut map = Map::new();
    map.insert("Node Type".to_string(), json!(node_type));
    map.insert(
        "Total Cost".to_string(),
        json!(mysql_cost(table).unwrap_or(0.0)),
    );
    map.insert("Plan Rows".to_string(), json!(rows as i64));
    map.insert("Plan Width".to_string(), json!(0));
    if let Some(relation) = table.get("table_name").and_then(|value| value.as_str()) {
        map.insert("Relation Name".to_string(), json!(relation));
    }
    map.insert("Access Type".to_string(), json!(access));
    if let Some(subquery) = table.get("materialized_from_subquery") {
        map.insert(
            "Plans".to_string(),
            Value::Array(vec![mysql_query_block_node(subquery)]),
        );
    }
    Value::Object(map)
}

fn mysql_query_block_node(block: &Value) -> Value {
    let body = block.get("query_block").unwrap_or(block);
    let mut children = Vec::new();
    if let Some(table) = body.get("table") {
        children.push(mysql_table_node(table));
    }
    if let Some(loops) = body.get("nested_loop").and_then(|value| value.as_array()) {
        for item in loops {
            if let Some(table) = item.get("table") {
                children.push(mysql_table_node(table));
            }
        }
    }
    for (key, label) in [
        ("ordering_operation", "Sort"),
        ("grouping_operation", "Aggregate"),
        ("duplicates_removal", "Unique"),
    ] {
        if let Some(inner) = body.get(key) {
            let mut inner_children = Vec::new();
            if let Some(table) = inner.get("table") {
                inner_children.push(mysql_table_node(table));
            }
            if let Some(loops) = inner.get("nested_loop").and_then(|value| value.as_array()) {
                for item in loops {
                    if let Some(table) = item.get("table") {
                        inner_children.push(mysql_table_node(table));
                    }
                }
            }
            if let Some(inner_block) = inner.get("query_block") {
                inner_children.push(mysql_query_block_node(inner_block));
            }
            let mut node = Map::new();
            node.insert("Node Type".to_string(), json!(label));
            node.insert(
                "Total Cost".to_string(),
                json!(mysql_cost(inner).unwrap_or(0.0)),
            );
            node.insert("Plan Rows".to_string(), json!(0));
            node.insert("Plan Width".to_string(), json!(0));
            if !inner_children.is_empty() {
                node.insert("Plans".to_string(), Value::Array(inner_children));
            }
            children.push(Value::Object(node));
        }
    }
    if let Some(union) = body.get("union_result") {
        if let Some(specs) = union
            .get("query_specifications")
            .and_then(|value| value.as_array())
        {
            for spec in specs {
                if spec.get("query_block").is_some() {
                    children.push(mysql_query_block_node(spec));
                }
            }
        }
    }
    if let Some(subqueries) = body
        .get("attached_subqueries")
        .and_then(|value| value.as_array())
    {
        for subquery in subqueries {
            if subquery.get("query_block").is_some() {
                children.push(mysql_query_block_node(subquery));
            }
        }
    }

    let mut node = Map::new();
    node.insert("Node Type".to_string(), json!("Query Block"));
    node.insert(
        "Total Cost".to_string(),
        json!(mysql_cost(body).unwrap_or(0.0)),
    );
    node.insert("Plan Rows".to_string(), json!(0));
    node.insert("Plan Width".to_string(), json!(0));
    if !children.is_empty() {
        node.insert("Plans".to_string(), Value::Array(children));
    }
    Value::Object(node)
}

pub fn normalize_mysql_plan(raw: &Value) -> Value {
    json!([{ "Plan": mysql_query_block_node(raw) }])
}

pub fn text_plan_node(text: &str) -> Value {
    json!([{
        "Plan": {
            "Node Type": "Query Plan",
            "Total Cost": 0.0,
            "Plan Rows": 0,
            "Plan Width": 0,
            "Output": [text]
        }
    }])
}

impl Conn {
    pub async fn explain(&self, sql: &str) -> Result<Value, String> {
        // `EXPLAIN` covers the first statement only: the rest would run for real.
        let driver = self.driver();
        if driver.is_sql() {
            let statements = crate::core::sql::split::split_sql_statements(driver, sql);
            let [statement] = statements.as_slice() else {
                return Err(EXPLAIN_ONE.to_string());
            };
            if let ConnKind::MySql(client) = &self.inner {
                one_mysql_statement(&mut *client.lock().await, statement).await?;
            }
        }
        match self.driver() {
            Driver::MongoDb => Err("EXPLAIN is not available for MongoDB".to_string()),
            Driver::Redis => Err("EXPLAIN is not available for Redis".to_string()),
            Driver::ClickHouse => {
                Err("EXPLAIN is not available for ClickHouse in FlashDB yet".to_string())
            }
            Driver::Postgres => {
                let out = self
                    .run_query(&format!("EXPLAIN (FORMAT JSON) {sql}"))
                    .await?;
                let raw = first_value(&out);
                match raw {
                    Value::String(text) => serde_json::from_str(&text).map_err(driver_error),
                    other => Ok(other),
                }
            }
            Driver::MySql => {
                if let Ok(out) = self.run_query(&format!("EXPLAIN FORMAT=JSON {sql}")).await {
                    if let Some(parsed) = out.rows.first().and_then(json_candidate) {
                        return Ok(normalize_mysql_plan(&parsed));
                    }
                }
                self.plain_explain(sql).await
            }
            Driver::Sqlite => {
                // SQLite's own plan is a list of steps, one per row.
                let out = self.run_query(&format!("EXPLAIN QUERY PLAN {sql}")).await?;
                let lines: Vec<String> = out
                    .rows
                    .iter()
                    .filter_map(|row| row.get("detail").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect();
                Ok(text_plan_node(&lines.join("\n")))
            }
            Driver::DuckDb => {
                if let Ok(out) = self
                    .run_query(&format!("EXPLAIN (FORMAT JSON) {sql}"))
                    .await
                {
                    if let Some(parsed) = out.rows.first().and_then(json_candidate) {
                        return Ok(normalize_duckdb_plan(&parsed));
                    }
                }
                self.plain_explain(sql).await
            }
        }
    }

    async fn plain_explain(&self, sql: &str) -> Result<Value, String> {
        let out = self.run_query(&format!("EXPLAIN {sql}")).await?;
        let text = out
            .rows
            .iter()
            .map(|row| {
                row.values()
                    .filter_map(|value| value.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(text_plan_node(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_plan_normalization() {
        let raw = json!({
            "query_block": {
                "select_id": 1,
                "cost_info": { "query_cost": "12.50" },
                "nested_loop": [
                    { "table": {
                        "table_name": "customers",
                        "access_type": "ALL",
                        "rows_examined_per_scan": 10,
                        "cost_info": {
                            "read_cost": "1.20",
                            "eval_cost": "0.10",
                            "prefix_cost": "1.30"
                        }
                    }},
                    { "table": {
                        "table_name": "orders",
                        "access_type": "ref",
                        "rows_examined_per_scan": 3,
                        "cost_info": {
                            "read_cost": "2.00",
                            "eval_cost": "0.30",
                            "prefix_cost": "3.60"
                        }
                    }}
                ]
            }
        });
        let plan = normalize_mysql_plan(&raw);
        assert_eq!(plan[0]["Plan"]["Node Type"], json!("Query Block"));
        assert_eq!(plan[0]["Plan"]["Total Cost"], json!(12.5));
        let children = plan[0]["Plan"]["Plans"].as_array().unwrap();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0]["Node Type"], json!("Seq Scan"));
        assert_eq!(children[0]["Relation Name"], json!("customers"));
        assert_eq!(children[1]["Node Type"], json!("Index Scan"));
        assert_eq!(children[1]["Relation Name"], json!("orders"));
    }

    #[test]
    fn duckdb_plan_normalization() {
        let raw = json!({
            "name": "PROJECTION",
            "operator_cardinality": 5,
            "children": [{
                "name": "SEQ_SCAN",
                "operator_cardinality": 5,
                "extra_info": { "Table": "main.items" }
            }]
        });
        let plan = normalize_duckdb_plan(&raw);
        assert_eq!(plan[0]["Plan"]["Node Type"], json!("Projection"));
        assert_eq!(plan[0]["Plan"]["Plan Rows"], json!(5));
        let child = &plan[0]["Plan"]["Plans"][0];
        assert_eq!(child["Node Type"], json!("Seq Scan"));
        assert_eq!(child["Relation Name"], json!("items"));
    }

    #[test]
    fn duckdb_title_casing() {
        assert_eq!(title_case_operator("SEQ_SCAN"), "Seq Scan");
        assert_eq!(title_case_operator("NESTED_LOOP_JOIN"), "Nested Loop Join");
        assert_eq!(title_case_operator("PROJECTION"), "Projection");
        assert_eq!(duckdb_node_type("EXPLAIN"), "Query Plan");
    }

    #[test]
    fn text_plan_fallback() {
        let plan = text_plan_node("Seq Scan on items");
        assert_eq!(plan[0]["Plan"]["Node Type"], json!("Query Plan"));
        assert_eq!(plan[0]["Plan"]["Output"][0], json!("Seq Scan on items"));
    }
}
