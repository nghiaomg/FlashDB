//! Comparing one query's results across connections. Port of the comparison in
//! `multiEnvRunner.ts`, except that row order is ignored: without `ORDER BY`
//! two servers may return the same rows in any order.

use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct EnvResult {
    pub columns: Vec<String>,
    pub rows: Vec<Map<String, Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Baseline,
    Same,
    /// Other columns, or the same columns with other rows.
    Differs,
    Failed,
}

fn canonical(result: &EnvResult) -> Vec<String> {
    let mut rows: Vec<String> = result
        .rows
        .iter()
        .map(|row| {
            let values: Vec<&Value> = result
                .columns
                .iter()
                .map(|column| row.get(column).unwrap_or(&Value::Null))
                .collect();
            serde_json::to_string(&values).unwrap_or_default()
        })
        .collect();
    rows.sort_unstable();
    rows
}

/// Judges each run against the first. A failed baseline leaves nothing to
/// compare with, so every other run that succeeded counts as differing.
pub fn compare(runs: &[Result<EnvResult, String>]) -> Vec<Verdict> {
    let baseline = runs.first().and_then(|run| run.as_ref().ok());
    let expected = baseline.map(canonical);
    runs.iter()
        .enumerate()
        .map(|(index, run)| match run {
            Err(_) => Verdict::Failed,
            Ok(_) if index == 0 => Verdict::Baseline,
            Ok(result) => {
                let same = baseline.is_some_and(|b| b.columns == result.columns)
                    && expected.as_ref() == Some(&canonical(result));
                if same {
                    Verdict::Same
                } else {
                    Verdict::Differs
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(ids: &[i64]) -> Result<EnvResult, String> {
        Ok(EnvResult {
            columns: vec!["id".to_string()],
            rows: ids
                .iter()
                .filter_map(|id| json!({ "id": id }).as_object().cloned())
                .collect(),
        })
    }

    #[test]
    fn order_is_ignored_but_counts_are_not() {
        let runs = [
            run(&[1, 2]),
            run(&[2, 1]),
            run(&[1, 1, 2]),
            Err("down".to_string()),
        ];
        assert_eq!(
            compare(&runs),
            [
                Verdict::Baseline,
                Verdict::Same,
                Verdict::Differs,
                Verdict::Failed
            ]
        );
        assert_eq!(
            compare(&[Err("x".to_string()), run(&[1])])[1],
            Verdict::Differs
        );
    }
}
