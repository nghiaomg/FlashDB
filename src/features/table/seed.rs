//! Made-up rows for trying a table out. Port of `lib/seedGenerator.ts`.
//! The same columns, count and seed always give the same rows.

use crate::core::model::driver::Driver;
use crate::core::sql::sql_builders::{ColumnInfo, build_insert_sql};
use std::collections::HashMap;

const FIRST: [&str; 8] = [
    "alice", "bao", "chi", "dung", "emma", "frank", "giau", "hung",
];
const LAST: [&str; 8] = [
    "nguyen", "tran", "le", "pham", "smith", "brown", "davis", "wilson",
];

/// mulberry32: small and repeatable, nothing secret depends on it.
struct Random(u32);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut x = self.0;
        x = (x ^ (x >> 15)).wrapping_mul(x | 1);
        x ^= x.wrapping_add((x ^ (x >> 7)).wrapping_mul(x | 61));
        f64::from(x ^ (x >> 14)) / 4_294_967_296.0
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() * limit as f64) as usize
    }

    fn hex(&mut self, length: usize) -> String {
        (0..length)
            .map(|_| char::from_digit(self.below(16) as u32, 16).unwrap_or('0'))
            .collect()
    }
}

fn title(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn value(column: &ColumnInfo, index: usize, random: &mut Random) -> String {
    let name = column.column_name.to_lowercase();
    let kind = column.data_type.to_lowercase();
    if column.is_nullable.eq_ignore_ascii_case("YES") && random.next() < 0.08 {
        return "NULL".to_string();
    }
    // Nothing can be made up for a list, a shape or an enum's labels from the
    // type's name alone.
    if kind.ends_with(']')
        || kind.contains("point")
        || ["enum", "struct(", "map(", "union("]
            .iter()
            .any(|start| kind.starts_with(start))
    {
        return "NULL".to_string();
    }
    if kind == "interval" {
        return format!("{} days", 1 + random.below(30));
    }
    let text = if name.contains("uuid") || kind.contains("uuid") {
        let body = random.hex(32);
        format!(
            "{}-{}-4{}-a{}-{}",
            &body[..8],
            &body[8..12],
            &body[13..16],
            &body[17..20],
            &body[20..]
        )
    } else if name.contains("email") {
        let first = FIRST[random.below(FIRST.len())];
        let last = LAST[random.below(LAST.len())];
        format!("{first}.{last}{index}@example.com")
    } else if name.contains("phone") || name.contains("mobile") {
        format!(
            "+1-555-{}-{}",
            100 + random.below(900),
            1000 + random.below(9000)
        )
    } else if kind.contains("bool") {
        (random.next() > 0.5).to_string()
    } else if kind.contains("int") {
        (random.below(10_000) + index).to_string()
    } else if ["num", "double", "float", "dec", "real"]
        .iter()
        .any(|part| kind.contains(part))
    {
        format!("{:.2}", random.below(100_000) as f64 / 100.0)
    } else if kind.contains("time") || kind.contains("date") {
        let day = 1 + random.below(28);
        let month = 1 + random.below(12);
        let date = format!("2024-{month:02}-{day:02}");
        if kind.contains("time") {
            format!("{date} {:02}:{:02}:00", random.below(24), random.below(60))
        } else {
            date
        }
    } else if kind.contains("json") {
        format!("{{\"id\": {index}, \"active\": {}}}", random.next() > 0.5)
    } else if name.contains("name") {
        let first = FIRST[random.below(FIRST.len())];
        let last = LAST[random.below(LAST.len())];
        format!("{} {}", title(first), title(last))
    } else {
        format!("value-{index}-{}", random.hex(6))
    };
    match column.character_maximum_length {
        Some(limit) if limit > 0 => text.chars().take(limit as usize).collect(),
        _ => text,
    }
}

/// One `INSERT` per row. Columns with a default (serial ids, timestamps) are
/// left to the database, so the rows do not collide with existing ones.
pub fn insert_script(
    driver: Driver,
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    rows: usize,
    seed: u32,
) -> String {
    let filled: Vec<&ColumnInfo> = columns
        .iter()
        .filter(|column| column.column_default.is_none())
        .collect();
    let enabled: HashMap<String, bool> = filled
        .iter()
        .map(|column| (column.column_name.clone(), true))
        .collect();
    let mut random = Random(seed);
    (0..rows.min(10_000))
        .map(|index| {
            let data: HashMap<String, String> = filled
                .iter()
                .map(|column| {
                    (
                        column.column_name.clone(),
                        value(column, index, &mut random),
                    )
                })
                .collect();
            build_insert_sql(driver, schema, table, columns, &data, &enabled)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, kind: &str, default: Option<&str>) -> ColumnInfo {
        ColumnInfo {
            column_name: name.to_string(),
            data_type: kind.to_string(),
            is_nullable: "NO".to_string(),
            column_default: default.map(str::to_string),
            ..ColumnInfo::default()
        }
    }

    #[test]
    fn rows_repeat_with_the_same_seed_and_skip_defaults() {
        let columns = [
            column("id", "integer", Some("nextval('s')")),
            column("email", "text", None),
            column("total", "numeric", None),
        ];
        let make = |seed| insert_script(Driver::Postgres, "public", "t", &columns, 3, seed);
        let script = make(7);
        assert_eq!(script, make(7));
        assert_ne!(script, make(8));
        assert_eq!(script.matches("INSERT INTO").count(), 3);
        assert!(script.contains("(\"email\", \"total\")"), "{script}");
        assert!(script.contains("@example.com"));
    }

    #[test]
    fn text_respects_the_column_length() {
        let mut code = column("code", "character varying", None);
        code.character_maximum_length = Some(3);
        let script = insert_script(Driver::Postgres, "s", "t", &[code], 1, 1);
        assert!(script.contains("('val')"), "{script}");
    }

    #[test]
    fn a_type_that_only_looks_numeric_gets_no_number() {
        let columns = [
            column("wait", "interval", None),
            column("status", "enum", None),
            column("scores", "INTEGER[]", None),
            column("spot", "point", None),
        ];
        let script = insert_script(Driver::Postgres, "public", "t", &columns, 1, 7);
        assert!(script.contains(" days', NULL, NULL, NULL)"), "{script}");
    }
}
