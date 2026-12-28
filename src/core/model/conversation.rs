//! A conversation of the chat mode, as it is saved.

use crate::core::llm::{Message, ToolCall};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum State {
    #[default]
    Waiting,
    Running,
    Done,
    Failed,
    Declined,
}

/// A script the model asked to run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Query {
    pub id: String,
    pub sql: String,
    pub purpose: String,
    pub state: State,
    /// What the model is told about the outcome.
    pub report: String,
    #[serde(default)]
    pub row_count: u64,
    /// How long the last run took, in milliseconds; zero before any run.
    #[serde(default)]
    pub elapsed_ms: u64,
    /// Whether there was a table to show, which a reopened chat no longer has.
    #[serde(default)]
    pub had_rows: bool,
    /// The result, for this session only: it is not written to disk.
    #[serde(skip)]
    pub columns: Vec<String>,
    #[serde(skip)]
    pub rows: Vec<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Item {
    User(String),
    Assistant {
        text: String,
        queries: Vec<Query>,
        /// Anthropic's own form of this reply, to send back as it was.
        #[serde(default)]
        blocks: Vec<Value>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub connection_id: String,
    /// Fixed at the first request: the history sent to the model only grows.
    #[serde(default)]
    pub system: String,
    pub items: Vec<Item>,
}

impl Conversation {
    pub fn push_user(&mut self, text: &str) {
        if self.title.is_empty() {
            let line = text.lines().next().unwrap_or("");
            self.title = line.chars().take(48).collect();
        }
        self.decline_waiting();
        self.items.push(Item::User(text.to_string()));
    }

    /// The scripts of the latest reply.
    pub fn open_queries(&self) -> &[Query] {
        match self.items.last() {
            Some(Item::Assistant { queries, .. }) => queries,
            _ => &[],
        }
    }

    pub fn query_mut(&mut self, id: &str) -> Option<&mut Query> {
        self.items.iter_mut().rev().find_map(|item| match item {
            Item::Assistant { queries, .. } => queries.iter_mut().find(|q| q.id == id),
            Item::User(_) => None,
        })
    }

    /// Scripts still waiting when the user moves on are not run.
    pub fn decline_waiting(&mut self) {
        for item in &mut self.items {
            if let Item::Assistant { queries, .. } = item {
                for query in queries {
                    if matches!(query.state, State::Waiting | State::Running) {
                        query.state = State::Declined;
                    }
                }
            }
        }
    }

    pub fn messages(&self) -> Vec<Message> {
        let mut messages = Vec::new();
        for item in &self.items {
            match item {
                Item::User(text) => messages.push(Message::User(text.clone())),
                Item::Assistant {
                    text,
                    queries,
                    blocks,
                } => {
                    // The APIs refuse a turn with nothing in it.
                    if text.is_empty() && queries.is_empty() {
                        continue;
                    }
                    messages.push(Message::Assistant {
                        text: text.clone(),
                        blocks: blocks.clone(),
                        calls: queries
                            .iter()
                            .map(|q| ToolCall {
                                id: q.id.clone(),
                                arguments: json!({ "sql": q.sql, "purpose": q.purpose })
                                    .to_string(),
                            })
                            .collect(),
                    });
                    if !queries.is_empty() {
                        messages.push(Message::ToolResults(
                            queries
                                .iter()
                                .map(|q| {
                                    let report = match q.state {
                                        State::Done | State::Failed => q.report.clone(),
                                        _ => "The user did not run this script.".to_string(),
                                    };
                                    (q.id.clone(), report)
                                })
                                .collect(),
                        ));
                    }
                }
            }
        }
        messages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(state: State) -> Query {
        Query {
            id: "a".into(),
            sql: "select 1".into(),
            state,
            report: "ran".into(),
            ..Query::default()
        }
    }

    #[test]
    fn every_call_gets_a_result_and_moving_on_declines() {
        let mut chat = Conversation::default();
        chat.push_user("first line\nsecond");
        chat.items.push(Item::Assistant {
            text: "t".into(),
            queries: vec![query(State::Waiting)],
            blocks: Vec::new(),
        });
        chat.push_user("never mind");
        assert_eq!(chat.title, "first line");
        assert_eq!(chat.messages().len(), 4);
        assert_eq!(
            chat.messages()[2],
            Message::ToolResults(vec![(
                "a".into(),
                "The user did not run this script.".into()
            )])
        );
    }
}
