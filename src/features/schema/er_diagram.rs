//! Places tables on a grid and finds the lines between them. Port of
//! `src/lib/erDiagram.ts`.

use crate::core::model::snapshot::TableInfo;

pub const NODE_WIDTH: f32 = 240.;
pub const ROW_HEIGHT: f32 = 20.;
pub const HEADER_HEIGHT: f32 = 30.;
const PADDING: f32 = 12.;
const GAP_X: f32 = 64.;
const GAP_Y: f32 = 40.;

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub x: f32,
    pub y: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: (f32, f32),
    pub to: (f32, f32),
    /// Guessed from a `…_id` name rather than declared by the database.
    pub inferred: bool,
    pub self_reference: bool,
    /// Both ends are in one column of boxes: the line loops round on the right.
    pub stacked: bool,
}

#[derive(Debug, Default)]
pub struct Diagram {
    /// One per table, in the order given.
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub width: f32,
    pub height: f32,
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The table named `name`, preferring the one in `schema`.
fn find(tables: &[TableInfo], schema: &str, name: &str) -> Option<usize> {
    tables
        .iter()
        .position(|t| same(&t.schema, schema) && same(&t.name, name))
        .or_else(|| tables.iter().position(|t| same(&t.name, name)))
}

fn row_of(table: &TableInfo, column: &str) -> usize {
    table
        .columns
        .iter()
        .position(|(name, _)| same(name, column))
        .unwrap_or(0)
}

fn anchor(node: &Node, row: usize, right: bool) -> (f32, f32) {
    (
        if right { node.x + NODE_WIDTH } else { node.x },
        node.y + HEADER_HEIGHT + row as f32 * ROW_HEIGHT + ROW_HEIGHT / 2.,
    )
}

pub fn layout(tables: &[TableInfo]) -> Diagram {
    let mut diagram = Diagram::default();
    let per_row = (tables.len() as f32).sqrt().ceil().max(1.) as usize;
    let height_of = |table: &TableInfo| {
        HEADER_HEIGHT + table.columns.len().max(1) as f32 * ROW_HEIGHT + PADDING / 2.
    };
    let mut y = PADDING;
    for row in tables.chunks(per_row) {
        let tallest = row.iter().map(height_of).fold(0., f32::max);
        for (column, table) in row.iter().enumerate() {
            diagram.nodes.push(Node {
                x: PADDING + column as f32 * (NODE_WIDTH + GAP_X),
                y,
                height: height_of(table),
            });
        }
        y += tallest + GAP_Y;
    }

    for (from, table) in tables.iter().enumerate() {
        for (column, _) in &table.columns {
            let declared = table.foreign_keys.iter().find(|key| &key.column == column);
            let (to, target_column, inferred) = match declared {
                Some(key) => (
                    find(tables, &key.ref_schema, &key.ref_table),
                    key.ref_column.clone(),
                    false,
                ),
                None => {
                    let lower = column.to_ascii_lowercase();
                    let Some(base) = lower.strip_suffix("_id") else {
                        continue;
                    };
                    let found = find(tables, &table.schema, base)
                        .or_else(|| find(tables, &table.schema, &format!("{base}s")));
                    (found, "id".to_string(), true)
                }
            };
            let Some(to) = to else {
                continue;
            };
            let (a, b) = (&diagram.nodes[from], &diagram.nodes[to]);
            let target_left = b.x + NODE_WIDTH <= a.x;
            let stacked = from != to && a.x == b.x;
            diagram.edges.push(Edge {
                from: anchor(a, row_of(table, column), !target_left),
                to: anchor(
                    b,
                    row_of(&tables[to], &target_column),
                    target_left || stacked,
                ),
                stacked,
                inferred,
                self_reference: from == to,
            });
        }
    }

    diagram.width = diagram
        .nodes
        .iter()
        .map(|node| node.x + NODE_WIDTH + PADDING)
        .fold(0., f32::max);
    diagram.height = diagram
        .nodes
        .iter()
        .map(|node| node.y + node.height + PADDING)
        .fold(0., f32::max);
    diagram
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::snapshot::ForeignKey;

    fn table(name: &str, columns: &[&str]) -> TableInfo {
        TableInfo {
            schema: "public".to_string(),
            name: name.to_string(),
            columns: columns
                .iter()
                .map(|c| (c.to_string(), "int".to_string()))
                .collect(),
            ..TableInfo::default()
        }
    }

    #[test]
    fn declared_keys_win_and_names_are_the_fallback() {
        let mut orders = table("orders", &["id", "user_id", "buyer"]);
        orders.foreign_keys.push(ForeignKey {
            column: "buyer".to_string(),
            ref_schema: "public".to_string(),
            ref_table: "users".to_string(),
            ref_column: "id".to_string(),
        });
        let diagram = layout(&[orders, table("users", &["id"])]);
        let inferred: Vec<bool> = diagram.edges.iter().map(|e| e.inferred).collect();
        assert_eq!(inferred, [true, false]);
        // `users` sits to the right: lines leave `orders` on its right side.
        assert_eq!(diagram.edges[0].from.0, diagram.nodes[0].x + NODE_WIDTH);
        assert_eq!(diagram.edges[0].to.0, diagram.nodes[1].x);
        assert!(diagram.nodes[1].x > diagram.nodes[0].x);
    }

    #[test]
    fn stacked_tables_are_joined_on_their_right_sides() {
        let diagram = layout(&[table("a", &["c_id"]), table("b", &[]), table("c", &["id"])]);
        let edge = &diagram.edges[0];
        assert!(edge.stacked);
        assert_eq!(edge.from.0, edge.to.0);
    }

    #[test]
    fn nothing_to_place_gives_an_empty_diagram() {
        let diagram = layout(&[]);
        assert!(diagram.nodes.is_empty() && diagram.width == 0.);
    }
}
