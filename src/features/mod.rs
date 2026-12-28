//! One folder per feature, holding its views and its logic. What two or more
//! features need lives in `core` or `ui`.

pub mod activity;
pub mod admin;
pub mod analyze;
pub mod chat;
pub mod cli;
pub mod connections;
pub mod debugger;
pub mod export;
pub mod mcp;
pub mod mongo;
pub mod query;
pub mod schema;
pub mod settings;
pub mod table;
pub mod transfer;
pub mod update;
