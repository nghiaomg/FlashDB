//! Compass-style tools for one MongoDB collection: documents, schema, indexes,
//! explain and an aggregation builder. Port of `MongoCompassDrawer`,
//! `BsonDocumentEditor`, `MongoExplainVisualizer` and `NoSqlBuilderDialog`.

use crate::app::{AppView, run_backend};
use crate::core::service::{self, Backend};
use crate::features::mongo::mongo_tools::{
    Explain, Field, IndexOptions, SAMPLE_SIZE, STAGES, analyze_explain, analyze_schema,
    build_pipeline, index_flags, index_spec, parse_object,
};
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::sync::Arc;

const PAGE: u64 = 50;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Documents,
    Schema,
    Indexes,
    Explain,
    Aggregate,
    Validation,
}

const LEVELS: [&str; 3] = ["strict", "moderate", "off"];
const ACTIONS: [&str; 2] = ["error", "warn"];

const SECTIONS: [(Section, &str); 6] = [
    (Section::Documents, "mongo.documents"),
    (Section::Schema, "mongo.schema"),
    (Section::Indexes, "mongo.indexes"),
    (Section::Explain, "mongo.explain"),
    (Section::Aggregate, "mongo.aggregate"),
    (Section::Validation, "mongo.validation"),
];

struct StageRow {
    key: u64,
    operator: usize,
    body: Entity<EditorState>,
}

/// The document open in the editor; `id` is `None` for a new one.
struct Editing {
    id: Option<Value>,
    text: Entity<EditorState>,
}

pub struct MongoTools {
    backend: Arc<Backend>,
    connection_id: String,
    database: String,
    collection: String,
    section: Section,
    busy: bool,
    error: Option<String>,
    filter: Entity<InputState>,
    sort: Entity<InputState>,
    documents: Vec<Value>,
    skip: u64,
    editing: Option<Editing>,
    /// What a second click would delete or drop.
    armed: Option<String>,
    fields: Vec<Field>,
    sampled: usize,
    /// (name, key and options, uses since the server started).
    indexes: Vec<(String, String, Option<u64>)>,
    index_keys: Entity<InputState>,
    unique: bool,
    sparse: bool,
    /// Indexes every field instead of the keys typed.
    wildcard: bool,
    ttl: Entity<InputState>,
    /// The validator just read, waiting for a window to show it in.
    loaded_validator: Option<String>,
    validator: Option<Entity<EditorState>>,
    level: usize,
    action: usize,
    saved: bool,
    explain: Option<Explain>,
    stages: Vec<StageRow>,
    results: Vec<Value>,
    next_key: u64,
}

fn line(value: &str, hint: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let (value, hint) = (value.to_string(), hint.to_string());
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(hint)
            .default_value(value)
    })
}

/// A JSON box that is coloured as JavaScript, the shell's own language; its
/// height is set where it is drawn.
fn code_area(value: String, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    cx.new(|cx| {
        EditorState::new(window, cx)
            .language("javascript")
            .default_value(value)
    })
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// A framed block of JSON.
fn code(text: String, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .p_2()
        .rounded_md()
        .bg(cx.theme().muted)
        .font_family(ui::MONO)
        .text_xs()
        .child(text)
}

impl MongoTools {
    fn read(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().to_string()
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message);
        cx.notify();
    }

    /// Runs `commands` in turn on the collection's database and hands over all
    /// replies, or shows the first error.
    fn send(
        &mut self,
        commands: Vec<Value>,
        apply: impl FnOnce(&mut Self, Vec<Vec<Value>>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.armed = None;
        cx.notify();
        let (connection, database) = (self.connection_id.clone(), self.database.clone());
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let mut replies = Vec::new();
                for command in commands {
                    let reply =
                        service::mongo_command(&backend, &connection, &database, command).await;
                    if reply["ok"].as_bool() != Some(true) {
                        return Err(AppView::reply_error(&reply));
                    }
                    replies.push(reply["documents"].as_array().cloned().unwrap_or_default());
                }
                Ok(replies)
            },
            |this: &mut Self, outcome, cx| {
                this.busy = false;
                match outcome {
                    Ok(replies) => apply(this, replies, cx),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        );
    }

    fn filter_and_sort(&mut self, cx: &mut Context<Self>) -> Option<(Value, Value)> {
        let filter = parse_object(&Self::read(&self.filter, cx));
        let sort = parse_object(&Self::read(&self.sort, cx));
        match (filter, sort) {
            (Ok(filter), Ok(sort)) => Some((filter, sort)),
            (Err(error), _) | (_, Err(error)) => {
                self.fail(error, cx);
                None
            }
        }
    }

    fn load_documents(&mut self, cx: &mut Context<Self>) {
        let Some((filter, sort)) = self.filter_and_sort(cx) else {
            return;
        };
        let find = json!({
            "find": self.collection, "filter": filter, "sort": sort,
            "skip": self.skip, "limit": PAGE, "singleBatch": true,
        });
        self.send(
            vec![find],
            |this, mut replies, _| this.documents = replies.pop().unwrap_or_default(),
            cx,
        );
    }

    fn load_schema(&mut self, cx: &mut Context<Self>) {
        let sample = json!({
            "aggregate": self.collection,
            "pipeline": [{ "$sample": { "size": SAMPLE_SIZE } }],
            "cursor": {},
        });
        self.send(
            vec![sample],
            |this, mut replies, _| {
                let documents = replies.pop().unwrap_or_default();
                this.sampled = documents.len();
                this.fields = analyze_schema(&documents);
            },
            cx,
        );
    }

    fn load_indexes(&mut self, cx: &mut Context<Self>) {
        let list = json!({ "listIndexes": self.collection });
        let stats = json!({
            "aggregate": self.collection, "pipeline": [{ "$indexStats": {} }], "cursor": {},
        });
        self.send(
            vec![list, stats],
            |this, replies, _| {
                let [list, stats] = <[Vec<Value>; 2]>::try_from(replies).unwrap_or_default();
                this.indexes = list
                    .iter()
                    .map(|index| {
                        let name = index["name"].as_str().unwrap_or_default().to_string();
                        let uses = stats
                            .iter()
                            .find(|s| s["name"] == index["name"])
                            .and_then(|s| s["accesses"]["ops"].as_u64());
                        let mut key = index["key"].to_string();
                        for flag in index_flags(index) {
                            key += &format!("  · {flag}");
                        }
                        (name, key, uses)
                    })
                    .collect();
            },
            cx,
        );
    }

    fn create_index(&mut self, cx: &mut Context<Self>) {
        let keys = if self.wildcard {
            json!({ "$**": 1 })
        } else {
            match parse_object(&Self::read(&self.index_keys, cx)) {
                Ok(keys) if keys.as_object().is_some_and(|k| !k.is_empty()) => keys,
                Ok(_) => return self.fail(i18n::t("mongo.needKeys"), cx),
                Err(error) => return self.fail(error, cx),
            }
        };
        let ttl = Self::read(&self.ttl, cx);
        let ttl_seconds = match ttl.trim() {
            "" => None,
            text => match text.parse() {
                Ok(seconds) => Some(seconds),
                Err(_) => return self.fail(i18n::t("mongo.badTtl"), cx),
            },
        };
        let options = IndexOptions {
            unique: self.unique,
            sparse: self.sparse,
            ttl_seconds,
        };
        let command = json!({
            "createIndexes": self.collection,
            "indexes": [index_spec(&keys, &options)],
        });
        self.send(vec![command], |this, _, cx| this.load_indexes(cx), cx);
    }

    fn load_validation(&mut self, cx: &mut Context<Self>) {
        let list = json!({ "listCollections": 1, "filter": { "name": self.collection } });
        self.send(
            vec![list],
            |this, mut replies, _| {
                let collections = replies.pop().unwrap_or_default();
                let options = collections
                    .first()
                    .map(|c| c["options"].clone())
                    .unwrap_or_default();
                let chosen = |list: &[&str], name: &str| {
                    list.iter()
                        .position(|item| options[name].as_str() == Some(item))
                        .unwrap_or(0)
                };
                this.level = chosen(&LEVELS, "validationLevel");
                this.action = chosen(&ACTIONS, "validationAction");
                let validator = &options["validator"];
                this.loaded_validator = Some(if validator.is_object() {
                    pretty(validator)
                } else {
                    "{}".to_string()
                });
            },
            cx,
        );
    }

    fn save_validation(&mut self, cx: &mut Context<Self>) {
        let Some(text) = &self.validator else {
            return;
        };
        let validator = match parse_object(&text.read(cx).value()) {
            Ok(validator) => validator,
            Err(error) => return self.fail(error, cx),
        };
        let command = json!({
            "collMod": self.collection,
            "validator": validator,
            "validationLevel": LEVELS[self.level],
            "validationAction": ACTIONS[self.action],
        });
        self.saved = false;
        self.send(vec![command], |this, _, _| this.saved = true, cx);
    }

    fn render_validation(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(validator) = &self.validator else {
            return Vec::new();
        };
        let entity = cx.entity();
        let options = |list: &[&str]| list.iter().map(|item| item.to_string()).collect();
        let bar = h_flex()
            .gap_2()
            .items_center()
            .child("validationLevel")
            .child(ui::chooser(
                "mongo-level",
                LEVELS[self.level].to_string(),
                options(&LEVELS),
                &entity,
                |this: &mut Self, index, _| this.level = index,
            ))
            .child("validationAction")
            .child(ui::chooser(
                "mongo-action",
                ACTIONS[self.action].to_string(),
                options(&ACTIONS),
                &entity,
                |this: &mut Self, index, _| this.action = index,
            ))
            .child(div().flex_1())
            .children(self.saved.then(|| {
                div()
                    .text_color(cx.theme().success)
                    .child(i18n::t("mongo.saved"))
            }))
            .child(
                Button::new("mongo-save-validation")
                    .primary()
                    .small()
                    .label(i18n::t("mongo.save"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.save_validation(cx))),
            );
        vec![
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(i18n::t("mongo.validationHint"))
                .into_any_element(),
            div()
                .font_family(ui::MONO)
                .child(Editor::new(validator).h(px(300.)))
                .into_any_element(),
            bar.into_any_element(),
        ]
    }

    fn run_explain(&mut self, cx: &mut Context<Self>) {
        let Some((filter, sort)) = self.filter_and_sort(cx) else {
            return;
        };
        let command = json!({
            "explain": { "find": self.collection, "filter": filter, "sort": sort },
            "verbosity": "executionStats",
        });
        self.send(
            vec![command],
            |this, replies, _| {
                this.explain = replies.first().and_then(|r| r.first()).map(analyze_explain);
            },
            cx,
        );
    }

    fn add_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.next_key += 1;
        self.stages.push(StageRow {
            key: self.next_key,
            operator: 0,
            body: code_area(STAGES[0].1.to_string(), window, cx),
        });
        cx.notify();
    }

    fn set_stage(&mut self, key: u64, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.stages.iter_mut().find(|row| row.key == key) {
            row.operator = index;
            row.body = code_area(STAGES[index].1.to_string(), window, cx);
        }
        cx.notify();
    }

    fn run_pipeline(&mut self, cx: &mut Context<Self>) {
        let stages: Vec<(&str, String)> = self
            .stages
            .iter()
            .map(|row| {
                (
                    STAGES[row.operator].0,
                    row.body.read(cx).value().to_string(),
                )
            })
            .collect();
        let mut pipeline = match build_pipeline(&stages) {
            Ok(pipeline) => pipeline,
            Err((index, error)) => {
                return self.fail(format!("{} {}: {error}", stages[index].0, index + 1), cx);
            }
        };
        if let Some(list) = pipeline.as_array_mut() {
            list.push(json!({ "$limit": PAGE }));
        }
        let command = json!({
            "aggregate": self.collection, "pipeline": pipeline, "cursor": {},
        });
        self.send(
            vec![command],
            |this, mut replies, _| this.results = replies.pop().unwrap_or_default(),
            cx,
        );
    }

    fn edit(&mut self, document: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) {
        let text = document.map_or_else(|| "{\n  \n}".to_string(), pretty);
        self.editing = Some(Editing {
            id: document.map(|d| d["_id"].clone()),
            text: code_area(text, window, cx),
        });
        self.error = None;
        cx.notify();
    }

    fn save_document(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let document = match parse_object(editing.text.read(cx).value().as_ref()) {
            Ok(document) => document,
            Err(error) => return self.fail(error, cx),
        };
        let command = match &editing.id {
            Some(id) => json!({
                "update": self.collection,
                "updates": [{ "q": { "_id": id }, "u": document }],
            }),
            None => json!({ "insert": self.collection, "documents": [document] }),
        };
        self.send(
            vec![command],
            |this, _, cx| {
                this.editing = None;
                this.load_documents(cx);
            },
            cx,
        );
    }

    /// The first click arms the button, the second runs `command`.
    fn confirm_then(
        &mut self,
        what: String,
        command: Value,
        reload: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        if self.armed.as_ref() != Some(&what) {
            self.armed = Some(what);
            cx.notify();
            return;
        }
        self.send(vec![command], move |this, _, cx| reload(this, cx), cx);
    }

    fn open_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.error = None;
        self.armed = None;
        self.editing = None;
        match section {
            Section::Documents => self.load_documents(cx),
            Section::Schema => self.load_schema(cx),
            Section::Indexes => self.load_indexes(cx),
            Section::Explain => self.run_explain(cx),
            Section::Aggregate => {}
            Section::Validation => {
                self.validator = None;
                self.saved = false;
                self.load_validation(cx);
            }
        }
        cx.notify();
    }

    fn query_bar(&self, cx: &mut Context<Self>) -> Div {
        let section = self.section;
        h_flex()
            .gap_2()
            .child(div().flex_1().child(Input::new(&self.filter).small()))
            .child(div().w(px(220.)).child(Input::new(&self.sort).small()))
            .child(
                Button::new("mongo-run")
                    .primary()
                    .small()
                    .label(i18n::t("mongo.run"))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.skip = 0;
                        this.open_section(section, cx);
                    })),
            )
    }

    fn render_documents(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if let Some(editing) = &self.editing {
            return vec![
                Editor::new(&editing.text).h(px(300.)).into_any_element(),
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("mongo-cancel")
                            .ghost()
                            .small()
                            .label(i18n::t("mongo.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing = None;
                                this.error = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("mongo-save")
                            .primary()
                            .small()
                            .label(i18n::t("mongo.save"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.save_document(cx))),
                    )
                    .into_any_element(),
            ];
        }
        let cards: Vec<AnyElement> = self
            .documents
            .iter()
            .enumerate()
            .map(|(index, document)| {
                let id = document["_id"].clone();
                let what = format!("doc:{id}");
                let armed = self.armed.as_ref() == Some(&what);
                let edited = document.clone();
                let command = json!({
                    "delete": self.collection,
                    "deletes": [{ "q": { "_id": id }, "limit": 1 }],
                });
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(code(pretty(document), cx))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                Button::new(("mongo-edit", index))
                                    .ghost()
                                    .small()
                                    .icon(ui::icon(IconName::Pencil))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.edit(Some(&edited), window, cx)
                                    })),
                            )
                            .child(
                                Button::new(("mongo-delete", index))
                                    .small()
                                    .icon(ui::icon(IconName::Trash))
                                    .with_variant(if armed {
                                        ButtonVariant::Danger
                                    } else {
                                        ButtonVariant::Ghost
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_then(
                                            what.clone(),
                                            command.clone(),
                                            Self::load_documents,
                                            cx,
                                        )
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let pager = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("mongo-insert")
                    .outline()
                    .small()
                    .icon(ui::icon(IconName::Plus))
                    .label(i18n::t("mongo.addDocument"))
                    .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx))),
            )
            .child(div().flex_1())
            .child(div().text_xs().child(format!(
                "{}–{}",
                self.skip + u64::from(!self.documents.is_empty()),
                self.skip + self.documents.len() as u64
            )))
            .child(
                Button::new("mongo-previous")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChevronLeft))
                    .disabled(self.skip == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.skip = this.skip.saturating_sub(PAGE);
                        this.load_documents(cx);
                    })),
            )
            .child(
                Button::new("mongo-next")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChevronRight))
                    .disabled((self.documents.len() as u64) < PAGE)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.skip += PAGE;
                        this.load_documents(cx);
                    })),
            );
        std::iter::once(pager.into_any_element())
            .chain(cards)
            .collect()
    }

    /// One row per field: its types, how often it is present and some values.
    fn render_schema(&self, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mixed = self.fields.iter().filter(|f| f.types.len() > 1).count();
        let summary = h_flex()
            .gap_4()
            .text_sm()
            .text_color(muted)
            .child(i18n::tv(
                "mongo.sampled",
                &[("count", self.sampled.to_string())],
            ))
            .child(i18n::tv(
                "mongo.fieldCount",
                &[("count", self.fields.len().to_string())],
            ))
            .when(mixed > 0, |row| {
                row.child(div().text_color(theme.warning).child(i18n::tv(
                    "mongo.mixedCount",
                    &[("count", mixed.to_string())],
                )))
            });
        let row = || h_flex().gap_3().px_3().items_center();
        let name_cell = || div().w(px(200.)).flex_shrink_0().truncate();
        let type_cell = || h_flex().w(px(210.)).flex_shrink_0().gap_1();
        let presence_cell = || h_flex().w(px(150.)).flex_shrink_0().gap_2().items_center();
        let header = row()
            .h(px(30.))
            .bg(theme.muted)
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(name_cell().child(i18n::t("mongo.field")))
            .child(type_cell().child(i18n::t("mongo.type")))
            .child(presence_cell().child(i18n::t("mongo.presence")))
            .child(div().flex_1().child(i18n::t("mongo.values")));
        let body = self.fields.iter().map(|field| {
            // Embedded fields sit under their parent, shown by their own name.
            let depth = field.path.matches('.').count();
            let name = field.path.rsplit('.').next().unwrap_or_default();
            let total: usize = field.types.values().sum();
            let color = if field.types.len() > 1 {
                theme.warning
            } else {
                theme.foreground
            };
            let chips = field.types.iter().map(|(kind, count)| {
                let label = if field.types.len() > 1 {
                    format!("{kind} {}%", (count * 100 + total / 2) / total.max(1))
                } else {
                    kind.to_string()
                };
                div()
                    .px_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(color)
                    .child(label)
            });
            row()
                .h(px(34.))
                .text_sm()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    name_cell()
                        .pl(px(16. * depth as f32))
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.to_string()),
                )
                .child(type_cell().children(chips))
                .child(
                    presence_cell()
                        .child(
                            div()
                                .w(px(90.))
                                .h(px(6.))
                                .rounded_full()
                                .bg(theme.muted)
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .w(px(0.9 * field.percent as f32))
                                        .bg(theme.primary),
                                ),
                        )
                        .child(format!("{}%", field.percent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(field.samples.join("  ·  ")),
                )
        });
        let table = v_flex()
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(header)
            .children(body);
        vec![summary.into_any_element(), table.into_any_element()]
    }

    fn render_indexes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let mut rows: Vec<AnyElement> = self
            .indexes
            .iter()
            .enumerate()
            .map(|(index, (name, key, uses))| {
                let what = format!("index:{name}");
                let armed = self.armed.as_ref() == Some(&what);
                let command = json!({ "dropIndexes": self.collection, "index": name });
                let primary = name == "_id_";
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .w(px(220.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .font_family(ui::MONO)
                            .text_xs()
                            .child(key.clone()),
                    )
                    .children(uses.map(|uses| {
                        let unused = uses == 0 && !primary;
                        div()
                            .text_color(if unused { cx.theme().warning } else { muted })
                            .child(i18n::tv("mongo.uses", &[("count", uses.to_string())]))
                    }))
                    .child(
                        Button::new(("mongo-drop", index))
                            .small()
                            .icon(ui::icon(IconName::Trash))
                            .with_variant(if armed {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Ghost
                            })
                            .disabled(primary)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_then(
                                    what.clone(),
                                    command.clone(),
                                    Self::load_indexes,
                                    cx,
                                )
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        rows.push(
            h_flex()
                .gap_3()
                .items_center()
                .child(div().flex_1().child(if self.wildcard {
                    div()
                        .font_family(ui::MONO)
                        .text_xs()
                        .child("{ \"$**\": 1 }")
                        .into_any_element()
                } else {
                    Input::new(&self.index_keys).small().into_any_element()
                }))
                .child(div().w(px(130.)).child(Input::new(&self.ttl).small()))
                .child(
                    Checkbox::new("mongo-wildcard")
                        .label("wildcard")
                        .checked(self.wildcard)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.wildcard = *on;
                            cx.notify();
                        })),
                )
                .child(
                    Checkbox::new("mongo-sparse")
                        .label("sparse")
                        .checked(self.sparse)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.sparse = *on;
                            cx.notify();
                        })),
                )
                .child(
                    Checkbox::new("mongo-unique")
                        .label("unique")
                        .checked(self.unique)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.unique = *on;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("mongo-create-index")
                        .outline()
                        .small()
                        .label(i18n::t("mongo.createIndex"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.create_index(cx))),
                )
                .into_any_element(),
        );
        rows
    }

    /// The stage tree, each bar showing the documents the stage passed on.
    fn render_explain(&self, cx: &App) -> Vec<AnyElement> {
        let Some(explain) = &self.explain else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        let stat = |label: &str, value: u64| {
            v_flex()
                .flex_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().text_xs().text_color(muted).child(i18n::t(label)))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value.to_string()),
                )
        };
        let mut rows = vec![
            h_flex()
                .gap_2()
                .child(stat("mongo.returned", explain.returned))
                .child(stat("mongo.keysExamined", explain.keys_examined))
                .child(stat("mongo.docsExamined", explain.docs_examined))
                .child(stat("mongo.millis", explain.millis))
                .into_any_element(),
        ];
        if explain.collection_scan {
            rows.push(
                div()
                    .text_color(cx.theme().warning)
                    .child(i18n::t("mongo.collectionScan"))
                    .into_any_element(),
            );
        }
        let most = explain.stages.iter().map(|s| s.returned).max().unwrap_or(0);
        rows.extend(explain.stages.iter().map(|stage| {
            let width = 320. * stage.returned as f32 / most.max(1) as f32;
            let name = match &stage.index {
                Some(index) => format!("{} · {index}", stage.name),
                None => stage.name.clone(),
            };
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .w(px(260.))
                        .pl(px(16. * stage.depth as f32))
                        .child(name),
                )
                .child(
                    div()
                        .h(px(10.))
                        .w(px(width.max(2.)))
                        .rounded_sm()
                        .bg(cx.theme().primary),
                )
                .child(div().text_color(muted).child(stage.returned.to_string()))
                .into_any_element()
        }));
        rows
    }

    fn render_aggregate(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = self
            .stages
            .iter()
            .map(|row| {
                let (key, operator) = (row.key, row.operator);
                let tools = cx.entity();
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        div().w(px(110.)).child(
                            Button::new(("mongo-stage", key))
                                .outline()
                                .small()
                                .label(STAGES[operator].0)
                                .dropdown_menu(move |menu, _, _| {
                                    STAGES
                                        .iter()
                                        .enumerate()
                                        .fold(menu, |menu, (index, stage)| {
                                            let tools = tools.clone();
                                            menu.item(PopupMenuItem::new(stage.0).on_click(
                                                move |_, window, cx| {
                                                    tools.update(cx, |this, cx| {
                                                        this.set_stage(key, index, window, cx)
                                                    });
                                                },
                                            ))
                                        })
                                }),
                        ),
                    )
                    .child(div().flex_1().child(Editor::new(&row.body).h(px(56.))))
                    .child(
                        Button::new(("mongo-stage-remove", key))
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Trash))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.stages.retain(|r| r.key != key);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        rows.push(
            h_flex()
                .gap_2()
                .child(
                    Button::new("mongo-add-stage")
                        .outline()
                        .small()
                        .icon(ui::icon(IconName::Plus))
                        .label(i18n::t("mongo.addStage"))
                        .on_click(cx.listener(|this, _, window, cx| this.add_stage(window, cx))),
                )
                .child(div().flex_1())
                .child(
                    Button::new("mongo-run-pipeline")
                        .primary()
                        .small()
                        .label(i18n::t("mongo.run"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.run_pipeline(cx))),
                )
                .into_any_element(),
        );
        rows.extend(
            self.results
                .iter()
                .map(|document| code(pretty(document), cx).flex_none().into_any_element()),
        );
        rows
    }
}

impl Render for MongoTools {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.loaded_validator.take() {
            self.validator = Some(code_area(text, window, cx));
        }
        let section = self.section;
        let tabs: Vec<Button> = SECTIONS
            .iter()
            .enumerate()
            .map(|(index, (target, key))| {
                let target = *target;
                Button::new(("mongo-section", index))
                    .ghost()
                    .small()
                    .selected(target == section)
                    .label(i18n::t(key))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_section(target, cx)))
            })
            .collect();
        let rows = match section {
            Section::Documents => self.render_documents(cx),
            Section::Schema => self.render_schema(cx),
            Section::Indexes => self.render_indexes(cx),
            Section::Explain => self.render_explain(cx),
            Section::Aggregate => self.render_aggregate(cx),
            Section::Validation => self.render_validation(cx),
        };
        let queried = matches!(section, Section::Documents | Section::Explain);
        let bar = (queried && self.editing.is_none()).then(|| self.query_bar(cx));
        v_flex()
            .gap_3()
            .child(h_flex().gap_1().children(tabs))
            .children(bar)
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_color(cx.theme().danger).child(error)),
            )
            .child(
                v_flex()
                    .id(("mongo-body", section as usize))
                    .h(px(400.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            )
    }
}

impl AppView {
    /// Opens the tools for a collection.
    pub fn open_mongo_tools(
        &mut self,
        connection_id: String,
        database: String,
        collection: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let title = format!("{database}.{collection}");
        let form = cx.new(|cx| {
            let mut tools = MongoTools {
                backend,
                connection_id,
                database,
                collection,
                section: Section::Documents,
                busy: false,
                error: None,
                filter: line("", "filter: { \"field\": 1 }", window, cx),
                sort: line("", "sort: { \"_id\": -1 }", window, cx),
                documents: Vec::new(),
                skip: 0,
                editing: None,
                armed: None,
                fields: Vec::new(),
                sampled: 0,
                indexes: Vec::new(),
                index_keys: line("", "{ \"field\": 1 }", window, cx),
                unique: false,
                sparse: false,
                wildcard: false,
                ttl: line("", "TTL (s)", window, cx),
                loaded_validator: None,
                validator: None,
                level: 0,
                action: 0,
                saved: false,
                explain: None,
                stages: Vec::new(),
                results: Vec::new(),
                next_key: 0,
            };
            tools.add_stage(window, cx);
            tools.load_documents(cx);
            tools
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .width(px(880.))
                .child(form.clone())
        });
    }
}
