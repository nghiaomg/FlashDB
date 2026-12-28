//! Backups of the rows a statement is about to change, kept on this computer.
//!
//! A backup is written before the statement runs, as one encrypted and
//! compressed file (see [`seal`]). Its key lives in the system keychain, never
//! beside the file. Restoring writes a script that the user reads before it
//! runs; nothing is restored by itself.

pub mod restore;
pub mod seal;

use crate::core::model::driver::Driver;
use crate::core::storage::store::Store;
use crate::core::storage::vault::Cached;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The keychain entry that holds the key.
pub const KEY_NAME: &str = "backup-key";

/// What the statement did to the rows, which is what a restore undoes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The rows are back to their values before the change.
    Update,
    /// The rows are inserted again.
    Delete,
}

/// One backup, as the backup tree lists it. The rows are in the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub connection_id: String,
    pub driver: Driver,
    /// The statement that the backup was taken before, with any password masked.
    pub sql: String,
    pub kind: Kind,
    /// The database the statement ran on. A restore needs the same one.
    #[serde(default)]
    pub database: String,
    /// The schema of the table, resolved when the backup was taken.
    pub schema: Option<String>,
    pub table: String,
    /// Empty for a delete, which restores whole rows.
    pub primary_key: Vec<String>,
    /// The columns an update assigns; a restore sets only these back. Empty
    /// for a delete, and for a backup taken before this was recorded.
    #[serde(default)]
    pub changed: Vec<String>,
    pub rows: u64,
    pub bytes: u64,
    pub created_ms: i64,
    /// Set once the rows are put back. A second restore would insert a delete's
    /// rows again, so it is refused.
    #[serde(default)]
    pub restored: bool,
}

/// The 32-byte key, read from the keychain or made and stored on first use.
pub fn key(vault: &Cached) -> Result<[u8; 32], String> {
    // Two backups taken at once must not each make a key and overwrite the other's.
    static KEYS: Mutex<()> = Mutex::new(());
    let _guard = KEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(text) = vault.read_secret(KEY_NAME)? {
        return decode(&text);
    }
    let mut key = [0u8; 32];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "No random numbers".to_string())?;
    vault.write_secret(KEY_NAME, &encode(&key))?;
    // Another copy of the app may have stored its own key first: use what is kept.
    match vault.read_secret(KEY_NAME)? {
        Some(text) => decode(&text),
        None => Err("The backup key can't be saved in the keychain".to_string()),
    }
}

/// Where the backup files are: a folder beside the settings file.
pub fn dir(store: &Store) -> PathBuf {
    store
        .path()
        .parent()
        .unwrap_or(Path::new("."))
        .join("backups")
}

pub fn file_of(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.flbk"))
}

/// A new id: the time it was made, then eight random bytes.
pub fn new_id(created_ms: i64) -> Result<String, String> {
    let mut random = [0u8; 8];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| "No random numbers".to_string())?;
    Ok(format!("{created_ms:013}-{}", encode(&random)))
}

/// Whether `id` has the form [`new_id`] makes. Any other id names no backup
/// file, so it is never joined to the backup folder.
pub fn is_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 30
        && bytes[13] == b'-'
        && bytes[..13].iter().all(u8::is_ascii_digit)
        && bytes[14..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

fn encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode(text: &str) -> Result<[u8; 32], String> {
    // Checked first: slicing a multi-byte character below would panic.
    if text.len() != 64 || !text.is_ascii() {
        return Err("The backup key in the keychain is damaged".to_string());
    }
    let mut key = [0u8; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| "The backup key in the keychain is damaged".to_string())?;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::storage::vault::Vault;
    use crate::core::storage::vault::tests::MemoryVault;

    #[test]
    fn the_key_is_made_once_and_then_read_back() {
        let vault = Cached::new(Box::new(MemoryVault::default()));
        let first = key(&vault).unwrap();
        assert_eq!(key(&vault).unwrap(), first);
        assert_ne!(first, [0u8; 32]);
    }

    #[test]
    fn a_damaged_key_is_reported() {
        let memory = MemoryVault::default();
        memory.set(KEY_NAME, "not hex").unwrap();
        let vault = Cached::new(Box::new(memory));
        assert!(key(&vault).is_err());
    }

    #[test]
    fn ids_sort_by_time_and_differ() {
        let early = new_id(1_000).unwrap();
        let late = new_id(2_000).unwrap();
        assert!(early < late);
        assert_ne!(new_id(1_000).unwrap(), early);
    }

    #[test]
    fn a_multi_byte_key_is_reported_not_panicked_on() {
        let memory = MemoryVault::default();
        memory.set(KEY_NAME, &"é".repeat(32)).unwrap();
        let vault = Cached::new(Box::new(memory));
        assert!(key(&vault).is_err());
    }

    #[test]
    fn only_ids_made_by_new_id_are_accepted() {
        let id = new_id(1_000).unwrap();
        assert!(is_id(&id));
        for bad in [
            "",
            "../../settings",
            "0000000001000-0123456789abcdef/../x",
            "0000000001000-0123456789ABCDEF",
            "000000000100-0123456789abcdef",
        ] {
            assert!(!is_id(bad), "{bad}");
        }
    }
}
