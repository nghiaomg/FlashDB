//! PostgreSQL object form: create a view, function, trigger, sequence, type,
//! schema, database, extension, policy, publication, subscription, tablespace,
//! collation, domain, cast, rule, event trigger, foreign server or table, or a
//! partition. It can also change an existing object's owner or comment, or drop
//! it. Every script opens in a query tab to be read before it runs.

use crate::app::AppView;
use crate::core::sql::pg_objects::{
    CHANGE_FIELDS, Field, Input as FieldInput, Kind, Values, build, change,
};
use crate::i18n;
use crate::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormMode {
    Create,
    Change,
}

/// A text field: one line for names, a growing box for SQL bodies.
enum Text {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

pub(crate) struct ObjectForm {
    app: WeakEntity<AppView>,
    connection_id: String,
    mode: FormMode,
    kind: usize,
    text: BTreeMap<&'static str, Text>,
    /// The option picked for each choice field; unset or stale means the first.
    picked: BTreeMap<&'static str, String>,
    error: Option<String>,
}

/// Every field of every kind and of the change form, one entry per key.
fn all_fields() -> impl Iterator<Item = Field> {
    Kind::ALL
        .iter()
        .flat_map(|kind| kind.fields().iter().copied())
        .chain(CHANGE_FIELDS.iter().copied())
}

fn field_label(key: &str) -> String {
    i18n::t(&format!("pgobj.f.{key}"))
}

fn kind_label(kind: Kind) -> String {
    i18n::t(&format!("pgobj.kind.{}", kind.key()))
}

impl ObjectForm {
    fn fields(&self) -> &'static [Field] {
        match self.mode {
            FormMode::Create => Kind::ALL[self.kind].fields(),
            FormMode::Change => CHANGE_FIELDS,
        }
    }

    /// The option a choice field shows: the one picked, else the first.
    fn choice(&self, key: &str, options: &'static [&'static str]) -> &'static str {
        self.picked
            .get(key)
            .and_then(|picked| options.iter().copied().find(|option| *option == picked))
            .unwrap_or(options[0])
    }

    fn values(&self, cx: &App) -> Values {
        self.fields()
            .iter()
            .map(|field| {
                let value = match field.input {
                    FieldInput::Choice(options) => self.choice(field.key, options).to_string(),
                    _ => match self.text.get(field.key) {
                        Some(Text::Line(input)) => input.read(cx).value().to_string(),
                        Some(Text::Area(area)) => area.read(cx).value().to_string(),
                        None => String::new(),
                    },
                };
                (field.key.to_string(), value)
            })
            .collect()
    }

    /// Fills fields from what the caller already knows, such as the table a
    /// menu was opened on. A key that is not a text field is a choice.
    fn prefill(
        &mut self,
        values: Vec<(&'static str, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (key, value) in values {
            match self.text.get(key) {
                Some(Text::Line(input)) => {
                    input.update(cx, |input, cx| input.set_value(value.as_str(), window, cx))
                }
                Some(Text::Area(area)) => {
                    area.update(cx, |area, cx| area.set_value(value.as_str(), window, cx))
                }
                None => {
                    self.picked.insert(key, value);
                }
            }
        }
    }

    fn set_kind(&mut self, index: usize, cx: &mut Context<Self>) {
        self.kind = index;
        self.error = None;
        cx.notify();
    }

    /// Builds the script and opens it in a query tab. A field that is missing
    /// or wrong keeps the form open and is named in the message.
    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.values(cx);
        let script = match self.mode {
            FormMode::Create => build(Kind::ALL[self.kind], &values),
            FormMode::Change => change(&values),
        };
        match script {
            Ok(script) => {
                let connection = self.connection_id.clone();
                window.close_dialog(cx);
                let _ = self.app.update(cx, |app, cx| {
                    app.new_query_tab_on(connection, Some(script), window, cx);
                });
            }
            Err(key) => {
                self.error = Some(i18n::tv("pgobj.invalid", &[("field", field_label(key))]));
                cx.notify();
            }
        }
    }
}

impl Render for ObjectForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let modes = [
            (FormMode::Create, "pgobj.modeCreate"),
            (FormMode::Change, "pgobj.modeChange"),
        ];
        let mode_buttons = h_flex().gap_1().children(modes.map(|(mode, key)| {
            Button::new(("pgobj-mode", mode as usize))
                .ghost()
                .small()
                .selected(self.mode == mode)
                .label(i18n::t(key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mode = mode;
                    this.error = None;
                    cx.notify();
                }))
        }));
        let kind_picker = (self.mode == FormMode::Create).then(|| {
            ui::chooser(
                "pgobj-kind",
                kind_label(Kind::ALL[self.kind]),
                Kind::ALL.iter().map(|kind| kind_label(*kind)).collect(),
                &entity,
                |this: &mut Self, index, cx| this.set_kind(index, cx),
            )
        });
        let rows: Vec<Div> = self
            .fields()
            .iter()
            .map(|field| {
                let key = field.key;
                let control = match field.input {
                    FieldInput::Choice(options) => ui::chooser(
                        key,
                        self.choice(key, options).to_string(),
                        options.iter().map(|option| option.to_string()).collect(),
                        &entity,
                        move |this: &mut Self, index, _| {
                            this.picked.insert(key, options[index].to_string());
                        },
                    ),
                    _ => match self.text.get(key) {
                        Some(Text::Line(input)) => Input::new(input).small().into_any_element(),
                        Some(Text::Area(area)) => Textarea::new(area).into_any_element(),
                        None => div().into_any_element(),
                    },
                };
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        div()
                            .w(px(150.))
                            .pt_1()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(field_label(key)),
                    )
                    .child(div().flex_1().min_w_0().child(control))
            })
            .collect();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(mode_buttons)
                    .children(kind_picker),
            )
            .child(
                v_flex()
                    .id("pgobj-fields")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            )
            .children(
                self.error
                    .clone()
                    .map(|text| div().text_sm().text_color(cx.theme().danger).child(text)),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("pgobj-open")
                        .primary()
                        .small()
                        .label(i18n::t("pgobj.open"))
                        .on_click(cx.listener(|this, _, window, cx| this.write(window, cx))),
                ),
            )
    }
}

impl AppView {
    /// Opens the object form. `kind` of `Some` starts in create mode with that
    /// kind; `None` starts in change mode. `prefill` fills the named fields.
    pub(crate) fn open_object_form(
        &mut self,
        connection_id: String,
        kind: Option<Kind>,
        prefill: Vec<(&'static str, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = cx.weak_entity();
        let mode = if kind.is_some() {
            FormMode::Create
        } else {
            FormMode::Change
        };
        let kind_index = kind
            .and_then(|kind| Kind::ALL.iter().position(|candidate| *candidate == kind))
            .unwrap_or(0);
        let form = cx.new(|cx| {
            let mut form = ObjectForm {
                app,
                connection_id,
                mode,
                kind: kind_index,
                text: BTreeMap::new(),
                picked: BTreeMap::new(),
                error: None,
            };
            for field in all_fields() {
                match field.input {
                    FieldInput::Choice(options) => {
                        form.picked
                            .entry(field.key)
                            .or_insert_with(|| options[0].to_string());
                    }
                    FieldInput::Text => {
                        form.text.entry(field.key).or_insert_with(|| {
                            Text::Line(cx.new(|cx| {
                                InputState::new(window, cx).placeholder(field_label(field.key))
                            }))
                        });
                    }
                    FieldInput::Long => {
                        form.text.entry(field.key).or_insert_with(|| {
                            Text::Area(cx.new(|cx| {
                                TextareaState::new(window, cx)
                                    .placeholder(field_label(field.key))
                                    .auto_grow(2, 8)
                            }))
                        });
                    }
                }
            }
            form.prefill(prefill, window, cx);
            form
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("pgobj.title"))
                .width(px(640.))
                .child(form.clone())
        });
    }
}
