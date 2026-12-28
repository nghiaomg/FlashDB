//! Connections from other tools, and this app's own file for a team. The team
//! file holds no passwords, so each person types theirs once. Passwords from
//! DBeaver and DataGrip are not read: DBeaver encrypts them, and DataGrip keeps
//! them in the IDE's keyring.

use crate::core::model::driver::Driver;
use crate::core::model::profile::{Profile, new_profile_id};
use crate::features::connections::connection_url::url_to_profile;
use serde_json::{Value, json};

const FORMAT: &str = "flashdb-connections";

/// The connections a file holds, and the ones that could not be read.
#[derive(Default)]
pub struct Import {
    pub profiles: Vec<Profile>,
    /// Each connection left out, with the reason.
    pub skipped: Vec<String>,
}

impl Import {
    /// Connections whose password is not in the file, so it is typed on connect.
    pub fn without_passwords(&self) -> usize {
        self.profiles
            .iter()
            .filter(|profile| profile.config.password.is_empty())
            .count()
    }
}

/// Reads a file of any kind this module knows. `None` when the file is none of them.
pub fn read(text: &str) -> Option<Import> {
    let text = text.trim_start();
    if text.starts_with('<') {
        return text.contains("<data-source").then(|| from_datagrip(text));
    }
    let value: Value = serde_json::from_str(text).ok()?;
    if value["format"] == FORMAT {
        Some(from_team(&value))
    } else if value["connections"].is_object() {
        Some(from_dbeaver(&value))
    } else {
        None
    }
}

fn from_dbeaver(value: &Value) -> Import {
    let mut import = Import::default();
    let Some(connections) = value["connections"].as_object() else {
        return import;
    };
    for item in connections.values() {
        let name = text(&item["name"]);
        let Some(driver) = dbeaver_driver(&text(&item["provider"])) else {
            import
                .skipped
                .push(format!("{name}: {}", text(&item["provider"])));
            continue;
        };
        let config = &item["configuration"];
        let host = text(&config["host"]);
        let profile = if host.is_empty() {
            // Only a JDBC address: read it the way a pasted URL is read.
            match url_to_profile(&jdbc_to_url(&text(&config["url"])), None) {
                Ok(found) => Some(found.profile),
                Err(_) => None,
            }
        } else {
            Some(Profile {
                config: crate::core::model::driver::ConnectionConfig {
                    id: new_profile_id(),
                    driver,
                    host,
                    port: port_of(&config["port"]).unwrap_or_else(|| driver.default_port()),
                    database: text(&config["database"]),
                    user: text(&config["user"]),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        match profile {
            Some(mut profile) => {
                profile.config.name = name;
                profile.config.id = new_profile_id();
                import.profiles.push(profile);
            }
            None => import.skipped.push(format!("{name}: no address")),
        }
    }
    import
}

fn from_datagrip(xml: &str) -> Import {
    let mut import = Import::default();
    let mut rest = xml;
    while let Some(start) = rest.find("<data-source ") {
        let end = rest[start..]
            .find("</data-source>")
            .map_or(rest.len(), |at| start + at);
        let block = &rest[start..end];
        let name = attribute(block, "name").unwrap_or_default();
        match element(block, "jdbc-url") {
            Some(url) => match url_to_profile(&jdbc_to_url(&url), None) {
                Ok(found) => {
                    let mut profile = found.profile;
                    profile.config.name = name;
                    profile.config.id = new_profile_id();
                    if profile.config.user.is_empty() {
                        profile.config.user = element(block, "user-name").unwrap_or_default();
                    }
                    import.profiles.push(profile);
                }
                Err(_) => import.skipped.push(format!("{name}: {url}")),
            },
            None => import.skipped.push(format!("{name}: no address")),
        }
        rest = &rest[end..];
    }
    import
}

fn from_team(value: &Value) -> Import {
    let mut import = Import::default();
    for item in value["connections"].as_array().into_iter().flatten() {
        match serde_json::from_value::<Profile>(item.clone()) {
            Ok(mut profile) => {
                profile.config.id = new_profile_id();
                import.profiles.push(profile);
            }
            Err(error) => import
                .skipped
                .push(format!("{}: {error}", text(&item["name"]))),
        }
    }
    import
}

/// The file to share with a team: every connection, with its passwords removed.
pub fn team_file(profiles: &[Profile]) -> String {
    let connections: Vec<Profile> = profiles.iter().map(without_secrets).collect();
    serde_json::to_string_pretty(&json!({
        "format": FORMAT,
        "version": 1,
        "connections": connections,
    }))
    .unwrap_or_default()
}

fn without_secrets(profile: &Profile) -> Profile {
    let mut clean = profile.clone();
    let config = &mut clean.config;
    config.password.clear();
    config.ssh_password.clear();
    config.ssh_passphrase.clear();
    config.options.retain(|key, _| {
        let key = key.to_ascii_lowercase();
        !["password", "secret", "token"]
            .iter()
            .any(|word| key.contains(word))
    });
    clean
}

fn dbeaver_driver(provider: &str) -> Option<Driver> {
    Some(match provider {
        "postgresql" => Driver::Postgres,
        "mysql" => Driver::MySql,
        "duckdb" => Driver::DuckDb,
        "clickhouse" => Driver::ClickHouse,
        "sqlite" => Driver::Sqlite,
        "mongodb" => Driver::MongoDb,
        "redis" => Driver::Redis,
        _ => return None,
    })
}

/// `jdbc:postgresql://host/db` becomes `postgresql://host/db`, which the URL reader takes.
fn jdbc_to_url(jdbc: &str) -> String {
    jdbc.strip_prefix("jdbc:").unwrap_or(jdbc).to_string()
}

/// A string field, or an empty one when absent.
fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// A port written as a number or as text, which DBeaver does both ways.
fn port_of(value: &Value) -> Option<u16> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .and_then(|port| u16::try_from(port).ok())
}

/// The value of an attribute on the first tag of `block`.
fn attribute(block: &str, name: &str) -> Option<String> {
    let tag = &block[..block.find('>')?];
    let marker = format!(" {name}=\"");
    let start = tag.find(&marker)? + marker.len();
    let end = tag[start..].find('"')? + start;
    Some(unescape(&tag[start..end]))
}

/// The text of the first element named `tag` in `block`.
fn element(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&format!("</{tag}>"))? + start;
    Some(unescape(block[start..end].trim()))
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbeaver_connections_keep_their_address_and_leave_out_unknown_drivers() {
        let text = r#"{
            "folders": {},
            "connections": {
                "a": {"name": "Shop", "provider": "postgresql",
                      "configuration": {"host": "db.local", "port": "5433",
                                        "database": "shop", "user": "app"}},
                "b": {"name": "Orders", "provider": "mysql",
                      "configuration": {"url": "jdbc:mysql://sql.local:3306/orders",
                                        "user": "ignored"}},
                "c": {"name": "Warehouse", "provider": "sqlserver",
                      "configuration": {"host": "mssql.local"}}
            }
        }"#;
        let import = read(text).unwrap();
        assert_eq!(import.profiles.len(), 2);
        assert_eq!(import.skipped.len(), 1);
        assert!(import.skipped[0].starts_with("Warehouse"));
        let shop = import
            .profiles
            .iter()
            .find(|p| p.config.name == "Shop")
            .unwrap();
        assert_eq!(shop.config.driver, Driver::Postgres);
        assert_eq!(shop.config.host, "db.local");
        assert_eq!(shop.config.port, 5433);
        assert_eq!(shop.config.user, "app");
        assert!(shop.config.password.is_empty());
        let orders = import
            .profiles
            .iter()
            .find(|p| p.config.name == "Orders")
            .unwrap();
        assert_eq!(orders.config.driver, Driver::MySql);
        assert_eq!(orders.config.host, "sql.local");
        assert_eq!(import.without_passwords(), 2);
    }

    #[test]
    fn datagrip_sources_are_read_from_their_jdbc_addresses() {
        let xml = r#"<?xml version="1.0"?>
<project version="4">
  <component name="DataSourceManagerImpl">
    <data-source name="Shop &amp; reports" uuid="x">
      <driver-ref>postgresql</driver-ref>
      <jdbc-url>jdbc:postgresql://localhost:5432/shop?sslmode=disable</jdbc-url>
      <user-name>reader</user-name>
    </data-source>
    <data-source name="Nothing" uuid="y">
      <driver-ref>sqlite</driver-ref>
    </data-source>
  </component>
</project>"#;
        let import = read(xml).unwrap();
        assert_eq!(import.profiles.len(), 1);
        assert_eq!(import.skipped.len(), 1);
        let shop = &import.profiles[0];
        assert_eq!(shop.config.name, "Shop & reports");
        assert_eq!(shop.config.driver, Driver::Postgres);
        assert_eq!(shop.config.host, "localhost");
        assert_eq!(shop.config.database, "shop");
        assert_eq!(shop.config.user, "reader");
    }

    #[test]
    fn the_team_file_has_no_passwords_and_imports_back_with_new_ids() {
        let mut profile = Profile::default();
        profile.config.id = "old".into();
        profile.config.name = "Shop".into();
        profile.config.host = "db.local".into();
        profile.config.password = "secret-pass".into();
        profile.config.ssh_password = "ssh-pass".into();
        profile.config.options.insert("apiToken".into(), "t".into());
        profile
            .config
            .options
            .insert("sslmode".into(), "require".into());

        let text = team_file(&[profile]);
        assert!(!text.contains("secret-pass"));
        assert!(!text.contains("ssh-pass"));
        assert!(!text.contains("apiToken"));
        assert!(text.contains("sslmode"));

        let import = read(&text).unwrap();
        assert_eq!(import.profiles.len(), 1);
        assert_ne!(import.profiles[0].config.id, "old");
        assert_eq!(import.profiles[0].config.host, "db.local");
        assert_eq!(import.without_passwords(), 1);
    }

    #[test]
    fn other_files_are_not_taken_for_connections() {
        assert!(read("{\"a\": 1}").is_none());
        assert!(read("SELECT 1;").is_none());
        assert!(read("<project></project>").is_none());
    }
}
