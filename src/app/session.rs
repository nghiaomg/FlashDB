//! The open tabs and the active connection, saved as they change and put back
//! the next time the app starts.

use crate::app::{AppView, Mode, TabBody};
use crate::core::model::activity::holds_password;
use crate::core::model::session::{SavedSession, SavedTab};
use crate::core::storage::prefs;
use gpui_kit::*;
use std::time::Duration;

/// How long changes collect before the file is written.
const SETTLE: Duration = Duration::from_millis(700);

impl AppView {
    fn snapshot(&self, cx: &App) -> SavedSession {
        let mut session = SavedSession {
            connection: self.active_connection.clone(),
            ..SavedSession::default()
        };
        for tab in &self.tabs {
            let saved = match &tab.body {
                TabBody::Query(query) => {
                    let sql = query.editor_text(cx);
                    SavedTab::Query {
                        connection: query.connection_id.clone(),
                        // A password typed into a script is not written down.
                        sql: if holds_password(&sql) {
                            String::new()
                        } else {
                            sql
                        },
                    }
                }
                TabBody::Table(view) => SavedTab::Table {
                    connection: view.connection_id.clone(),
                    schema: view.schema.clone(),
                    table: view.table.clone(),
                },
                TabBody::Diagnostics(_) => continue,
            };
            if self.active_tab == Some(tab.id) {
                session.active = Some(session.tabs.len());
            }
            session.tabs.push(saved);
        }
        session
    }

    pub(super) fn save_session(&mut self, cx: &App) {
        self.session_pending = false;
        // Until the saved connection is up again, it stays the one to restore.
        let mut session = self.snapshot(cx);
        if session.connection.is_none() {
            session.connection = self.reconnecting.clone();
        }
        if session != self.saved_session {
            prefs::set_session(&self.backend.store, &session);
            self.saved_session = session;
        }
    }

    /// Saves soon; called whenever something a session holds may have changed.
    pub(super) fn touch_session(&mut self, cx: &mut Context<Self>) {
        if self.session_pending {
            return;
        }
        self.session_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |this, cx| this.save_session(cx));
        })
        .detach();
    }

    /// Puts back the tabs of the last run and connects to its connection.
    pub(super) fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = prefs::session(&self.backend.store);
        self.saved_session = session.clone();
        let mode = self.mode;
        let mut active = None;
        for (index, tab) in session.tabs.into_iter().enumerate() {
            if self.profile(tab.connection()).is_none() {
                continue;
            }
            match tab {
                SavedTab::Query { connection, sql } => {
                    self.new_query_tab_on(connection, Some(sql), window, cx);
                }
                SavedTab::Table {
                    connection,
                    schema,
                    table,
                } => self.add_table_tab(connection, schema, table, window, cx),
            }
            if session.active == Some(index) {
                active = self.active_tab;
            }
        }
        if active.is_some() {
            self.active_tab = active;
        }
        // Opening tabs switched to the classic view.
        if mode == Mode::Chat {
            self.set_mode(mode, window, cx);
        }
        if let Some(id) = session.connection.filter(|id| self.profile(id).is_some()) {
            self.reconnecting = Some(id.clone());
            self.connect(id, cx);
        }
    }

    /// Fills the table tabs of a connection that has just come up.
    pub(super) fn load_tables_of(&mut self, connection_id: &str, cx: &mut Context<Self>) {
        let tabs: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| {
                matches!(&tab.body, TabBody::Table(view) if view.connection_id == connection_id)
            })
            .map(|tab| tab.id)
            .collect();
        for id in tabs {
            self.load_table(id, cx);
        }
    }
}
