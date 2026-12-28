//! Passwords and API keys in the operating system's keychain. The settings file
//! keeps [`MARK`] where a secret lives there. Without a usable keychain the
//! secret stays in the file, as before.

use std::collections::HashMap;
use std::sync::Mutex;

/// Stands in the settings file for a secret held by the keychain.
pub const MARK: &str = "\u{1}keychain";

const SERVICE: &str = "dev.flashdb.app";

pub trait Vault: Send + Sync {
    /// `Ok(None)` when there is no such entry.
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// Keychain Access, Windows Credential Manager or the Secret Service.
pub struct SystemVault;

impl SystemVault {
    /// The system keychain, if this machine has one that answers.
    pub fn open() -> Option<SystemVault> {
        SystemVault.get("probe").is_ok().then_some(SystemVault)
    }

    fn entry(key: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, key).map_err(|error| error.to_string())
    }
}

impl Vault for SystemVault {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match Self::entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        Self::entry(key)?
            .set_password(value)
            .map_err(|error| error.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        match Self::entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// A vault with a memory of what it has read, so that the keychain is asked
/// once per secret.
pub struct Cached {
    vault: Box<dyn Vault>,
    seen: Mutex<HashMap<String, String>>,
}

impl Cached {
    pub fn new(vault: Box<dyn Vault>) -> Cached {
        Cached {
            vault,
            seen: Mutex::default(),
        }
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.seen.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Replaces a mark with the secret. A secret that cannot be read stays a
    /// mark, so saving the value again does not lose it.
    pub fn reveal(&self, key: &str, value: &mut String) {
        if value != MARK {
            return;
        }
        let known = self.seen().get(key).cloned();
        let secret = known.or_else(|| self.vault.get(key).ok().flatten());
        if let Some(secret) = secret {
            self.seen().insert(key.to_string(), secret.clone());
            *value = secret;
        }
    }

    /// Moves a secret about to be written into the keychain. `stored` is what
    /// the file holds now. When the keychain refuses, the secret stays in the
    /// file, and the returned text says so for the user to be shown.
    pub fn conceal(&self, key: &str, value: &mut String, stored: &str) -> Option<String> {
        if value == MARK {
            return None;
        }
        if value.is_empty() {
            if stored == MARK {
                self.forget(key);
            }
            return None;
        }
        let unchanged = stored == MARK && self.seen().get(key) == Some(value);
        let kept = match unchanged {
            true => Ok(()),
            false => self.vault.set(key, value),
        };
        match kept {
            Ok(()) => {
                self.seen().insert(key.to_string(), value.clone());
                *value = MARK.to_string();
                None
            }
            Err(error) => {
                let warning = format!(
                    "The system keychain did not keep a secret ({error}), so it is saved \
                     in the settings file in plain text."
                );
                eprintln!("flashdb: {warning}");
                Some(warning)
            }
        }
    }

    /// A secret that is not a setting of its own, such as the key of the
    /// backups. Read straight from the keychain.
    pub fn read_secret(&self, key: &str) -> Result<Option<String>, String> {
        self.vault.get(key)
    }

    pub fn write_secret(&self, key: &str, value: &str) -> Result<(), String> {
        self.vault.set(key, value)
    }

    pub fn forget(&self, key: &str) {
        self.seen().remove(key);
        // Nothing to do about a failure: the entry is unused from here on.
        let _ = self.vault.delete(key);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default, Clone)]
    pub struct MemoryVault {
        pub entries: Arc<Mutex<HashMap<String, String>>>,
        pub broken: Arc<AtomicBool>,
    }

    impl MemoryVault {
        fn check(&self) -> Result<(), String> {
            match self.broken.load(Ordering::Relaxed) {
                true => Err("locked".to_string()),
                false => Ok(()),
            }
        }
    }

    impl Vault for MemoryVault {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            self.check()?;
            Ok(self.entries.lock().unwrap().get(key).cloned())
        }

        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.check()?;
            let mut entries = self.entries.lock().unwrap();
            entries.insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, key: &str) -> Result<(), String> {
            self.check()?;
            self.entries.lock().unwrap().remove(key);
            Ok(())
        }
    }

    /// A secret the keychain refuses stays in plain text, and the caller is
    /// told so rather than left to assume it was moved.
    #[test]
    fn a_refused_secret_is_reported_and_kept_in_the_file() {
        let vault = MemoryVault::default();
        let cached = Cached::new(Box::new(vault.clone()));
        let mut value = "hunter2".to_string();
        vault.broken.store(true, Ordering::Relaxed);
        let warning = cached.conceal("llm", &mut value, "");
        assert_eq!(value, "hunter2");
        assert!(warning.is_some_and(|text| text.contains("plain text")));
        vault.broken.store(false, Ordering::Relaxed);
        let mut value = "hunter2".to_string();
        assert!(cached.conceal("llm", &mut value, "").is_none());
        assert_eq!(value, MARK);
    }

    /// Writes to and reads from the machine's own keychain.
    #[test]
    #[ignore = "needs a system keychain"]
    fn system_keychain_round_trip() {
        let vault = SystemVault::open().expect("a system keychain");
        let key = format!("test/{}", std::process::id());
        vault.set(&key, "s3cret pässword").unwrap();
        assert_eq!(vault.get(&key).unwrap().as_deref(), Some("s3cret pässword"));
        vault.delete(&key).unwrap();
        assert_eq!(vault.get(&key).unwrap(), None);
    }
}
