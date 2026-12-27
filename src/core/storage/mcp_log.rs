//! What MCP apps ran. They run in a process of their own, which must not write
//! the settings file under the app's feet, so their lines go to a file beside
//! it: one [`Entry`] a line, the oldest first.

use crate::core::model::activity::{self, Entry};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// Past this the file is cut back to the last [`activity::LIMIT`] lines.
const MAX_BYTES: u64 = 2_000_000;

/// The log that goes with a settings file.
pub fn path(settings: &Path) -> PathBuf {
    settings.with_file_name("mcp-activity.jsonl")
}

pub fn append(path: &Path, entry: &Entry) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::metadata(path).is_ok_and(|file| file.len() > MAX_BYTES) {
        let text = fs::read_to_string(path)?;
        let lines: Vec<&str> = text.lines().collect();
        let kept = &lines[lines.len().saturating_sub(activity::LIMIT)..];
        fs::write(path, format!("{}\n", kept.join("\n")))?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut line = serde_json::to_string(entry)?;
    line.push('\n');
    // One write a line, so that two apps logging at once do not mix.
    options.open(path)?.write_all(line.as_bytes())
}

/// The newest first, at most [`activity::LIMIT`].
pub fn read(path: &Path) -> Vec<Entry> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str(line).ok())
        .take(activity::LIMIT)
        .collect()
}

pub fn clear(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("failed to clear the MCP log: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_back_newest_first() {
        let settings = std::env::temp_dir().join(format!(
            "flashdb-mcp-log-{}/flashdb.json",
            std::process::id()
        ));
        let log = path(&settings);
        clear(&log);
        for statement in ["SELECT 1", "SELECT 2"] {
            let entry = Entry {
                statement: statement.to_string(),
                ..Entry::default()
            };
            append(&log, &entry).unwrap();
        }
        let read: Vec<String> = read(&log).into_iter().map(|e| e.statement).collect();
        assert_eq!(read, ["SELECT 2", "SELECT 1"]);
        clear(&log);
        assert!(super::read(&log).is_empty());
        let _ = fs::remove_dir_all(log.parent().unwrap());
    }
}
