//! What to check first when a connection fails, read off the driver's message.

/// The i18n key suffix of the advice for `error`, if it looks like one of the
/// usual causes.
pub fn hint(error: &str) -> Option<&'static str> {
    let error = error.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| error.contains(needle));
    // Order matters: a TLS or login failure can also mention the host.
    if has(&["certificate", "tls", "ssl"]) {
        Some("tls")
    } else if has(&[
        "password authentication",
        "access denied",
        "authentication failed",
        "wrongpass",
        "noauth",
        "auth failed",
        "password missing",
    ]) {
        Some("auth")
    } else if has(&["does not exist", "unknown database"]) {
        Some("database")
    } else if has(&["refused"]) {
        Some("refused")
    } else if has(&["timed out", "timeout", "deadline"]) {
        Some("timeout")
    } else if has(&[
        "lookup",
        "name or service",
        "nodename",
        "no such host",
        "resolve",
    ]) {
        Some("host")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_usual_causes() {
        for (error, cause) in [
            ("password authentication failed for user \"a\"", "auth"),
            ("invalid configuration: password missing", "auth"),
            ("ERROR 1045: Access denied for user", "auth"),
            ("database \"x\" does not exist", "database"),
            ("Connection refused (os error 111)", "refused"),
            ("connection timed out", "timeout"),
            ("failed to lookup address information", "host"),
            ("invalid peer certificate", "tls"),
        ] {
            assert_eq!(hint(error), Some(cause), "{error}");
        }
        assert_eq!(hint("syntax error"), None);
    }
}
