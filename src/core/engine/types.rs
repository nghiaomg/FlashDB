//! Typed views over the optional SSH/TLS fields of a persisted connection profile.
//!
//! These structs keep secret material out of `Debug`/error output and centralize
//! fail-closed validation for the bastion and certificate settings.

use crate::core::model::driver::ConnectionConfig;
use std::fmt;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SshTunnelSettings {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth_method: String,
    pub password: String,
    pub private_key_path: String,
    pub passphrase: String,
    /// The jump hosts before the bastion, as an OpenSSH ProxyJump list.
    pub jump: String,
}

impl SshTunnelSettings {
    pub fn from_config(config: &ConnectionConfig) -> Self {
        Self {
            enabled: config.ssh_enabled,
            host: config.ssh_host.trim().to_string(),
            port: if config.ssh_port == 0 {
                22
            } else {
                config.ssh_port
            },
            user: config.ssh_user.trim().to_string(),
            auth_method: config.ssh_auth_method.trim().to_ascii_lowercase(),
            password: config.ssh_password.clone(),
            private_key_path: config.ssh_private_key_path.trim().to_string(),
            passphrase: config.ssh_passphrase.clone(),
            jump: config.ssh_jump.trim().to_string(),
        }
    }

    /// Validate without echoing any secret value in the error message.
    pub fn validate(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        if self.host.is_empty() {
            return Err("SSH bastion host is required".to_string());
        }
        if self.user.is_empty() {
            return Err("SSH bastion user is required".to_string());
        }
        if self.port == 0 {
            return Err("SSH bastion port must be greater than zero".to_string());
        }
        crate::core::engine::ssh_config::parse_jump(&self.jump)
            .map_err(|error| format!("SSH jump hosts: {error}"))?;
        match self.auth_method.as_str() {
            "agent" => Ok(()),
            "password" if self.password.is_empty() => {
                Err("SSH bastion password is required for password authentication".to_string())
            }
            "password" => Ok(()),
            "privatekey" | "key" | "publickey" if self.private_key_path.is_empty() => {
                Err("SSH bastion private key path is required for key authentication".to_string())
            }
            "privatekey" | "key" | "publickey" => Ok(()),
            "" => Err("SSH bastion authentication method is required".to_string()),
            other => Err(format!(
                "unsupported SSH bastion authentication method: {other}"
            )),
        }
    }

    pub fn uses_private_key(&self) -> bool {
        matches!(
            self.auth_method.as_str(),
            "privatekey" | "key" | "publickey"
        )
    }
}

impl fmt::Debug for SshTunnelSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshTunnelSettings")
            .field("enabled", &self.enabled)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("auth_method", &self.auth_method)
            .field("password", &redacted(&self.password))
            .field("private_key_path", &self.private_key_path)
            .field("passphrase", &redacted(&self.passphrase))
            .finish()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct TlsSettings {
    pub mode: String,
    pub ca_cert_path: String,
    pub client_cert_path: String,
    pub client_key_path: String,
}

impl TlsSettings {
    pub fn from_config(config: &ConnectionConfig) -> Self {
        Self {
            mode: config.ssl_mode.trim().to_ascii_lowercase(),
            ca_cert_path: config.ca_cert_path.trim().to_string(),
            client_cert_path: config.client_cert_path.trim().to_string(),
            client_key_path: config.client_key_path.trim().to_string(),
        }
    }

    /// True when the profile explicitly requests TLS, even if the legacy
    /// `ssl` toggle is unset.
    pub fn requests_tls(&self) -> bool {
        !self.mode.is_empty() && self.mode != "disable" && self.mode != "false"
    }

    pub fn requires_client_certificate(&self) -> bool {
        !self.client_cert_path.is_empty() || !self.client_key_path.is_empty()
    }

    /// Certificate paths are not secret, but a half-configured mTLS pair must fail closed.
    pub fn validate(&self) -> Result<(), String> {
        if self.requires_client_certificate()
            && (self.client_cert_path.is_empty() || self.client_key_path.is_empty())
        {
            return Err(
                "both client certificate and client key paths are required for mTLS".to_string(),
            );
        }
        if (self.requests_tls() || self.requires_client_certificate())
            && !self.ca_cert_path.is_empty()
            && !std::path::Path::new(&self.ca_cert_path).exists()
        {
            return Err("CA certificate path does not exist".to_string());
        }
        Ok(())
    }
}

impl fmt::Debug for TlsSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsSettings")
            .field("mode", &self.mode)
            .field("ca_cert_path", &self.ca_cert_path)
            .field("client_cert_path", &self.client_cert_path)
            .field("client_key_path", &self.client_key_path)
            .finish()
    }
}

fn redacted(value: &str) -> &'static str {
    if value.is_empty() { "" } else { "[REDACTED]" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_debug_and_validation_never_leak_secrets() {
        let settings = SshTunnelSettings {
            jump: String::new(),
            enabled: true,
            host: "bastion.example".into(),
            port: 22,
            user: "alice".into(),
            auth_method: "password".into(),
            password: "hunter2".into(),
            private_key_path: String::new(),
            passphrase: "topsecret".into(),
        };
        let debug = format!("{settings:?}");
        assert!(!debug.contains("hunter2"));
        assert!(!debug.contains("topsecret"));
        assert!(debug.contains("[REDACTED]"));
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn ssh_validation_fails_closed_on_missing_inputs() {
        let base = SshTunnelSettings {
            enabled: true,
            host: "bastion.example".into(),
            port: 22,
            user: "alice".into(),
            auth_method: "password".into(),
            ..Default::default()
        };
        assert!(base.validate().is_err());
        let mut no_host = base.clone();
        no_host.host.clear();
        assert!(no_host.validate().unwrap_err().contains("host"));
        let mut key = base;
        key.auth_method = "privatekey".into();
        assert!(key.validate().unwrap_err().contains("private key"));
    }

    #[test]
    fn tls_validation_requires_full_mtls_pair() {
        let settings = TlsSettings {
            mode: "verify-full".into(),
            client_cert_path: "/tmp/cert.pem".into(),
            client_key_path: String::new(),
            ..Default::default()
        };
        assert!(settings.requests_tls());
        assert!(settings.validate().unwrap_err().contains("client key"));
    }
}
