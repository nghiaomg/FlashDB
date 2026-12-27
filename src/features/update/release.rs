//! The newest published release, and which of its files fits this copy.

use serde_json::Value;
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/nghiaomg/FlashDB/releases/latest";
/// Every file of a release is served from here; anything else is ignored.
const DOWNLOADS: &str = "https://github.com/nghiaomg/flashdb/releases/download/";
const PAGES: &str = "https://github.com/nghiaomg/flashdb/releases/";

/// `major.minor.patch`; the order of the fields is the order of versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// `v0.1.7` or `0.1.7`. Anything else, a pre-release included, is `None`.
pub fn parse_version(text: &str) -> Option<Version> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = Version(next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// The version of the running program.
pub fn current() -> Version {
    parse_version(env!("CARGO_PKG_VERSION")).expect("the package version is x.y.z")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    /// The release's page, for what changed and for a download by hand.
    pub page: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

fn starts_with_ignoring_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// Reads GitHub's answer about one release.
pub fn parse_release(reply: &Value) -> Option<Release> {
    if reply["draft"].as_bool() == Some(true) || reply["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let version = parse_version(reply["tag_name"].as_str()?)?;
    let page = reply["html_url"]
        .as_str()
        .filter(|url| starts_with_ignoring_case(url, PAGES))?;
    let assets = reply["assets"]
        .as_array()?
        .iter()
        .filter_map(|asset| {
            let url = asset["browser_download_url"].as_str()?;
            starts_with_ignoring_case(url, DOWNLOADS).then(|| Asset {
                name: asset["name"].as_str().unwrap_or_default().to_string(),
                url: url.to_string(),
                size: asset["size"].as_u64().unwrap_or(0),
            })
        })
        .collect();
    Some(Release {
        version,
        page: page.to_string(),
        assets,
    })
}

/// A client for GitHub: HTTPS only, and it says nothing but the app's name.
pub(crate) fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        // The tests serve files from this computer over plain HTTP.
        .https_only(!cfg!(test))
        .user_agent(concat!("FlashDB/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())
}

/// The newest published release.
pub async fn latest() -> Result<Release, String> {
    let response = client()?
        .get(LATEST)
        .header("accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let body = response.bytes().await.map_err(|error| error.to_string())?;
    serde_json::from_slice(&body)
        .ok()
        .as_ref()
        .and_then(parse_release)
        .ok_or_else(|| "the release could not be read".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(parse_version("v0.1.10") > parse_version("0.1.9"));
        assert!(parse_version("v1.0.0") > parse_version("v0.99.99"));
        for other in ["", "v1", "1.2", "1.2.3.4", "v1.2.3-beta", "draft-1"] {
            assert_eq!(parse_version(other), None, "{other}");
        }
    }

    #[test]
    fn only_files_of_this_repository_are_taken() {
        let reply = json!({
            "tag_name": "v9.0.0",
            "html_url": "https://github.com/nghiaomg/FlashDB/releases/tag/v9.0.0",
            "assets": [
                {"name": "a", "size": 3,
                 "browser_download_url": "https://github.com/nghiaomg/FlashDB/releases/download/v9.0.0/a"},
                {"name": "b", "size": 3,
                 "browser_download_url": "https://example.com/nghiaomg/FlashDB/releases/download/v9.0.0/b"},
            ],
        });
        let release = parse_release(&reply).unwrap();
        assert_eq!(release.version, Version(9, 0, 0));
        assert_eq!(release.assets.len(), 1);
        assert!(release.asset("b").is_none());

        for (key, value) in [("draft", json!(true)), ("prerelease", json!(true))] {
            let mut hidden = reply.clone();
            hidden[key] = value;
            assert_eq!(parse_release(&hidden), None);
        }
        let mut elsewhere = reply;
        elsewhere["html_url"] = json!("https://example.com/");
        assert_eq!(parse_release(&elsewhere), None);
    }
}
