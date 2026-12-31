//! The figures the Redis server monitor shows. The driver reads them with INFO,
//! SLOWLOG GET and PUBSUB, and nothing that changes the server. This module turns
//! those replies into figures, and masks the arguments of a slow command that
//! name a secret.

use crate::core::security::secrets::is_secret_name;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// What a secret argument shows as in the slow log.
const MASK: &str = "•••";

/// One database of the keyspace, from its `dbN:` line in INFO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbStat {
    pub name: String,
    pub keys: u64,
    /// Keys that have an expiry set.
    pub expires: u64,
    /// The average expiry of those keys, in milliseconds.
    pub avg_ttl_ms: u64,
}

/// One entry of the slow log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowEntry {
    pub id: i64,
    /// When the command ran, in seconds since the Unix epoch.
    pub time_secs: i64,
    pub duration_us: u64,
    /// The command and its arguments, with the secrets among them masked.
    pub command: String,
}

/// An active pub/sub channel and how many clients listen to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub name: String,
    pub subscribers: u64,
}

/// The server figures the monitor shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerOverview {
    pub version: String,
    /// `standalone`, `cluster` or `sentinel`.
    pub mode: String,
    /// `master`, or `slave` for a replica.
    pub role: String,
    pub uptime_secs: u64,
    pub connected_clients: u64,
    pub blocked_clients: u64,
    pub used_memory: u64,
    pub used_memory_peak: u64,
    /// The memory limit in bytes, or 0 when there is none.
    pub max_memory: u64,
    pub ops_per_sec: u64,
    pub total_commands: u64,
    pub keyspace_hits: u64,
    pub keyspace_misses: u64,
    pub expired_keys: u64,
    pub evicted_keys: u64,
    pub connected_replicas: u64,
    pub databases: Vec<DbStat>,
    /// The newest slow commands, newest first.
    pub slowlog: Vec<SlowEntry>,
    /// The first channels by name, with their listeners.
    pub channels: Vec<Channel>,
    /// Every active channel, which `channels` may cut short.
    pub channel_total: u64,
}

impl ServerOverview {
    /// The share of key lookups that found a key, or `None` before any lookup.
    pub fn hit_rate(&self) -> Option<f64> {
        let lookups = self.keyspace_hits + self.keyspace_misses;
        (lookups > 0).then(|| self.keyspace_hits as f64 / lookups as f64)
    }
}

/// The fields of an INFO reply, by name. Sections are not kept apart: the names
/// are unique, except the `dbN` lines, which `databases` reads.
pub fn parse_info(text: &str) -> HashMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

fn number(info: &HashMap<String, String>, name: &str) -> u64 {
    info.get(name)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn text(info: &HashMap<String, String>, name: &str) -> String {
    info.get(name).cloned().unwrap_or_default()
}

/// The `dbN` lines, such as `db5:keys=3,expires=1,avg_ttl=500`, by database number.
fn databases(info: &HashMap<String, String>) -> Vec<DbStat> {
    let mut found: Vec<(u32, DbStat)> = info
        .iter()
        .filter_map(|(name, value)| {
            let db: u32 = name.strip_prefix("db")?.parse().ok()?;
            let fields: HashMap<&str, &str> = value
                .split(',')
                .filter_map(|pair| pair.split_once('='))
                .collect();
            let field = |key: &str| {
                fields
                    .get(key)
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            Some((
                db,
                DbStat {
                    name: name.clone(),
                    keys: field("keys"),
                    expires: field("expires"),
                    avg_ttl_ms: field("avg_ttl"),
                },
            ))
        })
        .collect();
    found.sort_by_key(|(db, _)| *db);
    found.into_iter().map(|(_, stat)| stat).collect()
}

/// The overview from the parsed INFO fields, the slow log and the active channels.
pub fn overview(
    info: &HashMap<String, String>,
    slowlog: Vec<SlowEntry>,
    channels: Vec<Channel>,
    channel_total: u64,
) -> ServerOverview {
    ServerOverview {
        version: text(info, "redis_version"),
        mode: text(info, "redis_mode"),
        role: text(info, "role"),
        uptime_secs: number(info, "uptime_in_seconds"),
        connected_clients: number(info, "connected_clients"),
        blocked_clients: number(info, "blocked_clients"),
        used_memory: number(info, "used_memory"),
        used_memory_peak: number(info, "used_memory_peak"),
        max_memory: number(info, "maxmemory"),
        ops_per_sec: number(info, "instantaneous_ops_per_sec"),
        total_commands: number(info, "total_commands_processed"),
        keyspace_hits: number(info, "keyspace_hits"),
        keyspace_misses: number(info, "keyspace_misses"),
        expired_keys: number(info, "expired_keys"),
        evicted_keys: number(info, "evicted_keys"),
        connected_replicas: number(info, "connected_slaves"),
        databases: databases(info),
        slowlog,
        channels,
        channel_total,
    }
}

/// Whether an argument names a secret. The argument after it, and every one after
/// that, is then masked.
fn names_secret(arg: &str) -> bool {
    is_secret_name(arg)
        || ["auth", "requirepass", "masterauth"]
            .iter()
            .any(|word| arg.eq_ignore_ascii_case(word))
}

/// The command a slow-log entry ran, with what follows a secret argument masked:
/// `SET token abc` shows as `SET token •••`.
pub fn command_text(args: &[String]) -> String {
    let mut hiding = false;
    args.iter()
        .map(|arg| {
            if hiding {
                return MASK.to_string();
            }
            hiding = names_secret(arg);
            arg.clone()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "# Server\r\nredis_version:7.0.15\r\nredis_mode:standalone\r\nuptime_in_seconds:7500\r\n\r\n# Clients\r\nconnected_clients:4\r\nblocked_clients:1\r\n\r\n# Memory\r\nused_memory:1048576\r\nused_memory_peak:2097152\r\nmaxmemory:0\r\n\r\n# Stats\r\ntotal_commands_processed:900\r\ninstantaneous_ops_per_sec:12\r\nkeyspace_hits:30\r\nkeyspace_misses:10\r\nexpired_keys:2\r\nevicted_keys:0\r\n\r\n# Replication\r\nrole:master\r\nconnected_slaves:1\r\n\r\n# Keyspace\r\ndb5:keys=3,expires=1,avg_ttl=5000\r\ndb0:keys=7,expires=0,avg_ttl=0\r\n";

    #[test]
    fn info_fields_and_databases_are_read_by_name() {
        let overview = overview(&parse_info(INFO), Vec::new(), Vec::new(), 0);
        assert_eq!(overview.version, "7.0.15");
        assert_eq!(overview.mode, "standalone");
        assert_eq!(overview.role, "master");
        assert_eq!(overview.uptime_secs, 7500);
        assert_eq!(
            (overview.connected_clients, overview.blocked_clients),
            (4, 1)
        );
        assert_eq!(
            (
                overview.used_memory,
                overview.used_memory_peak,
                overview.max_memory
            ),
            (1_048_576, 2_097_152, 0)
        );
        assert_eq!(overview.ops_per_sec, 12);
        assert_eq!(overview.connected_replicas, 1);
        assert_eq!(
            overview.databases,
            vec![
                DbStat {
                    name: "db0".into(),
                    keys: 7,
                    expires: 0,
                    avg_ttl_ms: 0
                },
                DbStat {
                    name: "db5".into(),
                    keys: 3,
                    expires: 1,
                    avg_ttl_ms: 5000
                },
            ]
        );
        assert_eq!(overview.databases.iter().map(|db| db.keys).sum::<u64>(), 10);
    }

    #[test]
    fn the_hit_rate_is_the_share_of_lookups_that_found_a_key() {
        let overview = overview(&parse_info(INFO), Vec::new(), Vec::new(), 0);
        assert_eq!(overview.hit_rate(), Some(0.75));
        assert_eq!(ServerOverview::default().hit_rate(), None);
    }

    #[test]
    fn a_secret_argument_and_every_one_after_it_is_masked() {
        let args = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(
            command_text(&args("SET token abc EX 60")),
            "SET token ••• ••• •••"
        );
        assert_eq!(command_text(&args("AUTH default pw")), "AUTH ••• •••");
        assert_eq!(
            command_text(&args("HSET login password hunter2")),
            "HSET login password •••"
        );
        assert_eq!(
            command_text(&args("HSET users alice 42")),
            "HSET users alice 42"
        );
    }

    #[test]
    fn a_missing_field_reads_as_zero_and_no_database_is_invented() {
        let overview = overview(
            &parse_info("# Server\nredis_version:6.2.7\n"),
            Vec::new(),
            Vec::new(),
            0,
        );
        assert_eq!(overview.version, "6.2.7");
        assert_eq!(overview.ops_per_sec, 0);
        assert!(overview.databases.is_empty());
    }
}
