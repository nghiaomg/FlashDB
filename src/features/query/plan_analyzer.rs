//! Per-node metrics and index suggestions for a PostgreSQL-shaped `EXPLAIN`
//! tree, which is what every SQL engine's plan is normalized to. Ported from
//! `src/lib/planAnalyzer.ts`.

use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Normal,
    Warn,
    Critical,
}

#[derive(Debug, Clone)]
pub struct PlanNode {
    pub depth: usize,
    pub node_type: String,
    pub relation: String,
    pub filter: String,
    pub total_cost: f64,
    /// Cost and time of this node alone, without its children.
    pub self_cost: f64,
    pub self_time_ms: f64,
    pub cost_share: f64,
    pub time_share: f64,
    pub plan_rows: f64,
    pub actual_rows: Option<f64>,
    /// How far the row estimate was off; 1 when it was right or unknown.
    pub row_skew: f64,
    pub full_scan: bool,
    pub severity: Severity,
    /// The node with the largest share of the cost.
    pub bottleneck: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PlanAnalysis {
    /// Depth-first, root first. Empty when the input is not a plan tree.
    pub nodes: Vec<PlanNode>,
    /// `CREATE INDEX` suggestions for filtered full scans.
    pub indexes: Vec<String>,
}

fn field<'a>(node: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    node.get(name).or_else(|| {
        node.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    })
}

fn number(node: &Map<String, Value>, name: &str) -> Option<f64> {
    let value = field(node, name)?.as_f64()?;
    (value.is_finite() && value >= 0.0).then_some(value)
}

fn text(node: &Map<String, Value>, name: &str) -> String {
    field(node, name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

struct Raw<'a> {
    depth: usize,
    node: &'a Map<String, Value>,
}

fn flatten<'a>(value: &'a Value, depth: usize, out: &mut Vec<Raw<'a>>) {
    match value {
        Value::Array(items) => {
            for item in items {
                flatten(item, depth, out);
            }
        }
        Value::Object(node) => {
            if let Some(inner) = field(node, "Plan") {
                flatten(inner, depth, out);
            } else if field(node, "Node Type").is_some() {
                out.push(Raw { depth, node });
                if let Some(children) = field(node, "Plans") {
                    flatten(children, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

fn row_skew(estimated: f64, actual: Option<f64>) -> f64 {
    match actual {
        Some(actual) if estimated > 0.0 && actual > 0.0 => (actual / estimated)
            .max(estimated / actual)
            .clamp(1.0, 10_000.0),
        Some(actual) if estimated <= 0.0 && actual > 0.0 => 10_000.0,
        _ => 1.0,
    }
}

fn severity(full_scan: bool, cost_share: f64, time_share: f64, skew: f64) -> Severity {
    if (full_scan && cost_share >= 40.0) || skew >= 10.0 {
        Severity::Critical
    } else if (full_scan && cost_share >= 15.0) || time_share >= 40.0 || skew >= 3.0 {
        Severity::Warn
    } else {
        Severity::Normal
    }
}

fn is_full_scan(node_type: &str) -> bool {
    let kind = node_type.to_ascii_lowercase().replace('_', " ");
    kind.contains("seq scan")
        || kind.contains("full table scan")
        || kind.split_whitespace().any(|word| word == "all")
}

pub fn analyze(plan: &Value) -> PlanAnalysis {
    let mut raw = Vec::new();
    flatten(plan, 0, &mut raw);
    let costs: Vec<f64> = raw
        .iter()
        .map(|item| number(item.node, "Total Cost").unwrap_or(0.0))
        .collect();
    let times: Vec<f64> = raw
        .iter()
        .map(|item| number(item.node, "Actual Total Time").unwrap_or(0.0))
        .collect();
    // The root's figures include every child; fall back to the sum without one.
    let whole = |values: &[f64]| match values.first() {
        Some(root) if *root > 0.0 => *root,
        _ => values.iter().sum(),
    };
    let (total_cost, total_time) = (whole(&costs), whole(&times));
    let share = |part: f64, total: f64| {
        if total > 0.0 {
            (part / total * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        }
    };

    let mut nodes: Vec<PlanNode> = raw
        .iter()
        .enumerate()
        .map(|(index, item)| {
            // Only direct children: their figures already include their own.
            let children: Vec<usize> = (index + 1..raw.len())
                .take_while(|&child| raw[child].depth > item.depth)
                .filter(|&child| raw[child].depth == item.depth + 1)
                .collect();
            let own = |values: &[f64]| {
                (values[index] - children.iter().map(|&child| values[child]).sum::<f64>()).max(0.0)
            };
            let (self_cost, self_time_ms) = (own(&costs), own(&times));
            let node_type = text(item.node, "Node Type");
            let full_scan = is_full_scan(&node_type);
            let plan_rows = number(item.node, "Plan Rows").unwrap_or(0.0);
            let actual_rows = number(item.node, "Actual Rows");
            let cost_share = share(self_cost, total_cost);
            let time_share = share(self_time_ms, total_time);
            let skew = row_skew(plan_rows, actual_rows);
            PlanNode {
                depth: item.depth,
                relation: text(item.node, "Relation Name"),
                filter: text(item.node, "Filter"),
                total_cost: costs[index],
                self_cost,
                self_time_ms,
                cost_share,
                time_share,
                plan_rows,
                actual_rows,
                row_skew: skew,
                full_scan,
                severity: severity(full_scan, cost_share, time_share, skew),
                bottleneck: false,
                node_type,
            }
        })
        .collect();

    if nodes.len() > 1 {
        let worst = nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.cost_share > 0.0)
            .max_by(|a, b| a.1.cost_share.total_cmp(&b.1.cost_share))
            .map(|(index, _)| index);
        if let Some(index) = worst {
            nodes[index].bottleneck = true;
        }
    }
    let indexes = suggest_indexes(&nodes);
    PlanAnalysis { nodes, indexes }
}

/// Column names compared against a constant in a filter such as `((a = 1) AND (b > 'x'))`.
fn filter_columns(filter: &str) -> Vec<&str> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut columns = Vec::new();
    for (at, _) in filter.match_indices(['=', '>', '<']) {
        let left = filter[..at].trim_end_matches(['=', '>', '<']).trim_end();
        let start = left.trim_end_matches(is_word).len();
        let column = &left[start..];
        let boundary = left[..start]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || c == '(');
        let right = filter[at + 1..]
            .trim_start_matches(['=', '>', '<'])
            .trim_start();
        let constant = right.starts_with(['\'', '?'])
            || right.starts_with(|c: char| c.is_ascii_digit())
            || right.starts_with("true")
            || right.starts_with("false");
        if boundary
            && constant
            && column.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && !columns.contains(&column)
        {
            columns.push(column);
        }
    }
    columns
}

fn suggest_indexes(nodes: &[PlanNode]) -> Vec<String> {
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let mut statements: Vec<String> = Vec::new();
    for node in nodes {
        if !node.full_scan || node.relation.is_empty() {
            continue;
        }
        for column in filter_columns(&node.filter) {
            let name = quote(&format!("idx_{}_{column}", node.relation));
            let statement = format!(
                "CREATE INDEX {name} ON {} ({});",
                quote(&node.relation),
                quote(column)
            );
            if !statements.contains(&statement) && statements.len() < 20 {
                statements.push(statement);
            }
        }
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_column_beyond_ascii_is_read_whole() {
        assert_eq!(
            filter_columns("((tên = 'é') AND (số_lượng > 1))"),
            ["tên", "số_lượng"]
        );
    }

    fn sample() -> Value {
        json!([{"Plan": {"Node Type": "Hash Join", "Total Cost": 100.0, "Plan Rows": 10,
        "Actual Rows": 200, "Actual Total Time": 10.0, "Plans": [
            {"Node Type": "Seq Scan", "Relation Name": "orders", "Total Cost": 80.0,
             "Plan Rows": 10, "Actual Total Time": 8.0,
             "Filter": "((status = 'open'::text) AND (total > 5) AND (a = b))"},
            {"Node Type": "Hash", "Total Cost": 5.0, "Plans": [
                {"Node Type": "Index Scan", "Total Cost": 5.0}]}
        ]}}])
    }

    #[test]
    fn splits_cost_between_a_node_and_its_direct_children() {
        let analysis = analyze(&sample());
        let [join, scan, hash, index] = analysis.nodes.as_slice() else {
            panic!("expected four nodes: {:?}", analysis.nodes);
        };
        assert_eq!((join.self_cost, join.cost_share), (15.0, 15.0));
        assert_eq!((scan.self_cost, scan.depth), (80.0, 1));
        assert_eq!((hash.self_cost, index.depth), (0.0, 2));
        assert_eq!(join.row_skew, 20.0);
        assert_eq!(join.severity, Severity::Critical);
        assert_eq!(scan.severity, Severity::Critical);
        assert!(scan.bottleneck && !join.bottleneck);
        assert!((scan.time_share - 80.0).abs() < 1e-9);
    }

    #[test]
    fn suggests_indexes_for_columns_compared_with_constants() {
        assert_eq!(
            analyze(&sample()).indexes,
            [
                r#"CREATE INDEX "idx_orders_status" ON "orders" ("status");"#,
                r#"CREATE INDEX "idx_orders_total" ON "orders" ("total");"#,
            ]
        );
    }

    #[test]
    fn non_plan_input_has_no_nodes() {
        assert!(analyze(&json!("some text plan")).nodes.is_empty());
        assert!(analyze(&json!({"rows": 1})).nodes.is_empty());
    }
}
