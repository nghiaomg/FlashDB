//! Latency percentiles and the comparison of two runs. Port of
//! `src/lib/queryBenchmark.ts`.

use crate::backend::db::{Driver, split_sql_statements};
use crate::domain::data_profile::percentile;
use crate::domain::query_guard::{Kind, tokenize};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub min: f64,
    pub average: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

/// `samples` are milliseconds.
pub fn summarize(samples: &[f64]) -> Summary {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let Some((&min, &max)) = sorted.first().zip(sorted.last()) else {
        return Summary::default();
    };
    Summary {
        count: sorted.len(),
        min,
        average: sorted.iter().sum::<f64>() / sorted.len() as f64,
        p50: percentile(&sorted, 0.5),
        p95: percentile(&sorted, 0.95),
        p99: percentile(&sorted, 0.99),
        max,
    }
}

/// Change of the median in percent; negative is faster.
pub fn delta(baseline: &Summary, candidate: &Summary) -> f64 {
    if baseline.p50 > 0. {
        (candidate.p50 - baseline.p50) / baseline.p50 * 100.
    } else {
        0.
    }
}

/// A benchmark runs its script many times, so only reading is allowed.
pub fn is_read_only(driver: Driver, sql: &str) -> bool {
    const WRITES: [&str; 14] = [
        "insert", "update", "delete", "merge", "drop", "create", "alter", "truncate", "grant",
        "revoke", "call", "copy", "into", "nextval",
    ];
    let statements = split_sql_statements(driver, sql);
    !statements.is_empty()
        && statements.iter().all(|statement| {
            let words: Vec<String> = tokenize(statement)
                .iter()
                .filter(|(kind, _)| *kind == Kind::Word)
                .map(|(_, text)| text.to_ascii_lowercase())
                .collect();
            matches!(
                words.first().map(String::as_str),
                Some("select" | "with" | "show" | "values" | "table")
            ) && !words.iter().any(|word| WRITES.contains(&word.as_str()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_and_compares() {
        let base = summarize(&[10., 30., 20., 40.]);
        assert_eq!(
            (base.count, base.p50, base.p95, base.max),
            (4, 20., 40., 40.)
        );
        assert_eq!(delta(&base, &summarize(&[10.])), -50.);
        assert_eq!(summarize(&[]), Summary::default());
    }

    #[test]
    fn only_reading_scripts_may_be_repeated() {
        for sql in [
            "select 1",
            "with a as (select 1) select * from a; show x",
            "select 'delete'",
        ] {
            assert!(is_read_only(Driver::Postgres, sql), "{sql}");
        }
        for sql in [
            "",
            "delete from t",
            "select 1; drop table t",
            "with a as (delete from t returning *) select * from a",
            "select * into u from t",
            "select nextval('s')",
        ] {
            assert!(!is_read_only(Driver::Postgres, sql), "{sql}");
        }
    }
}
