//! Filter builder dialog: filter groups, the sort order and table joins of a
//! table tab. Port of `FilterBuilderDialog.svelte`.
//!
//! The dialog keeps its state as plain strings in drafts. The pickers and inputs
//! only mirror those strings, so a picker's event never has to find its row
//! again, and option lists can be refreshed without losing the selection.

use super::add_row::columns_from_reply;
use super::grid::SortOrder;
use super::{AppView, TabBody, run_backend};
use crate::backend::db::{Driver, supports_ilike};
use crate::backend::service::{self, Backend};
use crate::domain::sql_builders::{FilterGroup, FilterRule, JoinConfig};
use crate::i18n;
use gpui_kit::base::{Disableable as _, IndexPath};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Join kinds offered in the dialog, shown as typed.
pub const JOIN_TYPES: [&str; 4] = ["LEFT JOIN", "INNER JOIN", "RIGHT JOIN", "FULL JOIN"];

/// Operators, in the order the dialog lists them. Keys are the SQL spelling.
const OPERATORS: [&str; 14] = [
    "=",
    "!=",
    "<",
    "<=",
    ">",
    ">=",
    "LIKE",
    "NOT LIKE",
    "ILIKE",
    "NOT ILIKE",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "NOT IN",
];

type Picker = Entity<SelectState<Vec<SharedString>>>;
type PickEvent = SelectEvent<Vec<SharedString>>;

/// What the dialog edits: the table tab's filter groups, joins and sort.
#[derive(Clone, Debug, Default)]
pub struct FilterState {
    pub groups: Vec<FilterGroup>,
    pub outer: String,
    pub joins: Vec<JoinConfig>,
    pub sort: Option<SortOrder>,
}

/// Starting point for the dialog, read from the table tab when it opens.
pub struct FilterSeed {
    pub connection_id: String,
    pub driver: Driver,
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub state: FilterState,
    /// Column names of joined tables already loaded by the tab.
    pub joined: HashMap<String, Vec<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Filters,
    Sorts,
    Joins,
}

struct RuleDraft {
    id: u64,
    column: String,
    operator: String,
    column_picker: Picker,
    operator_picker: Picker,
    value: Entity<InputState>,
    _events: Vec<Subscription>,
}

struct GroupDraft {
    id: u64,
    conjunction: String,
    rules: Vec<RuleDraft>,
}

struct JoinDraft {
    id: u64,
    join_type: String,
    table: String,
    source: String,
    target: String,
    table_picker: Picker,
    source_picker: Picker,
    target_picker: Picker,
    _events: Vec<Subscription>,
}

pub struct FilterForm {
    app: WeakEntity<AppView>,
    tab_id: u64,
    backend: Arc<Backend>,
    connection_id: String,
    driver: Driver,
    schema: String,
    table: String,
    columns: Vec<String>,
    /// Tables that can be joined; the current table is not among them.
    table_names: Vec<String>,
    /// Column names of joined tables, loaded on demand.
    joined: HashMap<String, Vec<String>>,
    tab: Tab,
    outer: String,
    groups: Vec<GroupDraft>,
    joins: Vec<JoinDraft>,
    sort_column: String,
    sort_descending: bool,
    sort_picker: Picker,
    _sort_event: Subscription,
    next_id: u64,
    /// Set when an option list changed; the pickers are refreshed on the next render.
    options_dirty: bool,
}

fn options(items: Vec<String>) -> Vec<SharedString> {
    items.into_iter().map(SharedString::from).collect()
}

fn toggle_conjunction(value: &str) -> String {
    if value == "AND" { "OR" } else { "AND" }.to_string()
}

fn next_join_type(value: &str) -> String {
    let next = JOIN_TYPES
        .iter()
        .position(|kind| *kind == value)
        .map(|ix| (ix + 1) % JOIN_TYPES.len())
        .unwrap_or(0);
    JOIN_TYPES[next].to_string()
}

/// Text of an operator in the picker: the SQL spelling, or a translated name
/// for the operators with words in them.
fn operator_label(op: &str) -> String {
    match op {
        "ILIKE" => i18n::t("filterBuilder.operators.ilike"),
        "NOT ILIKE" => i18n::t("filterBuilder.operators.notIlike"),
        "IN" => i18n::t("filterBuilder.operators.in"),
        "NOT IN" => i18n::t("filterBuilder.operators.notIn"),
        other => other.to_string(),
    }
}

fn is_null_operator(op: &str) -> bool {
    op == "IS NULL" || op == "IS NOT NULL"
}

fn tab_button(
    key: &'static str,
    label: String,
    tab: Tab,
    active: bool,
    cx: &mut Context<FilterForm>,
) -> Button {
    let button = Button::new(key).small().label(label);
    let button = if active {
        button.primary()
    } else {
        button.ghost()
    };
    button.on_click(cx.listener(move |this, _, _, cx| {
        this.tab = tab;
        cx.notify();
    }))
}

fn field_label(text: String, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .whitespace_nowrap()
        .child(text)
}

impl FilterForm {
    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Columns a rule can filter on: plain names, or `table.column` once joins exist.
    fn column_options(&self) -> Vec<String> {
        if self.joins.is_empty() {
            return self.columns.clone();
        }
        let mut names: Vec<String> = self
            .columns
            .iter()
            .map(|column| format!("{}.{}", self.table, column))
            .collect();
        for join in &self.joins {
            if let Some(columns) = self.joined.get(&join.table) {
                names.extend(
                    columns
                        .iter()
                        .map(|column| format!("{}.{}", join.table, column)),
                );
            }
        }
        names
    }

    fn sort_options(&self) -> Vec<SharedString> {
        let mut items = vec![SharedString::from(i18n::t("filterBuilder.sortPlaceholder"))];
        items.extend(options(self.column_options()));
        items
    }

    fn operator_options(&self) -> Vec<SharedString> {
        let ilike = supports_ilike(self.driver);
        OPERATORS
            .iter()
            .filter(|op| ilike || !op.contains("ILIKE"))
            .map(|op| SharedString::from(operator_label(op)))
            .collect()
    }

    fn joined_options(&self, table: &str) -> Vec<SharedString> {
        options(self.joined.get(table).cloned().unwrap_or_default())
    }

    fn new_picker(
        items: Vec<SharedString>,
        selected: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Picker {
        let index = items
            .iter()
            .position(|item| item.as_ref() == selected)
            .map(IndexPath::new);
        cx.new(|cx| SelectState::new(items, index, window, cx))
    }

    /// Runs `apply` with the text the user picked, on each pick.
    fn on_pick(
        picker: &Picker,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) -> Subscription {
        cx.subscribe_in(picker, window, move |this, _, event: &PickEvent, _, cx| {
            let SelectEvent::Confirm(value) = event;
            let picked = value
                .as_ref()
                .map(|value| value.to_string())
                .unwrap_or_default();
            apply(this, picked, cx);
        })
    }

    fn with_rule(&mut self, id: u64, edit: impl FnOnce(&mut RuleDraft)) {
        if let Some(rule) = self
            .groups
            .iter_mut()
            .flat_map(|group| group.rules.iter_mut())
            .find(|rule| rule.id == id)
        {
            edit(rule);
        }
    }

    fn with_group(&mut self, id: u64, edit: impl FnOnce(&mut GroupDraft)) {
        if let Some(group) = self.groups.iter_mut().find(|group| group.id == id) {
            edit(group);
        }
    }

    fn with_join(&mut self, id: u64, edit: impl FnOnce(&mut JoinDraft)) {
        if let Some(join) = self.joins.iter_mut().find(|join| join.id == id) {
            edit(join);
        }
    }

    fn new_rule(
        &mut self,
        column: &str,
        operator: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RuleDraft {
        let id = self.fresh_id();
        let column_picker = Self::new_picker(options(self.column_options()), column, window, cx);
        let operator_picker = Self::new_picker(
            self.operator_options(),
            &operator_label(operator),
            window,
            cx,
        );
        let default_value = value.to_string();
        let value_input = cx.new(|cx| InputState::new(window, cx).default_value(default_value));
        let column_event = Self::on_pick(&column_picker, window, cx, move |this, picked, cx| {
            this.with_rule(id, |rule| rule.column = picked);
            cx.notify();
        });
        let operator_event = Self::on_pick(&operator_picker, window, cx, move |this, label, cx| {
            let op = OPERATORS
                .iter()
                .find(|op| operator_label(op) == label)
                .map(|op| op.to_string())
                .unwrap_or_default();
            this.with_rule(id, |rule| rule.operator = op);
            cx.notify();
        });
        RuleDraft {
            id,
            column: column.to_string(),
            operator: operator.to_string(),
            column_picker,
            operator_picker,
            value: value_input,
            _events: vec![column_event, operator_event],
        }
    }

    fn push_group(
        &mut self,
        conjunction: &str,
        rules: Vec<(String, String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.fresh_id();
        let mut drafts = Vec::new();
        for (column, operator, value) in &rules {
            drafts.push(self.new_rule(column, operator, value, window, cx));
        }
        if drafts.is_empty() {
            drafts.push(self.new_rule("", "=", "", window, cx));
        }
        self.groups.push(GroupDraft {
            id,
            conjunction: conjunction.to_string(),
            rules: drafts,
        });
        self.options_dirty = true;
    }

    fn new_join(
        &mut self,
        join_type: &str,
        table: &str,
        source: &str,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.fresh_id();
        let table_picker = Self::new_picker(options(self.table_names.clone()), table, window, cx);
        let source_picker = Self::new_picker(options(self.columns.clone()), source, window, cx);
        let target_picker = Self::new_picker(self.joined_options(table), target, window, cx);
        let table_event = Self::on_pick(&table_picker, window, cx, move |this, picked, cx| {
            // Re-selecting the same table (a refresh of the list) changes nothing.
            let changed = this
                .joins
                .iter()
                .any(|join| join.id == id && join.table != picked);
            if !changed {
                return;
            }
            this.with_join(id, |join| {
                join.table = picked.clone();
                join.target.clear();
            });
            this.load_joined(picked, cx);
        });
        let source_event = Self::on_pick(&source_picker, window, cx, move |this, picked, cx| {
            this.with_join(id, |join| join.source = picked);
            cx.notify();
        });
        let target_event = Self::on_pick(&target_picker, window, cx, move |this, picked, cx| {
            this.with_join(id, |join| join.target = picked);
            cx.notify();
        });
        self.joins.push(JoinDraft {
            id,
            join_type: join_type.to_string(),
            table: table.to_string(),
            source: source.to_string(),
            target: target.to_string(),
            table_picker,
            source_picker,
            target_picker,
            _events: vec![table_event, source_event, target_event],
        });
        self.options_dirty = true;
    }

    /// Pushes the current option lists into every picker and restores each
    /// picker's selection from its draft.
    fn refresh_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let column_items = options(self.column_options());
        for group in &self.groups {
            for rule in &group.rules {
                let items = column_items.clone();
                let selected = SharedString::from(rule.column.clone());
                rule.column_picker.update(cx, |picker, cx| {
                    picker.set_items(items, window, cx);
                    picker.set_selected_value(&selected, window, cx);
                });
            }
        }
        let table_items = options(self.table_names.clone());
        for join in &self.joins {
            let table_selected = SharedString::from(join.table.clone());
            let table_items = table_items.clone();
            join.table_picker.update(cx, |picker, cx| {
                picker.set_items(table_items, window, cx);
                picker.set_selected_value(&table_selected, window, cx);
            });
            let source_items = options(self.columns.clone());
            let source_selected = SharedString::from(join.source.clone());
            join.source_picker.update(cx, |picker, cx| {
                picker.set_items(source_items, window, cx);
                picker.set_selected_value(&source_selected, window, cx);
            });
            let target_items = self.joined_options(&join.table);
            let target_selected = SharedString::from(join.target.clone());
            join.target_picker.update(cx, |picker, cx| {
                picker.set_items(target_items, window, cx);
                picker.set_selected_value(&target_selected, window, cx);
            });
        }
        let sort_items = self.sort_options();
        let sort_selected = if self.sort_column.is_empty() {
            SharedString::from(i18n::t("filterBuilder.sortPlaceholder"))
        } else {
            SharedString::from(self.sort_column.clone())
        };
        self.sort_picker.update(cx, |picker, cx| {
            picker.set_items(sort_items, window, cx);
            picker.set_selected_value(&sort_selected, window, cx);
        });
    }

    /// Loads the tables that can be joined in this schema.
    fn load_tables(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let connection_id = self.connection_id.clone();
        let schema = self.schema.clone();
        let table = self.table.clone();
        run_backend(
            cx,
            backend,
            move |backend| async move {
                service::schema_tables(&backend, &connection_id, &schema).await
            },
            move |this, reply, cx| {
                this.table_names = reply["rows"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| row["table_name"].as_str())
                            .filter(|name| *name != table)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                this.options_dirty = true;
                cx.notify();
            },
        );
    }

    /// Loads the column names of a joined table, once.
    fn load_joined(&mut self, table: String, cx: &mut Context<Self>) {
        if table.is_empty() || self.joined.contains_key(&table) {
            self.options_dirty = true;
            cx.notify();
            return;
        }
        let backend = self.backend.clone();
        let connection_id = self.connection_id.clone();
        let schema = self.schema.clone();
        let target = table.clone();
        run_backend(
            cx,
            backend,
            move |backend| async move {
                service::schema_columns(&backend, &connection_id, &schema, &target).await
            },
            move |this, reply, cx| {
                let names = columns_from_reply(&reply)
                    .into_iter()
                    .map(|column| column.column_name)
                    .collect();
                this.joined.insert(table, names);
                this.options_dirty = true;
                cx.notify();
            },
        );
    }

    fn add_rule(&mut self, group_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let rule = self.new_rule("", "=", "", window, cx);
        self.with_group(group_id, |group| group.rules.push(rule));
        self.options_dirty = true;
        cx.notify();
    }

    fn delete_rule(
        &mut self,
        group_id: u64,
        rule_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A group always keeps one rule row, so a fresh one is made only when
        // the last rule is removed.
        let now_empty = self
            .groups
            .iter()
            .find(|group| group.id == group_id)
            .map(|group| group.rules.len() <= 1)
            .unwrap_or(false);
        let replacement = now_empty.then(|| self.new_rule("", "=", "", window, cx));
        self.with_group(group_id, |group| {
            group.rules.retain(|rule| rule.id != rule_id);
            if let Some(rule) = replacement {
                group.rules.push(rule);
            }
        });
        self.options_dirty = true;
        cx.notify();
    }

    fn add_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_group("AND", Vec::new(), window, cx);
        cx.notify();
    }

    fn delete_group(&mut self, group_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.groups.retain(|group| group.id != group_id);
        if self.groups.is_empty() {
            self.push_group("AND", Vec::new(), window, cx);
        }
        self.options_dirty = true;
        cx.notify();
    }

    fn add_join(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.columns.first().cloned().unwrap_or_default();
        self.new_join("LEFT JOIN", "", &source, "", window, cx);
        cx.notify();
    }

    fn delete_join(&mut self, join_id: u64, cx: &mut Context<Self>) {
        self.joins.retain(|join| join.id != join_id);
        self.options_dirty = true;
        cx.notify();
    }

    fn clear_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.outer = "AND".to_string();
        self.groups.clear();
        self.joins.clear();
        self.sort_column.clear();
        self.sort_descending = false;
        self.push_group("AND", Vec::new(), window, cx);
        self.options_dirty = true;
        cx.notify();
    }

    /// Collects the drafts into a [`FilterState`] and hands it to the tab.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let groups: Vec<FilterGroup> = self
            .groups
            .iter()
            .filter_map(|group| {
                let rules: Vec<FilterRule> = group
                    .rules
                    .iter()
                    .filter(|rule| !rule.column.is_empty())
                    .map(|rule| FilterRule {
                        id: format!("r{}", rule.id),
                        column: rule.column.clone(),
                        operator: rule.operator.clone(),
                        value: if is_null_operator(&rule.operator) {
                            String::new()
                        } else {
                            rule.value.read(cx).value().to_string()
                        },
                    })
                    .collect();
                (!rules.is_empty()).then(|| FilterGroup {
                    id: format!("g{}", group.id),
                    conjunction: group.conjunction.clone(),
                    rules,
                })
            })
            .collect();
        let joins: Vec<JoinConfig> = self
            .joins
            .iter()
            .filter(|join| !join.table.is_empty() && !join.target.is_empty())
            .map(|join| JoinConfig {
                id: format!("j{}", join.id),
                join_type: join.join_type.clone(),
                schema: self.schema.clone(),
                table: join.table.clone(),
                source_column: join.source.clone(),
                target_column: join.target.clone(),
            })
            .collect();
        let sort = (!self.sort_column.is_empty()).then(|| SortOrder {
            column: self.sort_column.clone(),
            descending: self.sort_descending,
        });
        let state = FilterState {
            groups,
            outer: self.outer.clone(),
            joins,
            sort,
        };
        let app = self.app.clone();
        let tab_id = self.tab_id;
        let _ = app.update(cx, |view, cx| view.apply_filter_state(tab_id, state, cx));
        window.close_dialog(cx);
    }

    fn render_rule(&self, group_id: u64, rule: &RuleDraft, cx: &mut Context<Self>) -> AnyElement {
        let rule_id = rule.id;
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .w(px(220.))
                    .flex_shrink_0()
                    .child(Select::new(&rule.column_picker).small()),
            )
            .child(
                div()
                    .w(px(150.))
                    .flex_shrink_0()
                    .child(Select::new(&rule.operator_picker).small()),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&rule.value)
                        .small()
                        .disabled(is_null_operator(&rule.operator)),
                ),
            )
            .child(
                Button::new(("rule-delete", rule_id))
                    .ghost()
                    .xsmall()
                    .label(i18n::t("filterBuilder.deleteRule"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.delete_rule(group_id, rule_id, window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut root = v_flex().gap_3().child(
            h_flex()
                .gap_2()
                .items_center()
                .child(field_label(i18n::t("filterBuilder.match"), cx))
                .child(
                    Button::new("filter-outer")
                        .outline()
                        .small()
                        .label(if self.outer == "AND" {
                            i18n::t("filterBuilder.matchAll")
                        } else {
                            i18n::t("filterBuilder.matchAny")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.outer = toggle_conjunction(&this.outer);
                            cx.notify();
                        })),
                )
                .child(field_label(i18n::t("filterBuilder.ofFollowingGroups"), cx)),
        );

        for (ix, group) in self.groups.iter().enumerate() {
            let group_id = group.id;
            let mut block = v_flex().gap_2().p_2().border_1().rounded_md().child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().primary)
                            .child(i18n::tv(
                                "filterBuilder.groupTitle",
                                &[("n", (ix + 1).to_string())],
                            )),
                    )
                    .child(field_label(i18n::t("filterBuilder.rulesConnectVia"), cx))
                    .child(
                        Button::new(("group-conjunction", group_id))
                            .outline()
                            .small()
                            .label(if group.conjunction == "AND" {
                                i18n::t("filterBuilder.andAll")
                            } else {
                                i18n::t("filterBuilder.orAny")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.with_group(group_id, |group| {
                                    group.conjunction = toggle_conjunction(&group.conjunction)
                                });
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(("group-delete", group_id))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("filterBuilder.deleteGroup"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.delete_group(group_id, window, cx)
                            })),
                    ),
            );
            for rule in &group.rules {
                block = block.child(self.render_rule(group_id, rule, cx));
            }
            block = block.child(
                div().child(
                    Button::new(("rule-add", group_id))
                        .ghost()
                        .xsmall()
                        .label(i18n::t("filterBuilder.addRule"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.add_rule(group_id, window, cx)
                        })),
                ),
            );
            root = root.child(block);
        }

        root.child(
            h_flex().child(
                Button::new("group-add")
                    .outline()
                    .small()
                    .label(i18n::t("filterBuilder.addGroup"))
                    .on_click(cx.listener(|this, _, window, cx| this.add_group(window, cx))),
            ),
        )
        .into_any_element()
    }

    fn render_sorts(&self, cx: &mut Context<Self>) -> AnyElement {
        let no_sort = self.sort_column.is_empty();
        v_flex()
            .gap_3()
            .p_3()
            .border_1()
            .rounded_md()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(i18n::t("filterBuilder.sortTitle")),
            )
            .child(field_label(i18n::t("filterBuilder.sortColumn"), cx))
            .child(Select::new(&self.sort_picker).small())
            .child(field_label(i18n::t("filterBuilder.direction"), cx))
            .child(
                h_flex().child(
                    Button::new("sort-direction")
                        .outline()
                        .small()
                        .label(if self.sort_descending {
                            i18n::t("filterBuilder.descending")
                        } else {
                            i18n::t("filterBuilder.ascending")
                        })
                        .disabled(no_sort)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sort_descending = !this.sort_descending;
                            cx.notify();
                        })),
                ),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("sort-clear")
                        .ghost()
                        .small()
                        .label(i18n::t("filterBuilder.clearSort"))
                        .disabled(no_sort)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sort_column.clear();
                            this.sort_descending = false;
                            this.options_dirty = true;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_join(&self, join: &JoinDraft, cx: &mut Context<Self>) -> AnyElement {
        let join_id = join.id;
        v_flex()
            .gap_2()
            .p_2()
            .border_1()
            .rounded_md()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new(("join-type", join_id))
                            .outline()
                            .small()
                            .label(join.join_type.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.with_join(join_id, |join| {
                                    join.join_type = next_join_type(&join.join_type)
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(200.))
                            .flex_shrink_0()
                            .child(Select::new(&join.table_picker).small()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(("join-delete", join_id))
                            .ghost()
                            .xsmall()
                            .label(i18n::t("filterBuilder.deleteJoin"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.delete_join(join_id, cx)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(field_label(i18n::t("filterBuilder.on"), cx))
                    .child(
                        div()
                            .w(px(180.))
                            .flex_shrink_0()
                            .child(Select::new(&join.source_picker).small()),
                    )
                    .child(field_label("=".to_string(), cx))
                    .child(
                        div()
                            .w(px(180.))
                            .flex_shrink_0()
                            .child(Select::new(&join.target_picker).small()),
                    ),
            )
            .into_any_element()
    }

    fn render_joins(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut root = v_flex().gap_3().child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(i18n::t("filterBuilder.joinsHelp")),
                )
                .child(
                    Button::new("join-add")
                        .outline()
                        .small()
                        .label(i18n::t("filterBuilder.addJoin"))
                        .on_click(cx.listener(|this, _, window, cx| this.add_join(window, cx))),
                ),
        );
        if self.joins.is_empty() {
            root = root.child(
                div()
                    .py_4()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(i18n::t("filterBuilder.noJoins")),
            );
        }
        for join in &self.joins {
            root = root.child(self.render_join(join, cx));
        }
        root.into_any_element()
    }
}

impl Render for FilterForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.options_dirty {
            self.options_dirty = false;
            self.refresh_pickers(window, cx);
        }
        let body = match self.tab {
            Tab::Filters => self.render_filters(cx),
            Tab::Sorts => self.render_sorts(cx),
            Tab::Joins => self.render_joins(cx),
        };
        let filters_count = self
            .groups
            .iter()
            .filter(|group| group.rules.iter().any(|rule| !rule.column.is_empty()))
            .count();
        let tabs = h_flex()
            .gap_1()
            .child(tab_button(
                "filter-tab-filters",
                if filters_count > 0 {
                    format!("{} ({filters_count})", i18n::t("filterBuilder.filters"))
                } else {
                    i18n::t("filterBuilder.filters")
                },
                Tab::Filters,
                self.tab == Tab::Filters,
                cx,
            ))
            .child(tab_button(
                "filter-tab-sorts",
                i18n::t("filterBuilder.sort"),
                Tab::Sorts,
                self.tab == Tab::Sorts,
                cx,
            ))
            .child(tab_button(
                "filter-tab-joins",
                if self.joins.is_empty() {
                    i18n::t("filterBuilder.tableJoins")
                } else {
                    format!(
                        "{} ({})",
                        i18n::t("filterBuilder.tableJoins"),
                        self.joins.len()
                    )
                },
                Tab::Joins,
                self.tab == Tab::Joins,
                cx,
            ));

        let footer = h_flex()
            .justify_between()
            .child(
                Button::new("filter-clear")
                    .ghost()
                    .label(i18n::t("filterBuilder.clearAll"))
                    .on_click(cx.listener(|this, _, window, cx| this.clear_all(window, cx))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("filter-cancel")
                            .ghost()
                            .label(i18n::t("common.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("filter-apply")
                            .primary()
                            .label(i18n::t("filterBuilder.applyFiltersSort"))
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    ),
            );

        v_flex()
            .gap_3()
            .w_full()
            .child(tabs)
            .child(
                div()
                    .id("filter-body")
                    .max_h(px(460.))
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .child(footer)
    }
}

impl FilterForm {
    fn new(
        app: WeakEntity<AppView>,
        tab_id: u64,
        backend: Arc<Backend>,
        seed: FilterSeed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sort_picker = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let placeholder = i18n::t("filterBuilder.sortPlaceholder");
        let sort_event = Self::on_pick(&sort_picker, window, cx, move |this, picked, cx| {
            this.sort_column = if picked == placeholder {
                String::new()
            } else {
                picked
            };
            cx.notify();
        });
        let mut form = Self {
            app,
            tab_id,
            backend,
            connection_id: seed.connection_id,
            driver: seed.driver,
            schema: seed.schema,
            table: seed.table,
            columns: seed.columns,
            table_names: Vec::new(),
            joined: seed.joined,
            tab: Tab::Filters,
            outer: seed.state.outer.clone(),
            groups: Vec::new(),
            joins: Vec::new(),
            sort_column: seed
                .state
                .sort
                .as_ref()
                .map(|sort| sort.column.clone())
                .unwrap_or_default(),
            sort_descending: seed
                .state
                .sort
                .as_ref()
                .map(|sort| sort.descending)
                .unwrap_or(false),
            sort_picker,
            _sort_event: sort_event,
            next_id: 0,
            options_dirty: true,
        };
        if form.outer.is_empty() {
            form.outer = "AND".to_string();
        }
        for join in &seed.state.joins {
            form.new_join(
                &join.join_type,
                &join.table,
                &join.source_column,
                &join.target_column,
                window,
                cx,
            );
        }
        if seed.state.groups.is_empty() {
            form.push_group("AND", Vec::new(), window, cx);
        }
        for group in &seed.state.groups {
            let rules = group
                .rules
                .iter()
                .map(|rule| {
                    (
                        rule.column.clone(),
                        rule.operator.clone(),
                        rule.value.clone(),
                    )
                })
                .collect();
            form.push_group(&group.conjunction, rules, window, cx);
        }
        let missing: Vec<String> = seed
            .state
            .joins
            .iter()
            .map(|join| join.table.clone())
            .filter(|table| !table.is_empty() && !form.joined.contains_key(table))
            .collect();
        for table in missing {
            form.load_joined(table, cx);
        }
        form.load_tables(cx);
        form
    }
}

impl AppView {
    /// Opens the filter builder for a table tab.
    pub fn open_filter_dialog(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let seed = match self
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &tab.body)
        {
            Some(TabBody::Table(view)) => {
                let sort = view.grid.read(cx).delegate().sort.clone();
                FilterSeed {
                    connection_id: view.connection_id.clone(),
                    driver: view.driver,
                    schema: view.schema.clone(),
                    table: view.table.clone(),
                    columns: view
                        .columns
                        .iter()
                        .map(|column| column.column_name.clone())
                        .collect(),
                    state: FilterState {
                        groups: view.filter_groups.clone(),
                        outer: view.filter_outer.clone(),
                        joins: view.joins.clone(),
                        sort,
                    },
                    joined: view
                        .joined_columns
                        .iter()
                        .map(|(table, columns)| {
                            (
                                table.clone(),
                                columns
                                    .iter()
                                    .map(|column| column.column_name.clone())
                                    .collect(),
                            )
                        })
                        .collect(),
                }
            }
            _ => return,
        };
        if seed.columns.is_empty() {
            return;
        }
        let backend = self.backend.clone();
        let app = cx.weak_entity();
        let title = i18n::t("filterBuilder.title");
        let form = cx.new(|cx| FilterForm::new(app, tab_id, backend, seed, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(720.))
                .child(form.clone())
        });
    }

    /// Stores the filter, joins and sort chosen in the dialog and reloads the
    /// first page. Staged edits block the change, as paging does.
    pub fn apply_filter_state(&mut self, tab_id: u64, state: FilterState, cx: &mut Context<Self>) {
        if self.block_on_pending_edits(tab_id, cx) {
            return;
        }
        let Some(TabBody::Table(view)) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        else {
            return;
        };
        view.filter_groups = state.groups;
        view.filter_outer = state.outer;
        view.joins = state.joins;
        view.page = 0;
        let sort = state.sort;
        view.grid.update(cx, |grid, cx| {
            grid.delegate_mut().sort = sort;
            grid.refresh(cx);
        });
        self.load_table(tab_id, cx);
    }
}
