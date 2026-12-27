//! Database access: one session per connection profile across five engines
//! (PostgreSQL, MySQL/MariaDB, DuckDB, MongoDB, Redis), plus the JSON-backed
//! profile/preference store and the service layer the UI calls into.

pub mod backup;
pub mod diagnose;
pub mod native_ops;
