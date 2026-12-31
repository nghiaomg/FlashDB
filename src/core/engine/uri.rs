//! Building the connection URIs of MongoDB and Redis.

use crate::core::model::driver::ConnectionConfig;

/// URI escaping shared by the MongoDB and Redis URI builders.
pub fn uri_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Options that can disable TLS verification or turn TLS off are never
/// forwarded into a driver URI.
pub fn is_forbidden_uri_option(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "tlsallowinvalidcertificates"
            | "tlsallowinvalidhostnames"
            | "tlsinsecure"
            | "tlsdisablecertificatevalidation"
            | "sslverifycertificate"
            | "sslverifyhostname"
            | "allowinvalidcerts"
            | "insecuretls"
    )
}

/// Build a sanitized, fully encoded list of URI query parameters.
pub fn sanitize_uri_options(
    config: &ConnectionConfig,
    force_tls: bool,
) -> Result<Vec<(String, String)>, String> {
    let mut params: Vec<(String, String)> = Vec::new();
    for (key, value) in &config.options {
        if is_forbidden_uri_option(key) {
            return Err(format!("connection option `{key}` is not allowed"));
        }
        // These mechanisms fetch a token from the machine's cloud metadata
        // service, or from a host the connection names, so a shared file could
        // make the app send that token somewhere. Passwords still work.
        let lowered = key.to_ascii_lowercase();
        if lowered == "authmechanismproperties"
            || (lowered == "authmechanism"
                && matches!(
                    value.to_ascii_uppercase().as_str(),
                    "MONGODB-OIDC" | "MONGODB-AWS"
                ))
        {
            return Err(format!("connection option `{key}` is not allowed"));
        }
        if force_tls && key.eq_ignore_ascii_case("tls") {
            continue;
        }
        params.push((uri_encode(key), uri_encode(value)));
    }
    if force_tls
        && !params
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("tls"))
    {
        params.push(("tls".to_string(), "true".to_string()));
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::driver::SslSetting;

    #[test]
    fn uri_options_block_tls_downgrade_and_encode_values() {
        let mut config = ConnectionConfig {
            ssl: Some(SslSetting::Bool(true)),
            ..Default::default()
        };
        config.options.insert(
            "tlsAllowInvalidCertificates".to_string(),
            "true".to_string(),
        );
        assert!(sanitize_uri_options(&config, true).is_err());

        config.options.clear();
        config
            .options
            .insert("tls".to_string(), "false".to_string());
        config
            .options
            .insert("app name".to_string(), "a&b".to_string());
        let params = sanitize_uri_options(&config, true).unwrap();
        assert_eq!(params.len(), 2);
        assert!(
            params
                .iter()
                .any(|(key, value)| key == "tls" && value == "true")
        );
        assert!(
            params
                .iter()
                .any(|(key, value)| key == "app%20name" && value == "a%26b")
        );
    }
}

#[cfg(test)]
mod mechanism_tests {
    use super::*;

    fn with(options: &[(&str, &str)]) -> ConnectionConfig {
        ConnectionConfig {
            options: options
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..ConnectionConfig::default()
        }
    }

    #[test]
    fn token_fetching_mechanisms_are_refused_but_passwords_are_not() {
        for options in [
            vec![("authMechanism", "MONGODB-OIDC")],
            vec![("authMechanism", "mongodb-aws")],
            vec![("authMechanismProperties", "ENVIRONMENT:gcp")],
        ] {
            assert!(
                sanitize_uri_options(&with(&options), false).is_err(),
                "{options:?}"
            );
        }
        assert!(sanitize_uri_options(&with(&[("authMechanism", "SCRAM-SHA-256")]), false).is_ok());
    }
}
