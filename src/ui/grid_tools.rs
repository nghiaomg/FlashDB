//! The bar above a grid that acts on the screen only: which columns show, and
//! the text each column's values must contain. It runs no query. A table tab
//! filters the rows of the page it has loaded, and a result filters its rows.

use crate::i18n;
use crate::ui;
use crate::ui::grid::RowsDelegate;
use crate::ui::numbers;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::*;

/// The bar for one grid, with an input for each column filter.
pub struct GridTools {
    grid: Entity<TableState<RowsDelegate>>,
    /// One input per column filter, in the order the filters were added.
    filters: Vec<ColumnInput>,
}

/// A column filter's input, and the subscription that sends its text to the grid.
struct ColumnInput {
    column: String,
    input: Entity<InputState>,
    _events: Subscription,
}

impl GridTools {
    pub fn new(grid: Entity<TableState<RowsDelegate>>) -> Self {
        Self {
            grid,
            filters: Vec::new(),
        }
    }

    /// Shows every column and drops every filter, for a new result.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.filters.clear();
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().reset_columns();
            grid.refresh(cx);
        });
        cx.notify();
    }

    fn toggle_column(&mut self, column: &str, cx: &mut Context<Self>) {
        let hidden = self.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.toggle_hidden(column);
            let hidden = delegate.is_hidden(column);
            grid.refresh(cx);
            hidden
        });
        // A hidden column's filter went with it, so its input goes too.
        if hidden {
            self.filters.retain(|filter| filter.column != column);
        }
        cx.notify();
    }

    fn show_all_columns(&mut self, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().show_all_columns();
            grid.refresh(cx);
        });
        cx.notify();
    }

    fn add_filter(&mut self, column: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.filters.iter().any(|filter| filter.column == column) {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::t("grid.filterPlaceholder")));
        let grid = self.grid.clone();
        let filtered = column.clone();
        let events = cx.subscribe_in(
            &input,
            window,
            move |_, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    grid.update(cx, |grid, cx| {
                        grid.delegate_mut().set_column_filter(&filtered, text);
                        grid.refresh(cx);
                    });
                }
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.filters.push(ColumnInput {
            column,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn remove_filter(&mut self, column: &str, cx: &mut Context<Self>) {
        self.filters.retain(|filter| filter.column != column);
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().remove_column_filter(column);
            grid.refresh(cx);
        });
        cx.notify();
    }

    fn toggle_match(&mut self, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            let any = !delegate.any_column;
            delegate.set_any_column(any);
            grid.refresh(cx);
        });
        cx.notify();
    }
}

impl Render for GridTools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (all, visible, hidden, any_column, shown_rows, total_rows) = {
            let table = self.grid.read(cx);
            let delegate = table.delegate();
            (
                delegate.all_fields.clone(),
                delegate.fields.clone(),
                delegate.hidden.clone(),
                delegate.any_column,
                delegate.rows.len(),
                delegate.source.len(),
            )
        };
        if all.is_empty() {
            return div().into_any_element();
        }
        let (muted, border) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.border)
        };
        // A column that already has a filter is not offered again.
        let candidates: Vec<String> = visible
            .iter()
            .map(|field| field.name.clone())
            .filter(|name| !self.filters.iter().any(|filter| &filter.column == name))
            .collect();
        let hidden_count = hidden.len();
        let view = cx.entity();

        let columns = {
            let view = view.clone();
            Button::new("grid-columns")
                .ghost()
                .small()
                .icon(ui::icon(IconName::EyeOff))
                .label(i18n::t("grid.columns"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    // The grid keeps one column on screen, so the last one cannot be hidden.
                    let shown_count = all
                        .iter()
                        .filter(|field| !hidden.contains(&field.name))
                        .count();
                    for field in &all {
                        let name = field.name.clone();
                        let toggled = name.clone();
                        let shown = !hidden.contains(&name);
                        let last_shown = shown && shown_count <= 1;
                        menu = menu.item(
                            ui::menu_item(&view, name, move |this, _, cx| {
                                this.toggle_column(&toggled, cx)
                            })
                            .checked(shown)
                            .disabled(last_shown),
                        );
                    }
                    if !hidden.is_empty() {
                        menu = menu.separator().item(ui::menu_item(
                            &view,
                            i18n::t("grid.showAll"),
                            move |this, _, cx| this.show_all_columns(cx),
                        ));
                    }
                    menu
                })
        };

        let add_filter = {
            let view = view.clone();
            Button::new("grid-filter-add")
                .ghost()
                .small()
                .icon(ui::icon(IconName::ListFilter))
                .label(i18n::t("grid.addFilter"))
                .disabled(candidates.is_empty())
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for name in &candidates {
                        let added = name.clone();
                        menu = menu.item(ui::menu_item(
                            &view,
                            name.clone(),
                            move |this, window, cx| this.add_filter(added.clone(), window, cx),
                        ));
                    }
                    menu
                })
        };

        let chips: Vec<AnyElement> = self
            .filters
            .iter()
            .enumerate()
            .map(|(index, filter)| {
                let column = filter.column.clone();
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(filter.column.clone()),
                    )
                    .child(div().w(px(160.)).child(Input::new(&filter.input).small()))
                    .child(
                        Button::new(("grid-filter-remove", index))
                            .ghost()
                            .xsmall()
                            .icon(ui::icon(IconName::X))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.remove_filter(&column, cx)),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let mut bar = h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(border)
            .child(columns)
            .child(add_filter)
            .children(chips);
        // With one filter there is nothing to combine, so the choice is not shown.
        if self.filters.len() > 1 {
            let label = if any_column {
                "grid.matchAny"
            } else {
                "grid.matchAll"
            };
            bar = bar.child(
                Button::new("grid-match")
                    .ghost()
                    .small()
                    .label(i18n::t(label))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_match(cx))),
            );
        }
        if hidden_count > 0 {
            bar = bar.child(div().text_xs().text_color(muted).child(i18n::tv(
                "grid.hiddenCount",
                &[("count", hidden_count.to_string())],
            )));
        }
        if shown_rows != total_rows {
            bar = bar.child(
                div()
                    .flex_1()
                    .text_right()
                    .text_xs()
                    .text_color(muted)
                    .child(i18n::tv(
                        "grid.shownRows",
                        &[
                            ("shown", numbers::count_text(shown_rows as i64)),
                            ("total", numbers::count_text(total_rows as i64)),
                        ],
                    )),
            );
        }
        bar.into_any_element()
    }
}
