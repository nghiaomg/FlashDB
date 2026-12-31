//! The chat mode: asking in plain words, with the model running SQL, MongoDB or
//! Redis commands through cards the user can see and approve.

use crate::app::{AppView, Mode, backend_runtime, run_backend};
use crate::core::llm::llm_client;
use crate::core::llm::{Config, Message, Reply, TOOL};
use crate::core::model::ai_access::AiAccess;
use crate::core::model::conversation::{Conversation, Item, Query, State, recent_turns};
use crate::core::model::driver::Driver;
use crate::core::model::workspace::now_millis;
use crate::core::security::secrets::Secrets;
use crate::core::service::{self, Backend};
use crate::core::snapshot;
use crate::core::storage::prefs;
use crate::features::chat::commands::{only_reads, refusal, unasked};
use crate::features::chat::context_panel::{TableDetail, TableKey};
use crate::features::chat::outline;
use crate::features::chat::prompt::{
    change_report, mongo_prompt, redis_prompt, report, shown_to_model, system_prompt, with_notes,
};
use crate::features::query::chart_view::{ChartChoice, ChatCard};
use crate::i18n;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;
use tokio::sync::{mpsc, oneshot};

/// Replies with scripts that may follow one question without the user.
const MAX_STEPS: usize = 12;
const KEPT_CHATS: usize = 50;
/// Rows of a result kept for its card: what the preview and the chart draw.
const KEPT_ROWS: usize = 1000;
const SCHEMA_TABLES: usize = 500;
const RUN_KEY: &str = "chat";

pub struct ChatState {
    /// Saved conversations, newest first.
    pub history: Vec<Conversation>,
    pub current: Conversation,
    pub input: Entity<TextareaState>,
    /// The search box of the model menu, and whether that menu is open.
    pub model_search: Entity<InputState>,
    pub model_menu_open: bool,
    /// The search box of the context panel's table list.
    pub table_search: Entity<InputState>,
    /// The search box over the saved conversations.
    pub history_search: Entity<InputState>,
    /// The conversation being renamed; its new title is typed in `rename_input`.
    pub renaming: Option<String>,
    pub rename_input: Entity<InputState>,
    /// The index of the question being edited: sending replaces it and what followed.
    pub editing: Option<usize>,
    /// Whether the context panel on the right is shown.
    pub panel_open: bool,
    /// The panel's table list: what each table holds, once it is opened.
    pub table_details: HashMap<TableKey, TableDetail>,
    pub expanded_table: Option<TableKey>,
    /// The tables pinned per connection, each as "schema.table".
    pub pinned: HashMap<String, Vec<String>>,
    /// Where each result card sits in the conversation, for the panel to jump to.
    anchors: RefCell<HashMap<ChatCard, ScrollAnchor>>,
    pub scroll: ScrollHandle,
    pub config: Config,
    pub access: AiAccess,
    pub share_rows: bool,
    /// The reply being received, while a request is in flight.
    pub streaming: Option<String>,
    pub error: Option<String>,
    stop: Option<oneshot::Sender<()>>,
    /// Bumped on stop, so that late results are dropped.
    turn: u64,
    pub(crate) steps: usize,
    /// The result cards showing a chart.
    pub charts: HashMap<ChatCard, ChartChoice>,
}

impl ChatState {
    pub fn new(
        store: &crate::core::storage::store::Store,
        window: &mut Window,
        cx: &mut Context<AppView>,
    ) -> (Self, Subscription) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(i18n::t("chat.placeholder"))
        });
        let events = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.send_chat(window, cx);
            }
        });
        let model_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::t("chat.searchModels")));
        // Typing narrows the list; Enter takes the first model it leaves.
        let search_events = cx.subscribe_in(
            &model_search,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.choose_first_chat_model(window, cx),
                _ => {}
            },
        );
        let table_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::t("chat.searchTables")));
        let table_events =
            cx.subscribe_in(&table_search, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
        let history_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::t("chat.searchHistory")));
        let history_events = cx.subscribe_in(
            &history_search,
            window,
            |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let rename_events = cx.subscribe_in(
            &rename_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.commit_rename(cx);
                }
            },
        );
        let state = Self {
            history: prefs::chats(store),
            current: Conversation::default(),
            input,
            model_search,
            model_menu_open: false,
            table_search,
            history_search,
            renaming: None,
            rename_input,
            editing: None,
            panel_open: !prefs::flag(store, "preferences.chatPanelHidden"),
            scroll: ScrollHandle::new(),
            config: prefs::llm(store),
            access: prefs::chat_access(store),
            share_rows: prefs::flag(store, "preferences.chatShareRows"),
            streaming: None,
            error: None,
            stop: None,
            turn: 0,
            steps: 0,
            charts: HashMap::new(),
            table_details: HashMap::new(),
            expanded_table: None,
            pinned: prefs::pinned_tables(store),
            anchors: RefCell::new(HashMap::new()),
        };
        (
            state,
            Subscription::join(
                Subscription::join(Subscription::join(events, search_events), table_events),
                Subscription::join(history_events, rename_events),
            ),
        )
    }

    /// The scroll anchor of a result card; the same anchor is returned each time.
    pub fn anchor(&self, card: &ChatCard) -> ScrollAnchor {
        self.anchors
            .borrow_mut()
            .entry(card.clone())
            .or_insert_with(|| ScrollAnchor::for_handle(self.scroll.clone()))
            .clone()
    }

    pub fn is_busy(&self) -> bool {
        self.streaming.is_some()
            || self
                .current
                .open_queries()
                .iter()
                .any(|q| q.state == State::Running)
    }
}

impl AppView {
    pub(crate) fn chat_secrets(&self) -> Secrets {
        Secrets::collect(
            self.profiles.iter().map(|profile| &profile.config),
            &self.chat.config.api_key,
        )
    }

    fn save_chat(&mut self) {
        let current = &self.chat.current;
        if current.items.is_empty() {
            return;
        }
        match self.chat.history.iter_mut().find(|c| c.id == current.id) {
            Some(saved) => *saved = current.clone(),
            None => self.chat.history.insert(0, current.clone()),
        }
        self.chat.history.truncate(KEPT_CHATS);
        prefs::set_chats(&self.backend.store, &self.chat.history);
    }

    pub fn set_access(&mut self, access: AiAccess, cx: &mut Context<Self>) {
        self.chat.access = access;
        prefs::set_chat_access(&self.backend.store, access);
        cx.notify();
    }

    /// The models the composer's menu lists: the presets, and the one in use
    /// first when it is not among them (typed in Settings).
    pub fn chat_models(&self) -> Vec<String> {
        let current = self.chat.config.model().to_string();
        let mut models: Vec<String> = crate::core::llm::MODELS
            .iter()
            .map(|m| m.to_string())
            .collect();
        if !models.contains(&current) {
            models.insert(0, current);
        }
        models
    }

    /// Shows a storage warning, such as the keychain being unavailable, in the status line.
    fn warn_storage_notice(&mut self) {
        if let Some(text) = prefs::take_storage_notice() {
            self.set_status(text);
        }
    }

    /// Makes `model` the chat's model and closes the model menu.
    pub fn set_chat_model(&mut self, model: String, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.config.model = model;
        prefs::set_llm(&self.backend.store, &self.chat.config);
        self.warn_storage_notice();
        self.set_model_menu_open(false, window, cx);
    }

    /// The model the search box names: the first one it leaves. When it leaves
    /// none, the text as typed, which may be a model id the list does not have.
    fn choose_first_chat_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.chat.model_search.read(cx).value().trim().to_string();
        let found = crate::core::llm::matching_models(&self.chat_models(), &query);
        match found.into_iter().next() {
            Some(model) => self.set_chat_model(model, window, cx),
            None if !query.is_empty() => self.set_chat_model(query, window, cx),
            None => {}
        }
    }

    /// Shows or hides the context panel on the right, and keeps the choice.
    pub fn toggle_chat_panel(&mut self, cx: &mut Context<Self>) {
        self.chat.panel_open = !self.chat.panel_open;
        prefs::set_flag(
            &self.backend.store,
            "preferences.chatPanelHidden",
            !self.chat.panel_open,
        );
        cx.notify();
    }

    /// Puts text in the composer, for the user to read and send.
    pub fn fill_chat_input(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
    }

    /// Pins a table to the top of its connection's list, or unpins it.
    pub fn toggle_pinned_table(
        &mut self,
        connection_id: &str,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let pins = self
            .chat
            .pinned
            .entry(connection_id.to_string())
            .or_default();
        match pins.iter().position(|pin| *pin == name) {
            Some(index) => {
                pins.remove(index);
            }
            None => pins.push(name),
        }
        prefs::set_pinned_tables(&self.backend.store, &self.chat.pinned);
        cx.notify();
    }

    /// Opens a table in the panel, showing its columns, or closes it again.
    pub fn toggle_table(&mut self, key: TableKey, cx: &mut Context<Self>) {
        if self.chat.expanded_table.as_ref() == Some(&key) {
            self.chat.expanded_table = None;
        } else {
            self.chat.expanded_table = Some(key.clone());
            self.load_table_detail(key, cx);
        }
        cx.notify();
    }

    /// Reads a table's columns and primary key, once.
    fn load_table_detail(&mut self, key: TableKey, cx: &mut Context<Self>) {
        let detail = self.chat.table_details.entry(key.clone()).or_default();
        if detail.loaded || detail.loading {
            return;
        }
        detail.loading = true;
        let (connection_id, schema, table) = key.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let columns =
                    service::schema_columns(&backend, &connection_id, &schema, &table).await;
                let keys =
                    service::schema_primary_keys(&backend, &connection_id, &schema, &table).await;
                json!({ "columns": columns, "keys": keys })
            },
            move |this: &mut Self, reply: Value, cx| {
                let detail = this.chat.table_details.entry(key).or_default();
                detail.loading = false;
                let columns = &reply["columns"];
                if columns["ok"].as_bool() == Some(true) {
                    detail.columns = columns["rows"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| {
                            let text = |field: &str| row[field].as_str().unwrap_or("").to_string();
                            (text("column_name"), text("data_type"))
                        })
                        .collect();
                    detail.primary_key = reply["keys"]["rows"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|row| row.as_str().or_else(|| row["column_name"].as_str()))
                        .map(str::to_string)
                        .collect();
                    detail.loaded = true;
                } else {
                    detail.error = Some(columns["error"].as_str().unwrap_or("").to_string());
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Runs a read-only query of this conversation again, from the context panel.
    /// The card then shows the new result. A script that writes is not run here,
    /// and nothing is sent to the model: the conversation stays as it was.
    pub fn rerun_chat_query(&mut self, id: &str, cx: &mut Context<Self>) {
        let connection_id = self.chat.current.connection_id.clone();
        if !self.connected.contains(&connection_id) || self.chat.is_busy() {
            return;
        }
        let driver = self.table_driver(&connection_id);
        let Some(query) = self.chat.current.query_mut(id) else {
            return;
        };
        if !matches!(query.state, State::Done | State::Failed)
            || !only_reads(driver, &query.sql)
            || refusal(driver, &query.sql).is_some()
        {
            return;
        }
        query.state = State::Running;
        let sql = query.sql.clone();
        self.dispatch_chat_query(id.to_string(), connection_id, sql, false, false, cx);
        self.chat_changed(cx);
    }

    pub fn set_model_menu_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.model_menu_open = open;
        if !open {
            // Opening it again starts from the full list.
            self.chat
                .model_search
                .update(cx, |search, cx| search.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Makes `effort` the chat's effort and closes the model menu; empty leaves
    /// the choice to the model.
    pub fn set_chat_effort(&mut self, effort: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.config.effort = effort.to_string();
        prefs::set_llm(&self.backend.store, &self.chat.config);
        self.warn_storage_notice();
        self.set_model_menu_open(false, window, cx);
    }

    pub fn set_share_rows(&mut self, on: bool, cx: &mut Context<Self>) {
        self.chat.share_rows = on;
        prefs::set_flag(&self.backend.store, "preferences.chatShareRows", on);
        cx.notify();
    }

    pub fn clear_chats(&mut self, cx: &mut Context<Self>) {
        self.stop_chat(cx);
        self.chat.current = Conversation::default();
        self.chat.history.clear();
        prefs::set_chats(&self.backend.store, &self.chat.history);
        cx.notify();
    }

    fn chat_changed(&mut self, cx: &mut Context<Self>) {
        self.save_chat();
        self.chat.scroll.scroll_to_bottom();
        cx.notify();
    }

    pub fn stop_chat(&mut self, cx: &mut Context<Self>) {
        let was_busy = self.chat.is_busy();
        self.chat.turn += 1;
        if let Some(stop) = self.chat.stop.take() {
            let _ = stop.send(());
        }
        if let Some(text) = self.chat.streaming.take()
            && !text.is_empty()
        {
            self.chat.current.items.push(Item::Assistant {
                text,
                queries: Vec::new(),
                blocks: Vec::new(),
            });
        }
        if was_busy {
            run_backend(
                cx,
                self.backend.clone(),
                |backend| async move { service::query_cancel(&backend, RUN_KEY).await },
                |_: &mut Self, _, _| {},
            );
            self.chat.current.decline_waiting();
            self.chat_changed(cx);
        }
    }

    /// Puts a question back in the box to be sent again in place of the one it was.
    pub fn edit_question(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.is_busy() {
            return;
        }
        let Some(Item::User(text)) = self.chat.current.items.get(index).cloned() else {
            return;
        };
        self.chat.editing = Some(index);
        self.chat
            .input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.chat
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.editing = None;
        self.chat
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    /// Asks again for the answer to the last question, in place of the answer shown.
    pub fn regenerate(&mut self, cx: &mut Context<Self>) {
        if self.chat.is_busy() {
            return;
        }
        if matches!(self.chat.current.items.last(), Some(Item::Assistant { .. })) {
            self.chat.current.items.pop();
        }
        if !matches!(self.chat.current.items.last(), Some(Item::User(_))) {
            return;
        }
        self.chat.steps = 0;
        self.request_reply(cx);
    }

    pub fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.history.iter().find(|c| c.id == id) else {
            return;
        };
        let title = chat.title.clone();
        self.chat.renaming = Some(id.to_string());
        self.chat
            .rename_input
            .update(cx, |input, cx| input.set_value(title, window, cx));
        self.chat
            .rename_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Saves the typed title. An empty one keeps the old title.
    pub fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.chat.renaming.take() else {
            return;
        };
        let title = self.chat.rename_input.read(cx).value().trim().to_string();
        if !title.is_empty() {
            let open = std::iter::once(&mut self.chat.current);
            for chat in self.chat.history.iter_mut().chain(open) {
                if chat.id == id {
                    chat.title = title.clone();
                }
            }
            prefs::set_chats(&self.backend.store, &self.chat.history);
        }
        cx.notify();
    }

    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_chat(cx);
        if self.chat.editing.take().is_some() {
            self.chat
                .input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.chat.current = Conversation::default();
        self.chat.error = None;
        self.chat
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn open_chat(&mut self, id: &str, cx: &mut Context<Self>) {
        self.stop_chat(cx);
        self.chat.editing = None;
        if let Some(found) = self.chat.history.iter().find(|c| c.id == id) {
            self.chat.current = found.clone();
            self.chat.error = None;
            // Continue on the connection the conversation is about.
            if self.connected.contains(&found.connection_id) {
                self.active_connection = Some(found.connection_id.clone());
            }
            self.chat_changed(cx);
        }
    }

    pub fn delete_chat(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chat.current.id == id {
            self.stop_chat(cx);
            self.chat.current = Conversation::default();
        }
        self.chat.history.retain(|c| c.id != id);
        prefs::set_chats(&self.backend.store, &self.chat.history);
        cx.notify();
    }

    /// The connection the next message is about.
    pub fn chat_connection(&self) -> Option<String> {
        if self.chat.current.items.is_empty() {
            self.active_connection.clone()
        } else {
            Some(self.chat.current.connection_id.clone())
        }
    }

    /// A click on a connection in the chat sidebar. A conversation stays with
    /// its database, so another database starts a new one.
    pub fn choose_chat_connection(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.chat_connection().as_deref() != Some(id.as_str()) {
            self.new_chat(window, cx);
        }
        if self.connected.contains(&id) {
            self.active_connection = Some(id);
            self.follow_active_connection(cx);
            cx.notify();
        } else {
            self.connect(id, cx);
        }
    }

    pub fn send_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat.input.read(cx).value().trim().to_string();
        if text.is_empty() || self.chat.is_busy() {
            return;
        }
        let problem = if !self.chat.config.is_ready() {
            Some("chat.needsSetup")
        } else {
            match self.chat_connection() {
                Some(id) if !self.connected.contains(&id) => Some("chat.needsConnection"),
                Some(_) => None,
                None => Some("chat.needsConnection"),
            }
        };
        if let Some(key) = problem {
            self.chat.error = Some(i18n::t(key));
            cx.notify();
            return;
        }
        // Replacing the first question empties the chat but keeps its id.
        if let Some(index) = self.chat.editing.take() {
            self.chat.current.items.truncate(index);
            if index == 0 {
                self.chat.current.title.clear();
            }
        }
        if self.chat.current.id.is_empty() {
            self.chat.current.id = format!("chat-{}", now_millis());
        }
        if self.chat.current.items.is_empty() {
            self.chat.current.connection_id = self.chat_connection().unwrap_or_default();
        }
        self.chat
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.chat.current.push_user(&text);
        self.chat.steps = 0;
        self.request_reply(cx);
    }

    /// Asks the model to continue the conversation.
    pub fn request_reply(&mut self, cx: &mut Context<Self>) {
        self.chat.error = None;
        self.chat.streaming = Some(String::new());
        self.chat.turn += 1;
        let turn = self.chat.turn;
        let (stop, stopped) = oneshot::channel();
        self.chat.stop = Some(stop);
        let (sender, mut pieces) = mpsc::unbounded_channel();
        let backend = self.backend.clone();
        let config = self.chat.config.clone();
        let secrets = self.chat_secrets();
        let messages = redacted(recent_turns(self.chat.current.messages()), &secrets);
        let connection_id = self.chat.current.connection_id.clone();
        let driver = self.table_driver(&connection_id);
        let database = self
            .profile(&connection_id)
            .map(|profile| profile.config.database.trim().to_string())
            .unwrap_or_default();
        let notes = self
            .profile(&connection_id)
            .map(|profile| profile.notes.clone())
            .unwrap_or_default();
        let mut system = self.chat.current.system.clone();
        let request = backend_runtime().spawn(async move {
            let work = async {
                if system.is_empty() {
                    system = instructions(&backend, &connection_id, driver, &database).await?;
                }
                let sent = secrets.redact(&with_notes(&system, &notes));
                let reply = llm_client::stream(&config, &sent, &messages, sender).await?;
                Ok::<_, String>((system, reply))
            };
            tokio::select! {
                reply = work => Some(reply),
                _ = stopped => None,
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(piece) = pieces.recv().await {
                let _ = this.update(cx, |this, cx| {
                    if this.chat.turn != turn {
                        return;
                    }
                    if let Some(text) = &mut this.chat.streaming {
                        text.push_str(&piece);
                        this.chat.scroll.scroll_to_bottom();
                        cx.notify();
                    }
                });
            }
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                if this.chat.turn != turn {
                    return;
                }
                match outcome {
                    Ok(Some(reply)) => {
                        let reply = reply.map(|(system, reply)| {
                            this.chat.current.system = system;
                            reply
                        });
                        this.receive_reply(reply, cx)
                    }
                    Ok(None) => {}
                    Err(error) => this.receive_reply(Err(error.to_string()), cx),
                }
            });
        })
        .detach();
        self.chat_changed(cx);
    }

    pub(crate) fn receive_reply(&mut self, reply: Result<Reply, String>, cx: &mut Context<Self>) {
        let partial = self.chat.streaming.take().unwrap_or_default();
        self.chat.stop = None;
        match reply {
            Ok(mut reply) => {
                self.chat.current.usage.add(reply.usage);
                if reply.truncated {
                    reply
                        .text
                        .push_str(&format!("\n\n_{}_", i18n::t("chat.truncated")));
                }
                // A cut off or refused reply holds no script to run, and is
                // not replayed as the model sent it.
                if reply.refused {
                    self.chat.error = Some(i18n::t("chat.refused"));
                }
                let (calls, blocks) = if reply.truncated || reply.refused {
                    (Vec::new(), Vec::new())
                } else {
                    (reply.calls(), reply.blocks())
                };
                let driver = self.table_driver(&self.chat.current.connection_id);
                let queries = calls
                    .into_iter()
                    .map(|call| {
                        let sql = call.argument("sql");
                        let refused = if sql.trim().is_empty() {
                            Some(format!("Call {TOOL} with a non-empty `sql` string."))
                        } else {
                            refusal(driver, &sql).map(str::to_string)
                        };
                        Query {
                            purpose: call.argument("purpose"),
                            state: match &refused {
                                Some(_) => State::Failed,
                                None => State::Waiting,
                            },
                            report: refused.unwrap_or_default(),
                            sql,
                            id: call.id,
                            ..Query::default()
                        }
                    })
                    .collect();
                self.chat.current.items.push(Item::Assistant {
                    text: reply.text,
                    queries,
                    blocks,
                });
                self.advance_chat(cx);
            }
            Err(error) => {
                if !partial.is_empty() {
                    self.chat.current.items.push(Item::Assistant {
                        text: partial,
                        queries: Vec::new(),
                        blocks: Vec::new(),
                    });
                }
                self.chat.error = Some(error);
                self.chat_changed(cx);
            }
        }
    }

    /// Runs what may run unasked; once every script has an outcome, hands the
    /// outcomes back to the model.
    fn advance_chat(&mut self, cx: &mut Context<Self>) {
        let queries = self.chat.current.open_queries();
        if queries.is_empty() || queries.iter().any(|q| q.state == State::Running) {
            return self.chat_changed(cx);
        }
        if let Some(next) = queries.iter().find(|q| q.state == State::Waiting) {
            let driver = self.table_driver(&self.chat.current.connection_id);
            if let Some(approved) = unasked(self.chat.access, driver, &next.sql) {
                let id = next.id.clone();
                return self.run_chat_query(&id, approved, cx);
            }
            return self.chat_changed(cx);
        }
        // A declined script ends the turn: the user says what to do instead.
        if queries.iter().any(|q| q.state == State::Declined) {
            return self.chat_changed(cx);
        }
        self.chat.steps += 1;
        if self.chat.steps >= MAX_STEPS {
            self.chat.error = Some(i18n::t("chat.tooManySteps"));
            return self.chat_changed(cx);
        }
        self.request_reply(cx);
    }

    /// `approved` is false for a script the user has not seen, which the
    /// database then runs without the right to write.
    pub fn run_chat_query(&mut self, id: &str, approved: bool, cx: &mut Context<Self>) {
        let connection_id = self.chat.current.connection_id.clone();
        if !self.connected.contains(&connection_id) {
            self.chat.error = Some(i18n::t("chat.needsConnection"));
            cx.notify();
            return;
        }
        if self.chat.is_busy() {
            return;
        }
        let driver = self.table_driver(&connection_id);
        let Some(query) = self.chat.current.query_mut(id) else {
            return;
        };
        if query.state != State::Waiting {
            return;
        }
        if let Some(why) = refusal(driver, &query.sql) {
            query.state = State::Failed;
            query.report = why.to_string();
            return self.advance_chat(cx);
        }
        query.state = State::Running;
        let sql = query.sql.clone();
        self.dispatch_chat_query(id.to_string(), connection_id, sql, approved, true, cx);
        self.chat_changed(cx);
    }

    /// Sends one script to the database; its reply lands on the query `id`.
    /// `advance` moves the conversation on afterwards, which a run again must not.
    fn dispatch_chat_query(
        &mut self,
        id: String,
        connection_id: String,
        sql: String,
        approved: bool,
        advance: bool,
        cx: &mut Context<Self>,
    ) {
        let turn = self.chat.turn;
        let started = Instant::now();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let mut reply = if approved {
                    // Row backups and the dry run belong to the query tab. An AI
                    // write would skip both, so it waits while backups are on.
                    let writes =
                        !super::commands::only_reads(driver_of(&backend, &connection_id), &sql);
                    if writes
                        && crate::core::storage::prefs::flag(&backend.store, service::backup::FLAG)
                    {
                        return serde_json::json!({
                            "ok": false,
                            "error": "Backup before run is on, so the AI cannot change rows here. Run the statement from a query tab, or turn the setting off."
                        });
                    }
                    service::run_cancellable(&backend, RUN_KEY, &connection_id, &sql, false).await
                } else {
                    service::read_only_cancellable(&backend, RUN_KEY, &connection_id, &sql).await
                };
                if reply["ok"].as_bool() != Some(true) {
                    let refused = service::statement_error(&backend, &connection_id, &sql).await;
                    reply["refused"] = json!(refused);
                }
                reply["accounts"] = json!(service::account_names(&backend, &connection_id).await);
                reply
            },
            move |this: &mut Self, reply, cx| {
                if this.chat.turn == turn {
                    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    if let Some(query) = this.chat.current.query_mut(&id) {
                        query.elapsed_ms = elapsed;
                    }
                    if advance {
                        this.finish_chat_query(&id, &reply, cx);
                    } else {
                        this.store_chat_reply(&id, &reply);
                        this.chat_changed(cx);
                    }
                }
            },
        );
    }

    pub(crate) fn finish_chat_query(&mut self, id: &str, reply: &Value, cx: &mut Context<Self>) {
        self.store_chat_reply(id, reply);
        self.advance_chat(cx);
    }

    /// Puts a script's reply on its card, without moving the conversation on.
    fn store_chat_reply(&mut self, id: &str, reply: &Value) {
        let share_rows = self.chat.share_rows;
        let mut secrets = self.chat_secrets();
        secrets.add_accounts(
            reply["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_string)),
        );
        let driver = self.table_driver(&self.chat.current.connection_id);
        let Some(query) = self.chat.current.query_mut(id) else {
            return;
        };
        if reply["ok"].as_bool() == Some(true) {
            query.columns = reply["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|field| field["name"].as_str().map(str::to_string))
                .collect();
            let rows: Vec<_> = reply["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row.as_object().cloned())
                .collect();
            query.row_count = reply["rowCount"].as_u64().unwrap_or(0);
            // The user sees the rows as they are; the model a masked copy.
            let shown = shown_to_model(
                driver,
                &query.sql,
                &query.columns,
                &rows,
                &secrets,
                share_rows,
            );
            query.report = if !driver.is_sql() && !shown.share && !only_reads(driver, &query.sql) {
                change_report(&shown.rows)
            } else {
                report(&shown.columns, &shown.rows, query.row_count, shown.share)
            };
            query.had_rows = !rows.is_empty();
            query.rows = rows.into_iter().take(KEPT_ROWS).collect();
            query.state = State::Done;
        } else {
            let error = reply["error"].as_str().unwrap_or("").to_string();
            // Server errors can quote row values and account names.
            let refused = reply["refused"].as_str();
            query.report = format!("Failed: {}", secrets.error(driver, &error, refused));
            query.rows.clear();
            query.columns = vec![error];
            query.state = State::Failed;
        }
    }

    pub fn decline_chat_query(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(query) = self.chat.current.query_mut(id)
            && query.state == State::Waiting
        {
            query.state = State::Declined;
            self.advance_chat(cx);
        }
    }

    pub fn open_in_classic(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let connection_id = self.chat.current.connection_id.clone();
        self.set_mode(Mode::Classic, window, cx);
        self.new_query_tab_on(connection_id, Some(sql), window, cx);
    }
}

/// The instructions for a conversation about one database, with the names in it.
/// The driver of a connection, or PostgreSQL when it is no longer saved.
fn driver_of(backend: &Backend, connection_id: &str) -> Driver {
    crate::core::storage::prefs::connections(&backend.store)
        .iter()
        .find(|profile| profile.config.id == service::connection_of(connection_id))
        .map(|profile| profile.config.driver)
        .unwrap_or(Driver::Postgres)
}

async fn instructions(
    backend: &Backend,
    connection_id: &str,
    driver: Driver,
    database: &str,
) -> Result<String, String> {
    Ok(match driver {
        Driver::MongoDb => {
            // The driver's own default when the profile names none.
            let database = if database.is_empty() {
                "test"
            } else {
                database
            };
            mongo_prompt(&outline::mongo(backend, connection_id, database).await?)
        }
        Driver::Redis => {
            let database = database.trim_start_matches("db").parse().unwrap_or(0);
            redis_prompt(&outline::redis(backend, connection_id, database).await?)
        }
        _ => {
            let schema = snapshot::load(backend, connection_id, driver, SCHEMA_TABLES).await?;
            system_prompt(&format!("{driver:?}"), &schema)
        }
    })
}

/// Cuts secrets out of what the user typed and what scripts reported. The
/// model's own turns go back untouched: it was never given one.
fn redacted(messages: Vec<Message>, secrets: &Secrets) -> Vec<Message> {
    messages
        .into_iter()
        .map(|message| match message {
            Message::User(text) => Message::User(secrets.redact(&text)),
            Message::ToolResults(results) => Message::ToolResults(
                results
                    .into_iter()
                    .map(|(id, report)| (id, secrets.redact(&report)))
                    .collect(),
            ),
            assistant => assistant,
        })
        .collect()
}
