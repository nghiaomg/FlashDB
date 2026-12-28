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
    /// The statement that the backup was taken before.
    pub sql: String,
    pub kind: Kind,
    pub schema: Option<String>,
    pub table: String,
    /// Empty for a delete, which restores whole rows.
    pub primary_key: Vec<String>,
    pub rows: u64,
    pub bytes: u64,
    pub created_ms: i64,
}

/// The 32-byte key, read from the keychain or made and stored on first use.
pub fn key(vault: &Cached) -> Result<[u8; 32], String> {
    if let Some(text) = vault.read_secret(KEY_NAME)? {
        return decode(&text);
    }
    let mut key = [0u8; 32];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "No random numbers".to_string())?;
    vault.write_secret(KEY_NAME, &encode(&key))?;
    Ok(key)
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

fn encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode(text: &str) -> Result<[u8; 32], String> {
    if text.len() != 64 {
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
}
