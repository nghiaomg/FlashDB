//! Where a DuckDB database may live.

use std::path::{Component, Path, PathBuf};

pub enum DuckDbTarget {
    Memory,
    File(PathBuf),
}

/// Resolve a DuckDB database target. A full path is taken as it is: it is the
/// user's own file, picked or typed. A relative one stays under the current
/// working directory.
pub fn duckdb_target(database: &str) -> Result<DuckDbTarget, String> {
    let trimmed = database.trim();
    if trimmed.is_empty() || trimmed == ":memory:" || trimmed == ":memory" {
        return Ok(DuckDbTarget::Memory);
    }
    if trimmed.contains('\0') {
        return Err("invalid DuckDB path: NUL byte is not allowed".to_string());
    }
    let path = Path::new(trimmed);
    // On Windows `\dir\file` has a root but is not "absolute".
    if path.is_absolute() || path.has_root() {
        return Ok(DuckDbTarget::File(path.to_path_buf()));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err("invalid DuckDB path: path traversal is not allowed".to_string());
    }
    Ok(DuckDbTarget::File(path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duckdb_target_resolution() {
        assert!(matches!(
            duckdb_target(":memory:").unwrap(),
            DuckDbTarget::Memory
        ));
        assert!(matches!(
            duckdb_target("   ").unwrap(),
            DuckDbTarget::Memory
        ));
        assert!(matches!(
            duckdb_target("data.duckdb").unwrap(),
            DuckDbTarget::File(p) if p == Path::new("data.duckdb")
        ));
        assert!(duckdb_target("../outside.duckdb").is_err());
        assert!(duckdb_target("a\0b").is_err());
        assert!(matches!(
            duckdb_target("/home/me/shop.duckdb").unwrap(),
            DuckDbTarget::File(p) if p == Path::new("/home/me/shop.duckdb")
        ));
        assert!(matches!(
            duckdb_target("reports/q3.duckdb").unwrap(),
            DuckDbTarget::File(p) if p == Path::new("reports/q3.duckdb")
        ));
    }
}
