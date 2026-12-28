//! Which engine a connection talks to, and how it is configured.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    Postgres,
    MySql,
    DuckDb,
    Sqlite,
    ClickHouse,
    MongoDb,
    Redis,
}

impl Default for Driver {
    fn default() -> Self {
        Driver::Postgres
    }
}

impl Driver {
    pub fn default_port(self) -> u16 {
        match self {
            Driver::Postgres => 5432,
            Driver::MySql => 3306,
            Driver::DuckDb | Driver::Sqlite => 0,
            Driver::ClickHouse => 8123,
            Driver::MongoDb => 27017,
            Driver::Redis => 6379,
        }
    }

    /// Whether the database is one file on this machine, with no server.
    pub fn is_file(self) -> bool {
        matches!(self, Driver::DuckDb | Driver::Sqlite)
    }

    pub fn is_sql(self) -> bool {
        matches!(
            self,
            Driver::Postgres | Driver::MySql | Driver::DuckDb | Driver::Sqlite | Driver::ClickHouse
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SslSetting {
    Bool(bool),
    Mode(String),
}

impl SslSetting {
    pub fn is_enabled(&self) -> bool {
        match self {
            SslSetting::Bool(v) => *v,
            SslSetting::Mode(v) => {
                let v = v.to_ascii_lowercase();
                v == "require"
                    || v == "prefer"
                    || v == "verify-ca"
                    || v == "verify-full"
                    || v == "true"
                    || v == "on"
                    || v == "1"
            }
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnectionConfig {
    pub id: String,
    pub name: String,
    pub driver: Driver,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: String,
    pub ssl: Option<SslSetting>,
    pub connection_timeout_millis: Option<u64>,
    pub statement_timeout: Option<u64>,
    #[serde(default)]
    pub options: BTreeMap<String, String>,

    // SSH bastion (all optional for backward compatibility with existing profiles).
    #[serde(default)]
    pub ssh_enabled: bool,
    #[serde(default)]
    pub ssh_host: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default)]
    pub ssh_auth_method: String,
    #[serde(default)]
    pub ssh_password: String,
    #[serde(default)]
    pub ssh_private_key_path: String,
    #[serde(default)]
    pub ssh_passphrase: String,
    /// Jump hosts before the bastion, as an OpenSSH ProxyJump list.
    #[serde(default)]
    pub ssh_jump: String,

    // TLS / mutual TLS certificate paths.
    #[serde(default)]
    pub ssl_mode: String,
    #[serde(default)]
    pub ca_cert_path: String,
    #[serde(default)]
    pub client_cert_path: String,
    #[serde(default)]
    pub client_key_path: String,
}

fn default_ssh_port() -> u16 {
    22
}

/// Deliberately manual: derived `Debug` would print `password` in logs/panics.
impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let password = if self.password.is_empty() {
            ""
        } else {
            "[REDACTED]"
        };
        f.debug_struct("ConnectionConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("driver", &self.driver)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &password)
            .field("ssl", &self.ssl)
            .field("connectionTimeoutMillis", &self.connection_timeout_millis)
            .field("statementTimeout", &self.statement_timeout)
            .field("options", &self.options)
            .field("sshEnabled", &self.ssh_enabled)
            .field("sshHost", &self.ssh_host)
            .field("sshPort", &self.ssh_port)
            .field("sshUser", &self.ssh_user)
            .field("sshAuthMethod", &self.ssh_auth_method)
            .field("sshPassword", &secret(&self.ssh_password))
            .field("sshPrivateKeyPath", &self.ssh_private_key_path)
            .field("sshPassphrase", &secret(&self.ssh_passphrase))
            .field("sslMode", &self.ssl_mode)
            .field("caCertPath", &self.ca_cert_path)
            .field("clientCertPath", &self.client_cert_path)
            .field("clientKeyPath", &self.client_key_path)
            .finish()
    }
}

fn secret(value: &str) -> &'static str {
    if value.is_empty() { "" } else { "[REDACTED]" }
}

/// How strictly a driver must validate a server certificate.
///
/// Defaults to full verification whenever TLS is enabled. Certificate
/// validation is only relaxed by an explicit per-profile `insecureTls` opt-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsPolicy {
    Disabled,
    VerifyFull,
    VerifyCa,
    Insecure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsVerification {
    pub accept_invalid_certs: bool,
    pub accept_invalid_hostnames: bool,
}

impl TlsPolicy {
    pub fn verification(self) -> TlsVerification {
        match self {
            TlsPolicy::Disabled => TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: false,
            },
            TlsPolicy::VerifyFull => TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: false,
            },
            // `verify-ca` checks the chain but, by PostgreSQL semantics, not the hostname.
            TlsPolicy::VerifyCa => TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: true,
            },
            // Only reachable through an explicit `insecureTls=true` profile option.
            TlsPolicy::Insecure => TlsVerification {
                accept_invalid_certs: true,
                accept_invalid_hostnames: true,
            },
        }
    }
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        ConnectionConfig {
            id: String::new(),
            name: String::new(),
            driver: Driver::Postgres,
            host: "localhost".to_string(),
            port: Driver::Postgres.default_port(),
            database: String::new(),
            user: String::new(),
            password: String::new(),
            ssl: None,
            connection_timeout_millis: None,
            statement_timeout: None,
            options: BTreeMap::new(),
            ssh_enabled: false,
            ssh_host: String::new(),
            ssh_port: 22,
            ssh_user: String::new(),
            ssh_auth_method: String::new(),
            ssh_password: String::new(),
            ssh_private_key_path: String::new(),
            ssh_passphrase: String::new(),
            ssh_jump: String::new(),
            ssl_mode: String::new(),
            ca_cert_path: String::new(),
            client_cert_path: String::new(),
            client_key_path: String::new(),
        }
    }
}

impl ConnectionConfig {
    pub fn normalized(mut self) -> Self {
        if self.host.trim().is_empty() && self.driver != Driver::DuckDb {
            self.host = "localhost".to_string();
        }
        if self.port == 0 && self.driver != Driver::DuckDb {
            self.port = self.driver.default_port();
        }
        if self.driver == Driver::Redis && self.database.trim().is_empty() {
            self.database = "0".to_string();
        }
        self
    }

    pub fn option(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(String::as_str)
    }

    /// Case-insensitive boolean lookup for connection options. Fails closed:
    /// if duplicate case-insensitive keys disagree, the option is not enabled.
    pub fn option_bool(&self, key: &str) -> bool {
        let mut found = false;
        for (name, value) in &self.options {
            if name.eq_ignore_ascii_case(key) {
                found = true;
                if !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "1" | "true" | "on" | "yes"
                ) {
                    return false;
                }
            }
        }
        found
    }

    /// Resolve TLS strictness. Never fails open: an enabled SSL setting always
    /// yields certificate verification unless the profile explicitly opts out.
    pub fn tls_policy(&self) -> TlsPolicy {
        if !self
            .ssl
            .as_ref()
            .map(|ssl| ssl.is_enabled())
            .unwrap_or(false)
        {
            return TlsPolicy::Disabled;
        }
        if self.option_bool("insecureTls") {
            return TlsPolicy::Insecure;
        }
        match self.ssl.as_ref() {
            Some(SslSetting::Mode(mode)) if mode.eq_ignore_ascii_case("verify-ca") => {
                TlsPolicy::VerifyCa
            }
            _ => TlsPolicy::VerifyFull,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_policy_never_fails_open() {
        let base = ConnectionConfig::default();
        assert_eq!(base.tls_policy(), TlsPolicy::Disabled);

        let mut config = ConnectionConfig {
            ssl: Some(SslSetting::Bool(true)),
            ..Default::default()
        };
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        assert_eq!(
            config.tls_policy().verification(),
            TlsVerification {
                accept_invalid_certs: false,
                accept_invalid_hostnames: false
            }
        );

        config.ssl = Some(SslSetting::Mode("require".to_string()));
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        config.ssl = Some(SslSetting::Mode("verify-full".to_string()));
        assert!(config.ssl.as_ref().unwrap().is_enabled());
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        config.ssl = Some(SslSetting::Mode("verify-ca".to_string()));
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyCa);
        assert!(config.tls_policy().verification().accept_invalid_hostnames);
        assert!(!config.tls_policy().verification().accept_invalid_certs);
    }

    #[test]
    fn invalid_certificates_require_explicit_opt_in() {
        let mut config = ConnectionConfig {
            ssl: Some(SslSetting::Bool(true)),
            ..Default::default()
        };
        config
            .options
            .insert("InsecureTLS".to_string(), "no".to_string());
        assert_eq!(config.tls_policy(), TlsPolicy::VerifyFull);
        config.options.clear();
        config
            .options
            .insert("insecureTls".to_string(), "true".to_string());
        assert_eq!(config.tls_policy(), TlsPolicy::Insecure);
        assert_eq!(
            config.tls_policy().verification(),
            TlsVerification {
                accept_invalid_certs: true,
                accept_invalid_hostnames: true
            }
        );
    }

    #[test]
    fn debug_output_never_prints_passwords() {
        let config = ConnectionConfig {
            password: "s3cr3t-do-not-print".to_string(),
            ..Default::default()
        };
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("s3cr3t-do-not-print"));
        assert!(rendered.contains("[REDACTED]"));
    }
}
