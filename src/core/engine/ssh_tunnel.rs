//! SSH bastion TCP forwarding. The forwarder binds an ephemeral loopback port and
//! tunnels each accepted connection through an SSH `direct-tcpip` channel. It is
//! pure Rust (russh) so it remains compatible with static cross-builds.

use crate::core::engine::types::SshTunnelSettings;
use russh::client::{self, AuthResult, Config, Handler};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Accept the bastion host key. The key-exchange signature is still verified by
/// russh; pinning/known_hosts support is a follow-up enhancement.
struct AcceptBastionKey;

impl Handler for AcceptBastionKey {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// Owns the local listener and aborts it on drop, so a dropped connection cannot
/// leave a forwarding port open.
pub struct SshTunnel {
    pub local_addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for SshTunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshTunnel")
            .field("local_addr", &self.local_addr)
            .finish()
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Establish an authenticated SSH session and start forwarding on `127.0.0.1:0`.
/// Errors never include passwords or passphrases.
pub async fn start_tunnel(
    settings: &SshTunnelSettings,
    target_host: &str,
    target_port: u16,
) -> Result<SshTunnel, String> {
    settings.validate()?;
    if target_host.trim().is_empty() || target_port == 0 {
        return Err("tunnel target host and port are required".to_string());
    }

    let config = Arc::new(Config::default());
    let mut handle = client::connect(
        config,
        (settings.host.as_str(), settings.port),
        AcceptBastionKey,
    )
    .await
    .map_err(|error| format!("SSH bastion connection failed: {error}"))?;

    let authenticated = if settings.uses_private_key() {
        let mut key = PrivateKey::read_openssh_file(&settings.private_key_path)
            .map_err(|_| "SSH bastion private key could not be read".to_string())?;
        if key.is_encrypted() {
            if settings.passphrase.is_empty() {
                return Err("SSH bastion private key passphrase is required".to_string());
            }
            key = key
                .decrypt(&settings.passphrase)
                .map_err(|_| "SSH bastion private key passphrase was rejected".to_string())?;
        }
        let hash = handle
            .best_supported_rsa_hash()
            .await
            .ok()
            .flatten()
            .flatten();
        handle
            .authenticate_publickey(
                &settings.user,
                PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            )
            .await
    } else {
        handle
            .authenticate_password(&settings.user, &settings.password)
            .await
    };
    match authenticated {
        Ok(AuthResult::Success) => {}
        Ok(_) => return Err("SSH bastion authentication failed".to_string()),
        Err(error) => return Err(format!("SSH bastion authentication failed: {error}")),
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| format!("failed to bind SSH forwarder: {error}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|error| format!("failed to read SSH forwarder address: {error}"))?;

    let shared = Arc::new(handle);
    let target = Arc::new((target_host.to_string(), target_port));
    let (shutdown, mut shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let handle = Arc::clone(&shared);
                    let target = Arc::clone(&target);
                    tokio::spawn(async move {
                        let _ = forward_one(handle, stream, target).await;
                    });
                }
            }
        }
    });

    Ok(SshTunnel {
        local_addr,
        shutdown: Some(shutdown),
        task: Some(task),
    })
}

async fn forward_one(
    handle: Arc<client::Handle<AcceptBastionKey>>,
    local: TcpStream,
    target: Arc<(String, u16)>,
) -> Result<(), String> {
    let channel = handle
        .channel_open_direct_tcpip(target.0.as_str(), target.1 as u32, "127.0.0.1", 0)
        .await
        .map_err(|error| format!("SSH forwarding channel failed: {error}"))?;
    let (mut channel_read, channel_write) = channel.split();
    let mut tunnel_read = channel_read.make_reader();
    let mut tunnel_write = channel_write.make_writer();
    let (mut local_read, mut local_write) = tokio::io::split(local);
    tokio::select! {
        _ = tokio::io::copy(&mut local_read, &mut tunnel_write) => {}
        _ = tokio::io::copy(&mut tunnel_read, &mut local_write) => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_validation_do_not_expose_credentials() {
        let settings = SshTunnelSettings {
            enabled: true,
            host: "bastion.example".into(),
            port: 22,
            user: "alice".into(),
            auth_method: "password".into(),
            password: "super-secret".into(),
            passphrase: "another-secret".into(),
            ..Default::default()
        };
        let text = format!("{settings:?}");
        assert!(!text.contains("super-secret"));
        assert!(!text.contains("another-secret"));
        assert!(settings.validate().is_ok());
    }

    #[tokio::test]
    async fn missing_credentials_fail_before_any_network_call() {
        let settings = SshTunnelSettings {
            enabled: true,
            host: "bastion.example".into(),
            port: 22,
            user: "alice".into(),
            auth_method: "password".into(),
            ..Default::default()
        };
        let error = start_tunnel(&settings, "db.internal", 5432)
            .await
            .unwrap_err();
        assert!(error.contains("password is required"));
        assert!(!error.contains("alice"));
    }

    #[tokio::test]
    async fn disabled_ssh_fails_closed_on_empty_target() {
        let settings = SshTunnelSettings::default();
        let error = start_tunnel(&settings, "", 0).await.unwrap_err();
        assert!(error.contains("target host and port"));
    }
}
