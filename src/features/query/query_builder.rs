//! SQL for the point-and-click query builder. Port of `visualQueryBuilder.ts`.
//! Table 0 is the `FROM` table and join `i` attaches table `i + 1`.

use crate::core::model::driver::Driver;
use crate::core::sql::quote::{quote_ident, quote_qualified, string_literal};

pub const JOIN_KINDS: [&str; 4] = ["INNER", "LEFT", "RIGHT", "FULL"];
pub const OPERATORS: [&str; 10] = [
    "=",
    "!=",
    ">",
    "<",
    ">=",
    "<=",
    "LIKE",
    "IN",
    "IS NULL",
    "IS NOT NULL",
];
/// The empty entry means the plain column.
pub const AGGREGATES: [&str; 6] = ["", "COUNT", "SUM", "AVG", "MIN", "MAX"];

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub schema: String,
    pub name: String,
}

/// A column of the table at an index of [`Spec::tables`].
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub table: usize,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Join {
    pub kind: &'static str,
    /// A column of an earlier table.
    pub left: Option<Column>,
    /// A column of the joined table.
    pub right: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Pick {
    pub column: Column,
    pub aggregate: &'static str,
}

#[derive(Clone, Debug)]
pub struct Filter {
    pub column: Column,
    pub operator: &'static str,
    pub value: String,
}

#[derive(Clone, Debug, Default)]
pub struct Spec {
    pub tables: Vec<Table>,
    pub joins: Vec<Join>,
    pub picks: Vec<Pick>,
    pub filters: Vec<Filter>,
    pub order: Option<(Column, bool)>,
    pub limit: Option<u64>,
}

impl Spec {
    /// The name a table goes by: its own, numbered when it repeats.
    pub fn alias(&self, index: usize) -> String {
        let name = &self.tables[index].name;
        let earlier = self.tables[..index]
            .iter()
            .filter(|t| &t.name == name)
            .count();
        match earlier {
            0 => name.clone(),
            n => format!("{name}_{}", n + 1),
        }
    }

    fn column(&self, driver: Driver, column: &Column) -> String {
        format!(
            "{}.{}",
            quote_ident(driver, &self.alias(column.table)),
            quote_ident(driver, &column.name)
        )
    }

    fn table(&self, driver: Driver, index: usize) -> String {
        let table = &self.tables[index];
        let mut sql = quote_qualified(driver, &[&table.schema, &table.name]);
        let alias = self.alias(index);
        if alias != table.name {
            sql.push_str(&format!(" AS {}", quote_ident(driver, &alias)));
        }
        sql
    }

    /// Drops a joined table and every part of the query that used it.
    pub fn remove_table(&mut self, index: usize) {
        if index == 0 || index >= self.tables.len() {
            return;
        }
        self.tables.remove(index);
        self.joins.remove(index - 1);
        let moved = |column: &mut Column| {
            if column.table > index {
                column.table -= 1;
            }
        };
        self.picks.retain(|pick| pick.column.table != index);
        self.filters.retain(|filter| filter.column.table != index);
        self.order.take_if(|(column, _)| column.table == index);
        self.picks.iter_mut().for_each(|p| moved(&mut p.column));
        self.filters.iter_mut().for_each(|f| moved(&mut f.column));
        if let Some((column, _)) = &mut self.order {
            moved(column);
        }
        for join in &mut self.joins {
            join.left.take_if(|column| column.table == index);
            if let Some(column) = &mut join.left {
                moved(column);
            }
        }
    }

    /// The `SELECT`, or `None` while there is no table or a join lacks a column.
    pub fn compile(&self, driver: Driver) -> Option<String> {
        if self.tables.is_empty() {
            return None;
        }
        let mut picked: Vec<String> = Vec::new();
        let mut plain: Vec<String> = Vec::new();
        for pick in &self.picks {
            let column = self.column(driver, &pick.column);
            if pick.aggregate.is_empty() {
                plain.push(column.clone());
                picked.push(column);
            } else {
                let name = format!("{}_{}", pick.aggregate.to_lowercase(), pick.column.name);
                picked.push(format!(
                    "{}({column}) AS {}",
                    pick.aggregate,
                    quote_ident(driver, &name)
                ));
            }
        }
        let projection = if picked.is_empty() {
            "*".to_string()
        } else {
            picked.join(", ")
        };
        let mut lines = vec![
            format!("SELECT {projection}"),
            format!("FROM {}", self.table(driver, 0)),
        ];
        for (index, join) in self.joins.iter().enumerate() {
            let right = Column {
                table: index + 1,
                name: join.right.clone()?,
            };
            lines.push(format!(
                "{} JOIN {} ON {} = {}",
                join.kind,
                self.table(driver, index + 1),
                self.column(driver, join.left.as_ref()?),
                self.column(driver, &right)
            ));
        }
        let conditions: Vec<String> = self
            .filters
            .iter()
            .map(|filter| {
                let column = self.column(driver, &filter.column);
                match filter.operator {
                    "IS NULL" | "IS NOT NULL" => format!("{column} {}", filter.operator),
                    "IN" => {
                        let values: Vec<String> = filter
                            .value
                            .split(',')
                            .map(|part| literal(driver, part))
                            .collect();
                        format!("{column} IN ({})", values.join(", "))
                    }
                    operator => format!("{column} {operator} {}", literal(driver, &filter.value)),
                }
            })
            .collect();
        if !conditions.is_empty() {
            lines.push(format!("WHERE {}", conditions.join("\n  AND ")));
        }
        // An aggregate beside plain columns groups by those columns.
        if !plain.is_empty() && plain.len() < picked.len() {
            lines.push(format!("GROUP BY {}", plain.join(", ")));
        }
        if let Some((column, descending)) = &self.order {
            let direction = if *descending { "DESC" } else { "ASC" };
            lines.push(format!(
                "ORDER BY {} {direction}",
                self.column(driver, column)
            ));
        }
        if let Some(limit) = self.limit {
            lines.push(format!("LIMIT {limit}"));
        }
        Some(format!("{};", lines.join("\n")))
    }
}

/// Numbers and `true`/`false` go in bare; anything else is a quoted string,
/// with one pair of surrounding quotes taken as the user's own quoting.
fn literal(driver: Driver, value: &str) -> String {
    let value = value.trim();
    let number = value
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        && value.parse::<f64>().is_ok();
    if number || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
        return value.to_string();
    }
    let inner = value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .unwrap_or(value);
    string_literal(driver, inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str) -> Table {
        Table {
            schema: "public".to_string(),
            name: name.to_string(),
        }
    }

    fn column(table: usize, name: &str) -> Column {
        Column {
            table,
            name: name.to_string(),
        }
    }

    #[test]
    fn joins_groups_filters_and_quotes() {
        let spec = Spec {
            tables: vec![table("users"), table("orders")],
            joins: vec![Join {
                kind: "LEFT",
                left: Some(column(0, "id")),
                right: Some("user_id".to_string()),
            }],
            picks: vec![
                Pick {
                    column: column(0, "email"),
                    aggregate: "",
                },
                Pick {
                    column: column(1, "total"),
                    aggregate: "SUM",
                },
            ],
            filters: vec![Filter {
                column: column(0, "email"),
                operator: "LIKE",
                value: "o'b%".to_string(),
            }],
            order: Some((column(0, "email"), true)),
            limit: Some(10),
        };
        assert_eq!(
            spec.compile(Driver::Postgres).unwrap(),
            "SELECT \"users\".\"email\", SUM(\"orders\".\"total\") AS \"sum_total\"\n\
             FROM \"public\".\"users\"\n\
             LEFT JOIN \"public\".\"orders\" ON \"users\".\"id\" = \"orders\".\"user_id\"\n\
             WHERE \"users\".\"email\" LIKE 'o''b%'\n\
             GROUP BY \"users\".\"email\"\n\
             ORDER BY \"users\".\"email\" DESC\n\
             LIMIT 10;"
        );
    }

    #[test]
    fn a_repeated_table_is_numbered_and_removal_reindexes() {
        let join = |left: usize| Join {
            kind: "INNER",
            left: Some(column(left, "id")),
            right: Some("parent_id".to_string()),
        };
        let mut spec = Spec {
            tables: vec![table("node"), table("other"), table("node")],
            joins: vec![join(0), join(0)],
            picks: vec![Pick {
                column: column(2, "id"),
                aggregate: "",
            }],
            ..Spec::default()
        };
        assert_eq!(spec.alias(2), "node_2");
        spec.remove_table(1);
        assert_eq!(spec.picks[0].column.table, 1);
        let sql = spec.compile(Driver::MySql).unwrap();
        assert!(sql.contains("JOIN `public`.`node` AS `node_2`"), "{sql}");
        spec.joins[0].right = None;
        assert_eq!(spec.compile(Driver::MySql), None);
        assert_eq!(literal(Driver::MySql, "a\\'"), "'a\\\\'''");
    }
}
