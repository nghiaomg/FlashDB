use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::storage::defaults::default_root;
use crate::core::storage::vault::{Cached, Vault};

/// Credentials are stored in this file; keep it private to the OS account on Unix.
#[cfg(unix)]
fn restrict_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Creates a new file that is private to the OS account on Unix from the start,
/// and fails rather than reuse a file that is already there.
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Move a corrupt store aside instead of overwriting user data with defaults.
fn backup_corrupt(path: &Path) -> Result<PathBuf, String> {
    let mut stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut backup = PathBuf::from(format!("{}.corrupt.{}", path.to_string_lossy(), stamp));
    while backup.exists() {
        stamp += 1;
        backup = PathBuf::from(format!("{}.corrupt.{}", path.to_string_lossy(), stamp));
    }
    fs::rename(path, &backup)
        .map_err(|error| format!("failed to back up corrupt store: {error}"))?;
    // The backup contains credentials too; keep it private on Unix.
    let _ = restrict_permissions(&backup);
    Ok(backup)
}

pub struct Store {
    path: PathBuf,
    data: Mutex<Value>,
    vault: Option<Cached>,
    /// A copy read from a file another process writes: see [`Store::view`].
    view: bool,
}

impl Store {
    pub fn open(path: PathBuf) -> Result<Store, String> {
        let loaded = if path.exists() {
            let text = fs::read_to_string(&path).map_err(|error| {
                format!("failed to read store {}: {error}", path.to_string_lossy())
            })?;
            match serde_json::from_str::<Value>(&text) {
                Ok(value) if value.is_object() => Some(value),
                _ => {
                    backup_corrupt(&path)?;
                    None
                }
            }
        } else {
            None
        };
        restrict_permissions(&path).ok();
        let mut data = loaded.unwrap_or_else(default_root);
        merge_defaults(&mut data, default_root());
        Ok(Store {
            path,
            data: Mutex::new(data),
            vault: None,
            view: false,
        })
    }

    /// The settings as they are now, for a process other than the app: nothing
    /// is ever written, and what is set stays in memory. A file that cannot be
    /// read is an error and is left as it is.
    pub fn view(path: PathBuf) -> Result<Store, String> {
        let mut data = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Value>(&text)
                .ok()
                .filter(Value::is_object)
                .ok_or("the settings file cannot be read")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => default_root(),
            Err(error) => return Err(format!("the settings file cannot be read: {error}")),
        };
        merge_defaults(&mut data, default_root());
        Ok(Store {
            path,
            data: Mutex::new(data),
            vault: None,
            view: true,
        })
    }

    /// Keeps passwords and API keys in `vault` rather than in the file.
    pub fn with_vault(mut self, vault: Box<dyn Vault>) -> Store {
        self.vault = Some(Cached::new(vault));
        self
    }

    pub fn vault(&self) -> Option<&Cached> {
        self.vault.as_ref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self, key: &str) -> Value {
        let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        get_path(&data, key).cloned().unwrap_or(Value::Null)
    }

    pub fn set(&self, key: &str, value: Value) -> Result<(), String> {
        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = data.clone();
        set_path(&mut next, key, value);
        if !self.view {
            self.persist(&next)?;
        }
        *data = next;
        Ok(())
    }

    fn persist(&self, data: &Value) -> Result<(), String> {
        let Some(parent) = self.path.parent() else {
            return Err("store path has no parent directory".to_string());
        };
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create store directory: {error}"))?;
        let text = serde_json::to_string_pretty(data)
            .map_err(|error| format!("failed to serialize store: {error}"))?;
        let file_name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "flashdb.json".to_string());
        // A name nobody else can guess, so a file planted there is not reused.
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp = parent.join(format!(
            ".{}.{}.{}.tmp",
            file_name,
            std::process::id(),
            stamp
        ));
        // Created private, so the text is never readable by others, then synced
        // to disk before the rename makes it the store.
        let mut file = create_private(&temp)
            .map_err(|error| format!("failed to write store file: {error}"))?;
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(format!("failed to write store file: {error}"));
        }
        if let Err(error) = fs::rename(&temp, &self.path) {
            let _ = fs::remove_file(&temp);
            return Err(format!("failed to replace store file: {error}"));
        }
        Ok(())
    }
}

fn get_path<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    let mut current = data;
    for part in key.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

fn set_path(root: &mut Value, key: &str, value: Value) {
    let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        *root = value;
        return;
    }
    let mut current = root;
    for (index, part) in parts.iter().enumerate() {
        if index + 1 == parts.len() {
            if let Some(map) = current.as_object_mut() {
                map.insert(part.to_string(), value);
            }
            return;
        }
        if !current.is_object() {
            *current = Value::Object(Map::new());
        }
        let map = current.as_object_mut().expect("object");
        current = map
            .entry(part.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
}

fn merge_defaults(target: &mut Value, defaults: Value) {
    if let (Value::Object(target_map), Value::Object(default_map)) = (target, defaults) {
        for (key, default_value) in default_map {
            match target_map.get_mut(&key) {
                Some(existing) => merge_defaults(existing, default_value),
                None => {
                    target_map.insert(key, default_value);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "flashdb-m4-{}-{}-{}.json",
            tag,
            std::process::id(),
            stamp
        ))
    }

    fn mode_of(path: &PathBuf) -> u32 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(path).unwrap().permissions().mode() & 0o777
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            0o600
        }
    }

    fn backups_for(path: &Path) -> Vec<PathBuf> {
        let parent = path.parent().unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let prefix = format!("{}.corrupt.", name);
        fs::read_dir(parent)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| {
                candidate
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with(&prefix))
                    .unwrap_or(false)
            })
            .collect()
    }

    fn cleanup(path: &PathBuf) {
        let _ = fs::remove_file(path);
        for backup in backups_for(path) {
            let _ = fs::remove_file(backup);
        }
    }

    #[test]
    fn a_view_never_writes_the_file() {
        let path = temp_path("view");
        cleanup(&path);
        let missing = Store::view(path.clone()).unwrap();
        missing.set("preferences.theme", json!("dark")).unwrap();
        assert_eq!(missing.get("preferences.theme"), json!("dark"));
        assert!(!path.exists());

        fs::write(&path, "{ half").unwrap();
        assert!(Store::view(path.clone()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ half");
        assert!(backups_for(&path).is_empty());
        cleanup(&path);
    }

    #[test]
    fn persist_creates_private_file() {
        let path = temp_path("persist");
        cleanup(&path);
        let store = Store::open(path.clone()).unwrap();
        store.set("preferences.theme", json!("dark")).unwrap();
        assert_eq!(
            mode_of(&path),
            0o600,
            "flashdb.json must not be world-readable"
        );
        assert_eq!(store.get("preferences.theme"), json!("dark"));
        cleanup(&path);
    }

    #[test]
    fn create_private_never_reuses_an_existing_file() {
        let path = temp_path("reuse");
        cleanup(&path);
        fs::write(&path, "planted").unwrap();
        assert!(create_private(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "planted");
        cleanup(&path);
    }

    #[test]
    fn open_tightens_preexisting_world_readable_file() {
        let path = temp_path("existing");
        cleanup(&path);
        fs::write(&path, json!({ "connections": [] }).to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        // Windows has no mode bits to loosen or tighten.
        assert_eq!(mode_of(&path), if cfg!(unix) { 0o644 } else { 0o600 });
        let _store = Store::open(path.clone()).unwrap();
        assert_eq!(
            mode_of(&path),
            0o600,
            "existing store must be tightened on open"
        );
        cleanup(&path);
    }

    #[test]
    fn persist_leaves_no_temporary_files() {
        let path = temp_path("atomic");
        cleanup(&path);
        let store = Store::open(path.clone()).unwrap();
        store.set("activeConnectionId", json!("conn-1")).unwrap();
        store.set("activeConnectionId", json!("conn-2")).unwrap();
        let parent = path.parent().unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let leftovers: Vec<_> = fs::read_dir(parent)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(name.as_ref()))
            .filter(|entry| entry.file_name() != path.file_name().unwrap())
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary store files must be renamed away"
        );
        cleanup(&path);
    }

    #[test]
    fn corrupt_json_is_backed_up_before_defaults() {
        let path = temp_path("m15-corrupt");
        cleanup(&path);
        let original = "{not valid json";
        fs::write(&path, original).unwrap();
        let store = Store::open(path.clone()).unwrap();
        let backups = backups_for(&path);
        assert_eq!(
            backups.len(),
            1,
            "corrupt store must be preserved as a backup"
        );
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);
        assert!(
            !path.exists(),
            "corrupt file must be moved aside, not overwritten"
        );
        assert_eq!(store.get("connections"), json!([]), "defaults still load");
        assert_eq!(mode_of(&backups[0]), 0o600, "backup must stay private");
        cleanup(&path);
    }

    #[test]
    fn non_object_json_is_also_backed_up() {
        let path = temp_path("non-object");
        cleanup(&path);
        fs::write(&path, "[1,2,3]").unwrap();
        let store = Store::open(path.clone()).unwrap();
        assert_eq!(backups_for(&path).len(), 1);
        assert_eq!(store.get("connections"), json!([]));
        cleanup(&path);
    }

    #[test]
    fn write_error_is_propagated_and_memory_unchanged() {
        let path = temp_path("write-error");
        cleanup(&path);
        fs::write(&path, "blocker").unwrap();
        // A regular file cannot be used as a parent directory, even as root.
        let store = Store::open(path.join("flashdb.json")).unwrap();
        let result = store.set("preferences.theme", json!("dark"));
        assert!(
            result.is_err(),
            "disk failure must be returned to the caller"
        );
        assert_eq!(
            store.get("preferences.theme"),
            json!("light"),
            "failed write must not update in-memory state"
        );
        let _ = fs::remove_file(&path);
    }
}
