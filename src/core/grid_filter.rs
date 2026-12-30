//! The rows and columns a grid shows, as the user sets them on screen: the
//! shown columns, the text filter and the column filters. A copy and an export
//! write the rows and columns the grid shows, so both use the rules here.

use crate::core::format::display_text;
use serde_json::{Map, Value};

/// Text that a column's values must contain, ignoring case: a `%text%` match
/// over the rows the grid holds. It runs no query. A NULL cell has no text to
/// contain, so it passes no column filter.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnFilter {
    pub column: String,
    pub text: String,
}

/// What a grid shows: its columns in order, the text rows must contain in a
/// shown cell, and the column filters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridView {
    pub shown: Vec<String>,
    pub text: String,
    pub columns: Vec<ColumnFilter>,
    /// Whether one column filter may hold instead of all of them.
    pub any_column: bool,
}

impl GridView {
    /// The view made ready for rows whose cells come in the order of `source`,
    /// the names of their columns. A shown name that `source` lacks is left out.
    pub fn compile(&self, source: &[String]) -> Compiled {
        let position = |name: &str| source.iter().position(|column| column == name);
        Compiled {
            shown: self
                .shown
                .iter()
                .filter_map(|name| position(name))
                .collect(),
            text: self.text.trim().to_lowercase(),
            columns: self
                .columns
                .iter()
                .map(|filter| (position(&filter.column), filter.text.trim().to_lowercase()))
                .filter(|(_, text)| !text.is_empty())
                .collect(),
            any: self.any_column,
        }
    }
}

/// A view made ready to test rows, whose cells are given by position.
#[derive(Debug)]
pub struct Compiled {
    /// The positions of the shown columns, in the order they are shown.
    pub shown: Vec<usize>,
    text: String,
    /// Each column filter's position, when its column exists, and its text.
    columns: Vec<(Option<usize>, String)>,
    any: bool,
}

impl Compiled {
    /// Whether a row passes: the text, if any, is in a shown cell, and the
    /// column filters hold. `value_at` gives the cell at a position.
    pub fn keeps<'a>(&self, value_at: impl Fn(usize) -> &'a Value) -> bool {
        let text_holds = self.text.is_empty()
            || self
                .shown
                .iter()
                .any(|&column| contains(value_at(column), &self.text));
        let holds = |(column, text): &(Option<usize>, String)| {
            column.is_some_and(|column| {
                let value = value_at(column);
                !value.is_null() && contains(value, text)
            })
        };
        let columns_hold = if self.columns.is_empty() {
            true
        } else if self.any {
            self.columns.iter().any(holds)
        } else {
            self.columns.iter().all(holds)
        };
        text_holds && columns_hold
    }

    /// Whether the view keeps every row and shows all of its `width` columns
    /// in their order, so a writer needs neither a filter nor a projection.
    pub fn is_open(&self, width: usize) -> bool {
        self.text.is_empty() && self.columns.is_empty() && self.shown.iter().copied().eq(0..width)
    }
}

fn contains(value: &Value, needle: &str) -> bool {
    display_text(value).to_lowercase().contains(needle)
}

/// Each row with only the `shown` keys, for a file of rows.
pub fn shown_only(rows: &[Map<String, Value>], shown: &[String]) -> Vec<Map<String, Value>> {
    rows.iter()
        .map(|row| {
            shown
                .iter()
                .filter_map(|name| row.get(name).map(|value| (name.clone(), value.clone())))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source() -> Vec<String> {
        ["name", "fullname", "secret"].map(String::from).to_vec()
    }

    fn cells(name: &str, fullname: &str) -> Vec<Value> {
        vec![json!(name), json!(fullname), json!("hidden")]
    }

    fn view(shown: &[&str], text: &str, columns: &[(&str, &str)], any: bool) -> GridView {
        GridView {
            shown: shown.iter().map(|name| name.to_string()).collect(),
            text: text.into(),
            columns: columns
                .iter()
                .map(|(column, text)| ColumnFilter {
                    column: column.to_string(),
                    text: text.to_string(),
                })
                .collect(),
            any_column: any,
        }
    }

    fn keeps(view: &GridView, cells: &[Value]) -> bool {
        view.compile(&source()).keeps(|column| &cells[column])
    }

    #[test]
    fn a_column_filter_is_a_case_insensitive_contains() {
        let by_name = view(&["name"], "", &[("name", "AN")], false);
        assert!(keeps(&by_name, &cells("Anna", "Anna Lee")));
        assert!(!keeps(&by_name, &cells("Bob", "Bob Stone")));
    }

    #[test]
    fn the_column_filters_must_all_hold_unless_any_holds() {
        let both = view(
            &["name", "fullname"],
            "",
            &[("name", "a"), ("fullname", "stone")],
            false,
        );
        assert!(!keeps(&both, &cells("Carl", "Carl Ray")));
        let either = GridView {
            any_column: true,
            ..both.clone()
        };
        assert!(keeps(&either, &cells("Carl", "Carl Ray")));
    }

    #[test]
    fn a_null_cell_passes_no_column_filter() {
        let nulls = vec![Value::Null, json!("x"), json!("y")];
        let by_name = view(&["name"], "", &[("name", "nul")], false);
        assert!(!keeps(&by_name, &nulls));
    }

    #[test]
    fn the_text_filter_reads_only_the_shown_columns() {
        let name_only = view(&["name"], "lee", &[], false);
        assert!(!keeps(&name_only, &cells("Anna", "Anna Lee")));
        let both = view(&["name", "fullname"], "lee", &[], false);
        assert!(keeps(&both, &cells("Anna", "Anna Lee")));
    }

    #[test]
    fn a_filter_on_a_missing_column_passes_no_row() {
        let missing = view(&["name"], "", &[("nickname", "x")], false);
        assert!(!keeps(&missing, &cells("Anna", "Anna Lee")));
    }

    #[test]
    fn a_view_of_every_column_and_no_filter_is_open() {
        let all = view(&["name", "fullname", "secret"], "", &[], false);
        assert!(all.compile(&source()).is_open(3));
        let some = view(&["name", "secret"], "", &[], false);
        assert!(!some.compile(&source()).is_open(3));
        let filtered = view(&["name", "fullname", "secret"], "a", &[], false);
        assert!(!filtered.compile(&source()).is_open(3));
    }

    #[test]
    fn shown_only_keeps_just_the_shown_keys() {
        let rows = vec![
            json!({"name": "Anna", "fullname": "Anna Lee", "secret": "x"})
                .as_object()
                .unwrap()
                .clone(),
        ];
        let projected = shown_only(&rows, &["fullname".to_string(), "name".to_string()]);
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].len(), 2);
        assert!(!projected[0].contains_key("secret"));
    }
}
