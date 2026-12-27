//! Database access: one session per connection profile across five engines
//! (PostgreSQL, MySQL/MariaDB, DuckDB, MongoDB, Redis), plus the JSON-backed
//! profile/preference store and the service layer the UI calls into.

pub mod backup;
pub mod db;
pub mod diagnose;
pub mod drivers;
pub mod llm_client;
pub mod mongo;
pub mod native_ops;
pub mod prefs;
pub mod redis_driver;
pub mod service;
pub mod snapshot;
pub mod ssh_tunnel;
pub mod store;
pub mod types;
pub mod vault;
