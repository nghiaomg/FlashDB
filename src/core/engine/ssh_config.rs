//! The parts of OpenSSH's client config this app reads: `Host` blocks, and for
//! the host an alias names, its HostName, User, Port, IdentityFile and
//! ProxyJump. As in OpenSSH, the first value found for a keyword wins, except
//! IdentityFile, which keeps every one. `Match` blocks are not read.

/// What the config says about one host alias.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<String>,
    /// The raw ProxyJump value, such as `alice@jump.example:2222,second`.
    pub proxy_jump: Option<String>,
}

/// One `[user@]host[:port]` of a jump list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpHost {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// The settings `alias` gets from the config text.
pub fn resolve(config: &str, alias: &str) -> Resolved {
    let mut resolved = Resolved::default();
    // Options before the first `Host` line apply to every host.
    let mut applies = true;
    for line in config.lines() {
        let Some((key, value)) = split(line) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => applies = host_matches(value, alias),
            "match" => applies = false,
            _ if !applies => {}
            "hostname" => set_once(&mut resolved.host_name, value),
            "user" => set_once(&mut resolved.user, value),
            "port" => {
                if resolved.port.is_none() {
                    resolved.port = value.parse().ok();
                }
            }
            "identityfile" => resolved.identity_files.push(value.to_string()),
            "proxyjump" => set_once(&mut resolved.proxy_jump, value),
            _ => {}
        }
    }
    resolved
}

/// Reads a ProxyJump value. `none` and an empty value mean no jump.
pub fn parse_jump(list: &str) -> Result<Vec<JumpHost>, String> {
    let list = list.trim();
    if list.is_empty() || list.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    list.split(',').map(|hop| parse_hop(hop.trim())).collect()
}

fn parse_hop(hop: &str) -> Result<JumpHost, String> {
    let (user, rest) = match hop.rsplit_once('@') {
        Some((user, rest)) if !user.is_empty() => (Some(user.to_string()), rest),
        _ => (None, hop),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => {
            let port = port
                .parse::<u16>()
                .map_err(|_| format!("jump host port is not a number: {hop}"))?;
            (host, Some(port))
        }
        None => (rest, None),
    };
    if host.is_empty() {
        return Err(format!("jump host has no name: {hop}"));
    }
    if host.contains(':') {
        return Err("IPv6 jump hosts are not supported".to_string());
    }
    Ok(JumpHost {
        user,
        host: host.to_string(),
        port,
    })
}

fn set_once(slot: &mut Option<String>, value: &str) {
    if slot.is_none() {
        *slot = Some(value.to_string());
    }
}

/// A keyword and its value, from `Key value` or `Key=value`. Comments and
/// blank lines have none.
fn split(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let at = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = &line[..at];
    let value = line[at..]
        .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
        .trim();
    let value = value
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(value);
    Some((key, value))
}

/// Whether a `Host` line's patterns name `alias`. A `!` pattern that matches
/// rules the host out whatever else matches.
fn host_matches(patterns: &str, alias: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split_whitespace() {
        match pattern.strip_prefix('!') {
            Some(negated) if glob(negated, alias) => return false,
            Some(_) => {}
            None if glob(pattern, alias) => matched = true,
            None => {}
        }
    }
    matched
}

/// `*` and `?` wildcards, with host names compared without case.
fn glob(pattern: &str, text: &str) -> bool {
    fn matches(pattern: &[char], text: &[char]) -> bool {
        match pattern.split_first() {
            None => text.is_empty(),
            Some(('*', rest)) => (0..=text.len()).any(|skip| matches(rest, &text[skip..])),
            Some(('?', rest)) => !text.is_empty() && matches(rest, &text[1..]),
            Some((expected, rest)) => text.first() == Some(expected) && matches(rest, &text[1..]),
        }
    }
    let pattern: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let text: Vec<char> = text.to_ascii_lowercase().chars().collect();
    matches(&pattern, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "
        # Shared defaults
        ServerAliveInterval 30

        Host *.corp !build.corp
          User deploy
          ProxyJump bastion.corp:2222

        Host db-prod
          HostName 10.0.0.12
          Port=5433
          User alice
          IdentityFile ~/.ssh/prod
          IdentityFile \"~/.ssh/backup\"
          User someone-else

        Match host lab
          User ignored

        Host build.corp
          HostName build-internal
    ";

    #[test]
    fn the_first_value_of_a_keyword_wins_and_identity_files_accumulate() {
        let resolved = resolve(CONFIG, "db-prod");
        assert_eq!(resolved.host_name.as_deref(), Some("10.0.0.12"));
        assert_eq!(resolved.user.as_deref(), Some("alice"));
        assert_eq!(resolved.port, Some(5433));
        assert_eq!(
            resolved.identity_files,
            vec!["~/.ssh/prod".to_string(), "~/.ssh/backup".to_string()]
        );
    }

    #[test]
    fn wildcard_blocks_apply_and_negated_patterns_exclude_hosts() {
        let app = resolve(CONFIG, "web.corp");
        assert_eq!(app.user.as_deref(), Some("deploy"));
        assert_eq!(app.proxy_jump.as_deref(), Some("bastion.corp:2222"));
        assert_eq!(app.host_name, None);

        // `build.corp` matches `*.corp` but the `!build.corp` exclusion is in
        // that same block, so the block does not apply to it at all.
        let build = resolve(CONFIG, "build.corp");
        assert_eq!(build.user, None);
        assert_eq!(build.host_name.as_deref(), Some("build-internal"));
    }

    #[test]
    fn a_host_no_block_names_gets_nothing_and_match_blocks_are_skipped() {
        let resolved = resolve(CONFIG, "elsewhere.example");
        assert_eq!(resolved, Resolved::default());
    }

    #[test]
    fn globs_match_without_case_and_only_their_own_length() {
        assert!(glob("*.corp", "APP.Corp"));
        assert!(glob("db-?", "db-1"));
        assert!(!glob("db-?", "db-10"));
        assert!(glob("*", ""));
        assert!(!glob("db", "db2"));
    }

    #[test]
    fn a_jump_list_reads_each_hop_and_none_means_no_jump() {
        let hops = parse_jump("alice@bastion.example:2222, inner").unwrap();
        assert_eq!(
            hops,
            vec![
                JumpHost {
                    user: Some("alice".into()),
                    host: "bastion.example".into(),
                    port: Some(2222),
                },
                JumpHost {
                    user: None,
                    host: "inner".into(),
                    port: None,
                },
            ]
        );
        assert!(parse_jump("none").unwrap().is_empty());
        assert!(parse_jump("  ").unwrap().is_empty());
    }

    #[test]
    fn a_bad_jump_host_is_reported_not_guessed() {
        assert!(parse_jump("bastion:port").unwrap_err().contains("port"));
        assert!(parse_jump(":22").is_err());
        assert!(parse_jump("[::1]:22").is_err());
    }
}
