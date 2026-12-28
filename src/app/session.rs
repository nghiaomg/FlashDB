//! The open tabs and the active connection, saved as they change and put back
//! the next time the app starts.

use crate::app::{AppView, Mode, TabBody};
use crate::core::engine::mongo::split_json_statements;
use crate::core::engine::redis_driver::split_redis_commands;
use crate::core::model::activity::holds_password;
use crate::core::model::driver::Driver;
use crate::core::model::session::{SavedSession, SavedTab};
use crate::core::sql::split::split_sql_statements;
use crate::core::storage::prefs;
use crate::i18n::t;
use gpui_kit::*;
use std::time::Duration;

/// How long changes collect before the file is written.
const SETTLE: Duration = Duration::from_millis(700);

/// Stands where a statement with a password stood. No server knows it, so a
/// script that lost a statement does not run on as if it were whole.
const NOT_SAVED: &str = "PASSWORD_NOT_SAVED";

/// `script` as it may be written to disk: a password typed into it is not.
/// Each statement that spells one out gives way to a note; the others stay.
fn without_passwords(driver: Driver, script: &str) -> String {
    if !holds_password(script) {
        return script.to_string();
    }
    let why = t("session.passwordNotSaved");
    let note = match driver {
        Driver::Redis => format!("# {why}\n{NOT_SAVED}"),
        // A command is JSON, which has no comments.
        Driver::MongoDb => NOT_SAVED.to_string(),
        _ => format!("/* {why} */\n{NOT_SAVED}"),
    };
    let statements = match driver {
        Driver::Redis => split_redis_commands(script),
        Driver::MongoDb => split_json_statements(script),
        _ => split_sql_statements(driver, script),
    };
    // Between statements stand comments, which may spell one out too.
    let between = |text: &str| -> String {
        text.split_inclusive('\n')
            .filter(|line| !holds_password(line))
            .collect()
    };
    let mut saved = String::new();
    let mut rest = script;
    for statement in statements {
        let Some(at) = rest.find(&statement) else {
            return note;
        };
        saved += &between(&rest[..at]);
        saved += match holds_password(&statement) {
            true => &note,
            false => &statement,
        };
        rest = &rest[at + statement.len()..];
    }
    saved + &between(rest)
}

impl AppView {
    fn snapshot(&self, cx: &App) -> SavedSession {
        let mut session = SavedSession {
            connection: self.active_connection.clone(),
            ..SavedSession::default()
        };
        for tab in &self.tabs {
            let saved = match &tab.body {
                TabBody::Query(query) => {
                    let driver = self
                        .profile(&query.connection_id)
                        .map_or(Driver::Postgres, |profile| profile.config.driver);
                    SavedTab::Query {
                        connection: query.connection_id.clone(),
                        sql: without_passwords(driver, &query.editor_text(cx)),
                    }
                }
                TabBody::Table(view) => SavedTab::Table {
                    connection: view.connection_id.clone(),
                    schema: view.schema.clone(),
                    table: view.table.clone(),
                },
                TabBody::ErDiagram(diagram) => SavedTab::Diagram {
                    connection: diagram.connection_id.clone(),
                },
                TabBody::Diagnostics(_) | TabBody::Debugger(_) => continue,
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
                SavedTab::Diagram { connection } => self.add_er_tab(connection, cx),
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

    /// Fills the table and diagram tabs of a connection that has just come up.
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
        let diagrams: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| {
                matches!(&tab.body, TabBody::ErDiagram(er) if er.connection_id == connection_id)
            })
            .map(|tab| tab.id)
            .collect();
        for id in diagrams {
            self.load_er_tab(id, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui_kit brings a `test` macro of its own.
    use super::{Driver, NOT_SAVED, split_redis_commands, split_sql_statements, without_passwords};

    #[test]
    fn only_the_statements_with_a_password_are_left_out() {
        let note = |driver| without_passwords(driver, "AUTH 'hunter2'");
        let script = "-- report\nSELECT * FROM a;\nALTER USER b PASSWORD 'hunter2';\nSELECT 2;\n";
        let saved = without_passwords(Driver::Postgres, script);
        assert!(!saved.contains("hunter2"), "{saved}");
        assert!(
            saved.starts_with("-- report\nSELECT * FROM a;\n"),
            "{saved}"
        );
        assert!(
            saved.ends_with("PASSWORD_NOT_SAVED;\nSELECT 2;\n"),
            "{saved}"
        );
        // The note alone runs nothing but the marker, which fails.
        let left = split_sql_statements(Driver::Postgres, &note(Driver::Postgres));
        assert!(left.iter().all(|one| one.ends_with(NOT_SAVED)), "{left:?}");

        let commands = "GET a\nAUTH hunter2\n# AUTH hunter2\nHSET u pass hunter2\nGET b\n";
        let saved = without_passwords(Driver::Redis, commands);
        assert!(!saved.contains("hunter2"), "{saved}");
        assert!(
            saved.contains("GET a\n") && saved.contains("GET b\n"),
            "{saved}"
        );
        assert_eq!(
            split_redis_commands(&saved),
            ["GET a", NOT_SAVED, NOT_SAVED, "GET b"]
        );

        let commands = r#"{"operation":"find","collection":"a","database":"d"};
{"createUser":"a","pwd":"hunter2"}"#;
        let saved = without_passwords(Driver::MongoDb, commands);
        assert!(!saved.contains("hunter2"), "{saved}");
        assert!(saved.contains(r#""operation":"find""#), "{saved}");

        // A column of that name is no password.
        let plain = "SELECT password FROM users; SELECT 'x'";
        assert_eq!(without_passwords(Driver::Postgres, plain), plain);
    }
}
