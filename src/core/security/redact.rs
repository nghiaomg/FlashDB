//! Keeps credentials out of error messages and logs.

/// Remove URI userinfo and secret `key=value` pairs from free-form text.
///
/// Userinfo runs to the last `@` of its token, so a password with `#`, `/` or
/// `?` in it is still removed. A secret value runs to the next space, quote,
/// `&` or `)`, so `password=ab;cd` loses both halves.
pub fn redact_credentials(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while let Some(found) = text[index..].find("://") {
        let authority_start = index + found + 3;
        let mut end = authority_start;
        while end < bytes.len()
            && !matches!(
                bytes[end],
                b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')' | b'>'
            )
        {
            end += 1;
        }
        match text[authority_start..end].rfind('@') {
            Some(at) => {
                out.push_str(&text[index..authority_start]);
                out.push_str("[REDACTED]@");
                index = authority_start + at + 1;
            }
            None => {
                out.push_str(&text[index..end]);
                index = end;
            }
        }
    }
    out.push_str(&text[index..]);

    const KEYS: [&str; 8] = [
        "password=",
        "passwd=",
        "pass=",
        "pwd=",
        "secret=",
        "token=",
        "api_key=",
        "apikey=",
    ];
    let lowered = out.to_ascii_lowercase();
    let lowered = lowered.as_bytes();
    let mut redacted = String::with_capacity(out.len());
    let mut cursor = 0usize;
    let mut at = 0usize;
    while at < lowered.len() {
        let matched = KEYS
            .iter()
            .find(|key| lowered[at..].starts_with(key.as_bytes()))
            .map(|key| key.len());
        if let Some(key_len) = matched {
            let value_start = at + key_len;
            let mut value_end = value_start;
            while value_end < lowered.len()
                && !matches!(
                    lowered[value_end],
                    b'&' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')'
                )
            {
                value_end += 1;
            }
            if value_end > value_start {
                redacted.push_str(&out[cursor..value_start]);
                redacted.push_str("[REDACTED]");
                cursor = value_end;
                at = value_end;
                continue;
            }
        }
        at += 1;
    }
    redacted.push_str(&out[cursor..]);
    redacted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_redaction_strips_userinfo_and_password_parameters() {
        let raw = "connect to postgresql://alice:hunter2@db.example:5432/app failed: password=hunter2&tls=true";
        let redacted = redact_credentials(raw);
        assert!(!redacted.contains("hunter2"));
        assert!(redacted.contains("[REDACTED]@db.example:5432/app"));
        assert!(redacted.contains("password=[REDACTED]"));
        assert!(redacted.contains("tls=true"));
    }

    #[test]
    fn passwords_with_url_or_key_value_delimiters_are_removed() {
        let raw = "mysql://app:s3cr#t@db.internal/shop and password=ab;cd, token=xyz";
        let redacted = redact_credentials(raw);
        assert!(!redacted.contains("s3cr"));
        assert!(!redacted.contains("cd,"));
        assert!(!redacted.contains("xyz"));
        assert!(redacted.contains("[REDACTED]@db.internal/shop"));
    }

    #[test]
    fn text_beyond_ascii_is_redacted_not_a_crash() {
        assert_eq!(
            redact_credentials("Mỗi bảng có bao nhiêu dòng? 🙂"),
            "Mỗi bảng có bao nhiêu dòng? 🙂"
        );
        assert_eq!(
            redact_credentials("lỗi: PWD=mật-khẩu; máy chủ postgres://tôi:bí@máy/dữ"),
            "lỗi: PWD=[REDACTED] máy chủ postgres://[REDACTED]@máy/dữ"
        );
    }
}
