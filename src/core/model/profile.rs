//! Saved connection profiles: the driver configuration plus the UI metadata
//! (environment group, custom label, colour) the sidebar shows. Port of the
//! `ConnectionConfig` UI fields and `src/lib/env.ts`.

use crate::core::model::driver::ConnectionConfig;
use crate::i18n;
use serde::{Deserialize, Serialize};

/// Environment group a profile belongs to. Serialized in lowercase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    Prod,
    Staging,
    Dev,
    #[default]
    Local,
    Custom,
}

impl Environment {
    /// Sidebar grouping order.
    pub const ORDER: [Environment; 5] = [
        Environment::Prod,
        Environment::Staging,
        Environment::Dev,
        Environment::Local,
        Environment::Custom,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Environment::Prod => "prod",
            Environment::Staging => "staging",
            Environment::Dev => "dev",
            Environment::Local => "local",
            Environment::Custom => "custom",
        }
    }

    pub fn label(self) -> String {
        i18n::t(&format!("env.{}", self.key()))
    }

    /// Default accent colour for the environment (RGB hex).
    pub fn default_color(self) -> &'static str {
        match self {
            Environment::Prod => "#e5484d",
            Environment::Staging => "#f5a524",
            Environment::Dev => "#30a46c",
            Environment::Local => "#8b8d98",
            Environment::Custom => "#6e56cf",
        }
    }
}

/// A saved connection: driver configuration flattened with its UI metadata.
/// The JSON layout matches the profiles the Electron and Tauri versions stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    #[serde(flatten)]
    pub config: ConnectionConfig,
    #[serde(default)]
    pub env: Environment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Unset follows the environment: production starts read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    /// What the business behind this database is for, sent to the AI with it.
    /// Passwords typed here are cut from what the model sees, as elsewhere.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

impl Profile {
    pub fn is_read_only(&self) -> bool {
        self.read_only.unwrap_or(self.env == Environment::Prod)
    }

    /// Sidebar label of the environment group.
    pub fn env_name(&self) -> String {
        self.env_label
            .clone()
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| self.env.label())
    }

    /// Accent colour: the profile's own colour, otherwise the environment default.
    pub fn accent(&self) -> String {
        self.color
            .clone()
            .filter(|color| !color.is_empty())
            .unwrap_or_else(|| self.env.default_color().to_string())
    }
}

/// A fresh profile id, `conn-<time>-<random>`, as the former UI generated.
pub fn new_profile_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let salt = COUNTER
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_mul(0x9E37_79B9);
    let random = (nanos ^ salt) % 0x0100_0000;
    format!("conn-{millis:x}-{random:x}")
}
