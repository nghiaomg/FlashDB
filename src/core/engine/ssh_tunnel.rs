//! SSH bastion TCP forwarding. The forwarder binds an ephemeral loopback port and
//! tunnels each accepted connection through an SSH `direct-tcpip` channel. It is
//! pure Rust (russh) so it remains compatible with static cross-builds.

use crate::core::engine::ssh_config::parse_jump;
use crate::core::engine::types::SshTunnelSettings;
use russh::Preferred;
use russh::client::{self, AuthResult, Config, Handler};
use russh::keys::known_hosts::{known_host_keys_path, learn_known_hosts_path};
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
};
use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Which keys the SSH servers are known by. A server's first key is saved, and
/// any other key is refused from then on.
#[derive(Clone)]
pub struct KnownHosts {
    /// The app's own file, in the format of OpenSSH.
    own: PathBuf,
    /// The user's `~/.ssh/known_hosts`, which is only read.
    user: Option<PathBuf>,
}

impl KnownHosts {
    pub fn standard() -> KnownHosts {
        let root = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        KnownHosts {
            own: root.join("dev.flashdb.app").join("known_hosts"),
            user: dirs::home_dir().map(|home| home.join(".ssh").join("known_hosts")),
        }
    }

    /// The fingerprint of the key the app saved for a server.
    pub fn saved(&self, host: &str, port: u16) -> Option<String> {
        let keys = known_host_keys_path(host, port, &self.own).ok()?;
        keys.first().map(|(_, key)| fingerprint(key))
    }

    /// Drops what the app saved for a server, so that the key it shows next
    /// is trusted.
    pub fn forget(&self, host: &str, port: u16) -> Result<(), String> {
        let name = match port {
            22 => host.to_string(),
            _ => format!("[{host}]:{port}"),
        };
        let text = std::fs::read_to_string(&self.own)
            .map_err(|error| format!("could not read the saved SSH keys: {error}"))?;
        let kept: String = text
            .lines()
            .filter(|line| !line.is_empty() && line.split(' ').next() != Some(&name))
            .map(|line| format!("{line}\n"))
            .collect();
        std::fs::write(&self.own, kept)
            .map_err(|error| format!("could not save the SSH keys: {error}"))
    }

    /// The keys on record for a server, and where they are: the app's own
    /// record first, then the user's.
    fn recorded(&self, host: &str, port: u16) -> Result<(Vec<PublicKey>, &'static str), String> {
        let keys = |found: Vec<(usize, PublicKey)>| found.into_iter().map(|(_, key)| key).collect();
        let own = known_host_keys_path(host, port, &self.own)
            .map_err(|error| format!("could not read the saved SSH keys: {error}"))?;
        if !own.is_empty() {
            return Ok((keys(own), "the one FlashDB saved"));
        }
        let user = self
            .user
            .as_ref()
            .and_then(|path| known_host_keys_path(host, port, path).ok())
            .unwrap_or_default();
        Ok((keys(user), "the one in ~/.ssh/known_hosts"))
    }

    /// Accepts the key a server shows, saving it when the server is new.
    fn check(&self, host: &str, port: u16, shown: &PublicKey) -> Result<(), String> {
        let (recorded, place) = self.recorded(host, port)?;
        if recorded.is_empty() {
            return learn_known_hosts_path(host, port, shown, &self.own)
                .map_err(|error| format!("could not save the SSH server's key: {error}"));
        }
        if recorded
            .iter()
            .any(|key| key.key_data() == shown.key_data())
        {
            return Ok(());
        }
        Err(format!(
            "The key of the SSH server {host}:{port} is not {place}. It shows {}. Someone may \
             be in between. Only if the server's key was really changed, remove the old one \
             (\"Forget saved key\" in the connection's SSH settings, or ssh-keygen -R) and \
             connect again.",
            fingerprint(shown)
        ))
    }
}

fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// The host key algorithms to offer, those on record first: a server with
/// several keys then shows the one already trusted, as with OpenSSH.
fn preferred_keys(recorded: &[PublicKey]) -> Vec<Algorithm> {
    let mut algorithms = Preferred::DEFAULT.key.to_vec();
    algorithms.sort_by_key(|offered| {
        !recorded.iter().any(|key| match (offered, key.algorithm()) {
            (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
            (offered, recorded) => *offered == recorded,
        })
    });
    algorithms
}

/// Why the SSH connection was given up.
enum Refused {
    Ssh(russh::Error),
    HostKey(String),
}

impl std::fmt::Debug for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Ssh(error) => error.fmt(f),
            Refused::HostKey(why) => why.fmt(f),
        }
    }
}

impl From<russh::Error> for Refused {
    fn from(error: russh::Error) -> Self {
        Refused::Ssh(error)
    }
}

/// Checks the bastion's key; russh verifies the key-exchange signature.
struct BastionKey {
    host: String,
    port: u16,
    known: KnownHosts,
}

impl Handler for BastionKey {
    type Error = Refused;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // No certificate algorithm is offered, so none should arrive.
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            return Ok(false);
        };
        self.known
            .check(&self.host, self.port, key)
            .map_err(Refused::HostKey)?;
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
    start_tunnel_with(settings, target_host, target_port, KnownHosts::standard()).await
}

async fn start_tunnel_with(
    settings: &SshTunnelSettings,
    target_host: &str,
    target_port: u16,
    known: KnownHosts,
) -> Result<SshTunnel, String> {
    settings.validate()?;
    if target_host.trim().is_empty() || target_port == 0 {
        return Err("tunnel target host and port are required".to_string());
    }

    // The machines on the way, the jump hosts first and the bastion last. Each
    // one is reached through the session the one before it opened.
    let mut route: Vec<Hop> = parse_jump(&settings.jump)?
        .into_iter()
        .map(|jump| Hop {
            host: jump.host,
            port: jump.port.unwrap_or(22),
            user: jump.user.unwrap_or_else(|| settings.user.clone()),
            label: "SSH jump host",
        })
        .collect();
    route.push(Hop {
        host: settings.host.clone(),
        port: settings.port,
        user: settings.user.clone(),
        label: "SSH bastion",
    });

    let mut chain: Vec<client::Handle<BastionKey>> = Vec::new();
    for hop in &route {
        let (recorded, _) = known.recorded(&hop.host, hop.port)?;
        let config = hop_config(&recorded);
        let key = BastionKey {
            host: hop.host.clone(),
            port: hop.port,
            known: known.clone(),
        };
        // A machine that accepts the connection and then never answers must not
        // hold the app forever.
        let limit = std::time::Duration::from_secs(20);
        let silent = |label: &str| format!("{label} did not finish the SSH handshake in time");
        let mut handle = match chain.last() {
            None => tokio::time::timeout(
                limit,
                client::connect(config, (hop.host.as_str(), hop.port), key),
            )
            .await
            .map_err(|_| silent(hop.label))?
            .map_err(|error| refused(error, hop.label))?,
            Some(previous) => {
                let channel = previous
                    .channel_open_direct_tcpip(
                        hop.host.as_str(),
                        u32::from(hop.port),
                        "127.0.0.1",
                        0,
                    )
                    .await
                    .map_err(|error| format!("{} could not be reached: {error}", hop.label))?;
                tokio::time::timeout(
                    limit,
                    client::connect_stream(config, channel.into_stream(), key),
                )
                .await
                .map_err(|_| silent(hop.label))?
                .map_err(|error| refused(error, hop.label))?
            }
        };
        authenticate(&mut handle, &hop.user, settings, hop.label).await?;
        chain.push(handle);
    }

    let bastion = chain.pop().ok_or("SSH bastion was not reached")?;
    let shared = Arc::new(bastion);
    // Each session carries the next one, so the earlier ones live as long as the tunnel.
    let relays = chain;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| format!("failed to bind SSH forwarder: {error}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|error| format!("failed to read SSH forwarder address: {error}"))?;

    let target = Arc::new((target_host.to_string(), target_port));
    let (shutdown, mut shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let _relays = relays;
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

/// One machine on the way to the target.
struct Hop {
    host: String,
    port: u16,
    user: String,
    /// Named in the error when this machine fails, such as "SSH bastion".
    label: &'static str,
}

fn hop_config(recorded: &[PublicKey]) -> Arc<Config> {
    Arc::new(Config {
        preferred: Preferred {
            key: Cow::Owned(preferred_keys(recorded)),
            ..Preferred::DEFAULT
        },
        ..Config::default()
    })
}

fn refused(error: Refused, label: &str) -> String {
    match error {
        Refused::HostKey(why) => why,
        Refused::Ssh(error) => format!("{label} connection failed: {error}"),
    }
}

/// Logs in to one machine with the way the settings name: the SSH agent, a
/// private key, or a password.
async fn authenticate(
    handle: &mut client::Handle<BastionKey>,
    user: &str,
    settings: &SshTunnelSettings,
    label: &str,
) -> Result<(), String> {
    if settings.auth_method == "agent" {
        return authenticate_with_agent(handle, user, label).await;
    }
    if settings.uses_private_key() {
        let mut key = PrivateKey::read_openssh_file(&settings.private_key_path)
            .map_err(|_| format!("{label} private key could not be read"))?;
        if key.is_encrypted() {
            if settings.passphrase.is_empty() {
                return Err(format!("{label} private key passphrase is required"));
            }
            key = key
                .decrypt(&settings.passphrase)
                .map_err(|_| format!("{label} private key passphrase was rejected"))?;
        }
        let hash = handle
            .best_supported_rsa_hash()
            .await
            .ok()
            .flatten()
            .flatten();
        let result = handle
            .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
            .await;
        return finish(result, label);
    }
    // The password belongs to the bastion. Sending it to a jump host would hand
    // a machine on the way the credential for the target.
    if label != "SSH bastion" {
        return Err(format!(
            "{label} needs an SSH agent or a private key; the password is sent only to the bastion"
        ));
    }
    let result = handle.authenticate_password(user, &settings.password).await;
    finish(result, label)
}

fn finish<E: std::fmt::Display>(result: Result<AuthResult, E>, label: &str) -> Result<(), String> {
    match result {
        Ok(AuthResult::Success) => Ok(()),
        Ok(_) => Err(format!("{label} authentication failed")),
        Err(error) => Err(format!("{label} authentication failed: {error}")),
    }
}

#[cfg(unix)]
async fn authenticate_with_agent(
    handle: &mut client::Handle<BastionKey>,
    user: &str,
    label: &str,
) -> Result<(), String> {
    let mut agent = russh::keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|_| format!("{label}: no SSH agent is running (SSH_AUTH_SOCK is not set)"))?;
    offer_agent_keys(handle, user, &mut agent, label).await
}

#[cfg(windows)]
async fn authenticate_with_agent(
    handle: &mut client::Handle<BastionKey>,
    user: &str,
    label: &str,
) -> Result<(), String> {
    let mut agent =
        russh::keys::agent::client::AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent")
            .await
            .map_err(|_| {
                format!("{label}: no SSH agent is running (the OpenSSH agent service is off)")
            })?;
    offer_agent_keys(handle, user, &mut agent, label).await
}

#[cfg(not(any(unix, windows)))]
async fn authenticate_with_agent(
    handle: &mut client::Handle<BastionKey>,
    user: &str,
    label: &str,
) -> Result<(), String> {
    let _ = (handle, user);
    Err(format!(
        "{label}: SSH agent is not supported on this system"
    ))
}

/// Offers each key the agent holds until the machine accepts one.
async fn offer_agent_keys<S>(
    handle: &mut client::Handle<BastionKey>,
    user: &str,
    agent: &mut russh::keys::agent::client::AgentClient<S>,
    label: &str,
) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    let identities = agent
        .request_identities()
        .await
        .map_err(|error| format!("{label}: the SSH agent did not list its keys: {error}"))?;
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten();
    for identity in identities {
        let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        if let Ok(AuthResult::Success) = handle
            .authenticate_publickey_with(user, key, hash, agent)
            .await
        {
            return Ok(());
        }
    }
    Err(format!(
        "{label}: the SSH agent holds no key this server accepts"
    ))
}

async fn forward_one(
    handle: Arc<client::Handle<BastionKey>>,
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
    use russh::server::{self, Auth};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
    /// An SSH server that lets anyone in, shows the key `key` holds, and passes
    /// each direct TCP connection it is asked for on to its address. `relays`
    /// counts those requests.
    async fn bastion(key: Arc<Mutex<PrivateKey>>, relays: Arc<AtomicUsize>) -> u16 {
        struct Anyone {
            relays: Arc<AtomicUsize>,
        }
        impl server::Handler for Anyone {
            type Error = russh::Error;

            async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
                Ok(Auth::Accept)
            }

            async fn channel_open_direct_tcpip(
                &mut self,
                channel: russh::Channel<server::Msg>,
                host_to_connect: &str,
                port_to_connect: u32,
                _originator_address: &str,
                _originator_port: u32,
                reply: server::ChannelOpenHandle,
                _session: &mut server::Session,
            ) -> Result<(), Self::Error> {
                self.relays.fetch_add(1, Ordering::SeqCst);
                reply.accept().await;
                let target = format!("{host_to_connect}:{port_to_connect}");
                tokio::spawn(async move {
                    if let Ok(mut upstream) = TcpStream::connect(target).await {
                        let mut stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                    }
                });
                Ok(())
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let config = Arc::new(server::Config {
                    keys: vec![key.lock().unwrap().clone()],
                    ..server::Config::default()
                });
                let relays = relays.clone();
                tokio::spawn(async move {
                    let anyone = Anyone { relays };
                    if let Ok(session) = server::run_stream(config, stream, anyone).await {
                        let _ = session.await;
                    }
                });
            }
        });
        port
    }

    fn new_key() -> PrivateKey {
        PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).unwrap()
    }

    #[tokio::test]
    async fn a_bastion_that_shows_another_key_is_refused() {
        let dir = std::env::temp_dir().join(format!("flashdb-ssh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let own = dir.join("app/known_hosts");
        let user = dir.join("user_known_hosts");
        let known = || KnownHosts {
            own: own.clone(),
            user: Some(user.clone()),
        };
        let first = new_key();
        let shown = Arc::new(Mutex::new(first.clone()));
        let port = bastion(shown.clone(), Arc::new(AtomicUsize::new(0))).await;
        let settings = SshTunnelSettings {
            enabled: true,
            host: "127.0.0.1".into(),
            port,
            user: "alice".into(),
            auth_method: "password".into(),
            password: "secret".into(),
            ..Default::default()
        };
        let open = async || start_tunnel_with(&settings, "db.internal", 5432, known()).await;

        // A new server is trusted, and its key is saved.
        assert!(known().saved("127.0.0.1", port).is_none());
        open().await.unwrap();
        let saved = fingerprint(first.public_key());
        assert_eq!(known().saved("127.0.0.1", port), Some(saved.clone()));
        open().await.unwrap();

        // Another key on the same address is not.
        let second = new_key();
        *shown.lock().unwrap() = second.clone();
        let error = open().await.unwrap_err();
        assert!(error.contains("is not the one FlashDB saved"), "{error}");
        assert!(error.contains(&fingerprint(second.public_key())), "{error}");
        assert!(!error.contains("secret"));
        assert_eq!(known().saved("127.0.0.1", port), Some(saved));

        // Until the user forgets the old one.
        known().forget("127.0.0.1", port).unwrap();
        open().await.unwrap();

        // What the user's own SSH trusts counts too.
        known().forget("127.0.0.1", port).unwrap();
        learn_known_hosts_path("127.0.0.1", port, first.public_key(), &user).unwrap();
        let error = open().await.unwrap_err();
        assert!(error.contains("~/.ssh/known_hosts"), "{error}");
        assert!(known().saved("127.0.0.1", port).is_none());
        *shown.lock().unwrap() = first;
        open().await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A server that echoes back whatever it is sent.
    async fn echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut reader, mut writer) = socket.into_split();
                    let _ = tokio::io::copy(&mut reader, &mut writer).await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn a_password_is_not_sent_to_a_jump_host() {
        let dir = std::env::temp_dir().join(format!("flashdb-ssh-jump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let known = || KnownHosts {
            own: dir.join("app/known_hosts"),
            user: Some(dir.join("user_known_hosts")),
        };
        let key = Arc::new(Mutex::new(new_key()));
        let jump_relays = Arc::new(AtomicUsize::new(0));
        let bastion_relays = Arc::new(AtomicUsize::new(0));
        let jump_port = bastion(key.clone(), jump_relays.clone()).await;
        let bastion_port = bastion(key, bastion_relays.clone()).await;
        let target = echo_server().await;
        let settings = SshTunnelSettings {
            enabled: true,
            host: "127.0.0.1".into(),
            port: bastion_port,
            user: "alice".into(),
            auth_method: "password".into(),
            password: "secret".into(),
            jump: format!("127.0.0.1:{jump_port}"),
            ..Default::default()
        };
        let error = match start_tunnel_with(&settings, "127.0.0.1", target, known()).await {
            Ok(_) => panic!("a password must not reach a jump host"),
            Err(error) => error,
        };
        assert!(error.contains("sent only to the bastion"), "{error}");
        assert!(!error.contains("secret"));
        assert_eq!(jump_relays.load(Ordering::SeqCst), 0);
        assert_eq!(bastion_relays.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
