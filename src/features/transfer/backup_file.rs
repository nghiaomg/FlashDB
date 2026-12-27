//! Backup files: their checksum, the JSON layout used for MongoDB and Redis,
//! and the check run on any backup before it is restored.

use serde_json::{Value, json};

const FORMAT: &str = "flashdb-backup";
/// First line of an SQL backup: the checksum of everything after it.
const SQL_MARK: &str = "-- flashdb-backup crc32=";

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

pub fn seal_sql(script: &str) -> String {
    format!("{SQL_MARK}{:08x}\n{script}", crc32(script.as_bytes()))
}

fn checksum(objects: &[Value]) -> String {
    let text = serde_json::to_string(objects).unwrap_or_default();
    format!("{:08x}", crc32(text.as_bytes()))
}

pub fn snapshot(engine: &str, database: &str, created: i64, objects: Vec<Value>) -> String {
    let file = json!({
        "format": FORMAT,
        "version": 1,
        "engine": engine,
        "database": database,
        "createdAt": created,
        "checksum": checksum(&objects),
        "objects": objects,
    });
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// The engine and objects of a JSON backup, refused when damaged.
pub fn open_snapshot(text: &str) -> Result<(String, Vec<Value>), Problem> {
    let mut file: Value = serde_json::from_str(text).map_err(|_| Problem::Unreadable)?;
    if file["format"] != FORMAT || file["version"] != 1 {
        return Err(Problem::Unreadable);
    }
    let engine = file["engine"].as_str().unwrap_or_default().to_string();
    let Value::Array(objects) = file["objects"].take() else {
        return Err(Problem::Unreadable);
    };
    if file["checksum"].as_str() != Some(checksum(&objects).as_str()) {
        return Err(Problem::Checksum);
    }
    Ok((engine, objects))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Unreadable,
    Checksum,
    /// Made from another kind of database.
    Engine,
    Empty,
    /// The script stops in the middle of a statement.
    Truncated,
}

impl Problem {
    pub fn key(self) -> &'static str {
        match self {
            Problem::Unreadable => "backup.unreadable",
            Problem::Checksum => "backup.badChecksum",
            Problem::Engine => "backup.wrongEngine",
            Problem::Empty => "backup.empty",
            Problem::Truncated => "backup.truncated",
        }
    }
}

/// Whether an SQL backup is as it was written; `None` for a script without a
/// checksum, such as one written by another tool.
pub fn verify_sql(script: &str) -> Option<bool> {
    let (first, rest) = script.strip_prefix(SQL_MARK)?.split_once('\n')?;
    let expected = u32::from_str_radix(first.trim(), 16).ok()?;
    Some(crc32(rest.as_bytes()) == expected)
}

/// Whether the last thing in the script, comments aside, ends a statement.
pub fn is_complete_sql(script: &str) -> bool {
    script
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .is_none_or(|line| line.ends_with(';'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_catch_a_changed_file() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let file = snapshot("redis", "0", 1, vec![json!({ "key": "61" })]);
        assert_eq!(open_snapshot(&file).unwrap().0, "redis");
        let changed = file.replace("\"61\"", "\"62\"");
        assert_eq!(open_snapshot(&changed), Err(Problem::Checksum));
        assert_eq!(open_snapshot("{"), Err(Problem::Unreadable));

        let script = seal_sql("SELECT 1;\n");
        assert_eq!(verify_sql(&script), Some(true));
        assert_eq!(verify_sql(&script.replace('1', "2")), Some(false));
        assert_eq!(verify_sql("SELECT 1;"), None);
        assert!(is_complete_sql("SELECT 1;\n-- end\n"));
        assert!(!is_complete_sql("INSERT INTO t VALUES (1"));
    }
}
