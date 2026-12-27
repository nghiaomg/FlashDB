//! Keeps credentials out of error messages and logs.

/// Remove URI userinfo and `password=` parameters from free-form error text.
pub fn redact_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if let Some(remaining) = text[index..].find("://") {
            let scheme_start = index + remaining;
            let authority_start = scheme_start + 3;
            let mut authority_end = authority_start;
            while authority_end < bytes.len()
                && !matches!(
                    bytes[authority_end],
                    b'/' | b'?' | b'#' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\''
                )
            {
                authority_end += 1;
            }
            let authority = &text[authority_start..authority_end];
            if authority.contains('@') {
                out.push_str(&text[index..authority_start]);
                let after_at = authority.rfind('@').unwrap() + 1;
                out.push_str("[REDACTED]@");
                out.push_str(&authority[after_at..]);
                index = authority_end;
                continue;
            }
            out.push_str(&text[index..authority_end]);
            index = authority_end;
            continue;
        }
        break;
    }
    out.push_str(&text[index..]);

    // Also strip key/value spellings commonly emitted by URI parsers.
    let keys = ["password=", "pass=", "pwd="];
    let lowered = out.to_ascii_lowercase();
    let mut redacted = String::with_capacity(out.len());
    let mut cursor = 0usize;
    let mut index = 0usize;
    while index < lowered.len() {
        // Bytes, not text: `index` may stand inside a letter such as `ỗ`.
        let matched = keys
            .iter()
            .find(|key| lowered.as_bytes()[index..].starts_with(key.as_bytes()))
            .map(|key| key.len());
        if let Some(key_len) = matched {
            let value_start = index + key_len;
            let mut value_end = value_start;
            while value_end < lowered.len()
                && !matches!(
                    lowered.as_bytes()[value_end],
                    b'&' | b' ' | b',' | b';' | b'"' | b'\'' | b')'
                )
            {
                value_end += 1;
            }
            if value_end > value_start {
                redacted.push_str(&out[cursor..value_start]);
                redacted.push_str("[REDACTED]");
                cursor = value_end;
                index = value_end;
                continue;
            }
        }
        index += 1;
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
    fn text_beyond_ascii_is_redacted_not_a_crash() {
        assert_eq!(
            redact_credentials("Mỗi bảng có bao nhiêu dòng? 🙂"),
            "Mỗi bảng có bao nhiêu dòng? 🙂"
        );
        assert_eq!(
            redact_credentials("lỗi: PWD=mật-khẩu; máy chủ postgres://tôi:bí@máy/dữ"),
            "lỗi: PWD=[REDACTED]; máy chủ postgres://[REDACTED]@máy/dữ"
        );
    }
}
