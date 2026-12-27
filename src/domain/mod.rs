//! Pure application logic shared by the UI: SQL dialects, safe SQL builders,
//! value formatting, connection-string parsers, profiles and workspace records.
//! Nothing in here touches the GPU or a live database session.

pub mod activity;
pub mod backup_file;
pub mod benchmark;
pub mod chart;
pub mod chat;
pub mod connection_hint;
pub mod connection_url;
pub mod data_diff;
pub mod data_profile;
pub mod dialect;
pub mod dry_run;
pub mod er_diagram;
pub mod export;
pub mod format;
pub mod impact;
pub mod import_formats;
pub mod llm;
pub mod masking;
pub mod mongo_tools;
pub mod multi_env;
pub mod palette;
pub mod pg_admin;
pub mod pg_types;
pub mod plan_analyzer;
pub mod profile;
pub mod query_builder;
pub mod query_guard;
pub mod read_only;
pub mod result_stats;
pub mod schema_diff;
pub mod schema_lint;
pub mod secrets;
pub mod seed;
pub mod server_monitor;
pub mod session;
pub mod sql_autocomplete;
pub mod sql_builders;
pub mod sql_format;
pub mod workspace;
