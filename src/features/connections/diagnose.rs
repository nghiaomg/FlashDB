//! The connection test, one step at a time, so a failure says where it is.

use crate::core::engine::drivers::Conn;
use crate::core::model::driver::ConnectionConfig;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::net::{TcpStream, lookup_host};

const NETWORK_TIMEOUT: Duration = Duration::from_secs(6);

fn step(name: &str, start: Instant, error: Option<&str>) -> Value {
    json!({
        "name": name,
        "ms": start.elapsed().as_millis() as u64,
        "error": error,
    })
}

/// Where the first network hop goes; `None` when there is nothing to probe.
fn first_hop(config: &ConnectionConfig) -> Option<(String, u16)> {
    let config = config.clone().normalized();
    // A file, or a name that stands for a list of servers.
    if config.driver.is_file()
        || config.options.contains_key("srv")
        || config.host.contains([',', '/'])
    {
        return None;
    }
    let (host, port) = match config.ssh_enabled {
        true => (config.ssh_host, config.ssh_port),
        false => (config.host, config.port),
    };
    (!host.is_empty()).then_some((host, port))
}

/// Name lookup and TCP reach of `host`, stopping at the first that fails.
async fn reach(host: &str, port: u16, steps: &mut Vec<Value>) -> Result<(), String> {
    let start = Instant::now();
    let resolved = match tokio::time::timeout(NETWORK_TIMEOUT, lookup_host((host, port))).await {
        Ok(Ok(addresses)) => Ok(addresses.collect::<Vec<_>>()),
        Ok(Err(error)) => Err(format!("failed to lookup {host}: {error}")),
        Err(_) => Err(format!("lookup of {host} timed out")),
    };
    steps.push(step(
        "dns",
        start,
        resolved.as_ref().err().map(String::as_str),
    ));
    let addresses = resolved?;

    let start = Instant::now();
    let connected =
        match tokio::time::timeout(NETWORK_TIMEOUT, TcpStream::connect(&addresses[..])).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(error)) => Err(format!("{host}:{port}: {error}")),
            Err(_) => Err(format!("{host}:{port}: connection timed out")),
        };
    steps.push(step(
        "tcp",
        start,
        connected.as_ref().err().map(String::as_str),
    ));
    connected
}

async fn attempt(
    config: &ConnectionConfig,
    steps: &mut Vec<Value>,
) -> Result<Option<String>, String> {
    if let Some((host, port)) = first_hop(config) {
        reach(&host, port, steps).await?;
    }
    let start = Instant::now();
    let opened = Conn::open(config).await;
    steps.push(step(
        "login",
        start,
        opened.as_ref().err().map(String::as_str),
    ));
    let conn = opened?;

    // One round trip on the open session: the delay every query pays.
    let start = Instant::now();
    let version = conn.server_version().await;
    steps.push(step(
        "query",
        start,
        version.as_ref().err().map(String::as_str),
    ));
    version
}

pub async fn connection_test(config: ConnectionConfig) -> Value {
    let mut steps = Vec::new();
    match attempt(&config, &mut steps).await {
        Ok(version) => json!({ "ok": true, "serverVersion": version, "steps": steps }),
        Err(error) => json!({ "ok": false, "error": error, "steps": steps }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::driver::Driver;

    #[tokio::test]
    async fn a_closed_port_fails_at_the_tcp_step() {
        // Bound and dropped, so nothing listens on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = ConnectionConfig {
            driver: Driver::Postgres,
            host: "127.0.0.1".into(),
            port,
            ..ConnectionConfig::default()
        };
        let reply = connection_test(config).await;
        assert_eq!(reply["ok"], false);
        let steps = reply["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2, "{reply}");
        assert!(steps[0]["error"].is_null());
        assert_eq!(steps[1]["name"], "tcp");
        assert!(steps[1]["error"].is_string());
    }
}
