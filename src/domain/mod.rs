//! Pure application logic shared by the UI: SQL dialects, safe SQL builders,
//! value formatting, connection-string parsers, profiles and workspace records.
//! Nothing in here touches the GPU or a live database session.

pub mod benchmark;
pub mod data_profile;
pub mod multi_env;
pub mod palette;
