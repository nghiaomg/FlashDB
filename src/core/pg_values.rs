//! PostgreSQL values as text and on the wire: arrays, intervals, dates and bytes.

use serde_json::{Value, json};

pub fn parse_pg_array(input: &str) -> Option<Vec<Option<String>>> {
    let text = input.trim();
    if !text.starts_with('{') || !text.ends_with('}') {
        return None;
    }
    let inner = &text[1..text.len() - 1];
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    if inner.contains('{') {
        return None;
    }
    let chars: Vec<char> = inner.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == ',' {
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            i += 1;
            let mut value = String::new();
            while i < chars.len() {
                match chars[i] {
                    '\\' if i + 1 < chars.len() => {
                        value.push(chars[i + 1]);
                        i += 2;
                    }
                    '"' => {
                        i += 1;
                        break;
                    }
                    c => {
                        value.push(c);
                        i += 1;
                    }
                }
            }
            out.push(Some(value));
        } else {
            let mut value = String::new();
            while i < chars.len() && chars[i] != ',' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    value.push(chars[i + 1]);
                    i += 2;
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
            let trimmed = value.trim().to_string();
            if trimmed.eq_ignore_ascii_case("NULL") {
                out.push(None);
            } else {
                out.push(Some(trimmed));
            }
        }
        while i < chars.len() && chars[i] != ',' {
            i += 1;
        }
    }
    Some(out)
}

pub fn pg_array_element_oid(oid: u32) -> Option<u32> {
    let element = match oid {
        1000 => 16,
        1001 => 17,
        1003 => 19,
        1005 => 21,
        1007 => 23,
        1009 => 25,
        1014 => 1042,
        1015 => 1043,
        1016 => 20,
        1021 => 700,
        1022 => 701,
        1028 => 26,
        1040 => 829,
        1041 => 650,
        1115 => 1114,
        1182 => 1082,
        1183 => 1083,
        1184 => 1184,
        1185 => 1184,
        1187 => 1186,
        1231 => 1700,
        1270 => 1266,
        199 => 114,
        2951 => 2950,
        3807 => 3802,
        _ => return None,
    };
    Some(element)
}

pub fn decode_pg_text(oid: u32, text: &str) -> Value {
    match oid {
        16 => Value::Bool(matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "t" | "true" | "1" | "y" | "yes" | "on"
        )),
        20 => Value::String(text.to_string()),
        21 | 23 | 26 | 27 => text
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(text.to_string())),
        700 | 701 => text
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(text.to_string())),
        1700 => Value::String(text.to_string()),
        114 | 3802 => {
            serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
        }
        1186 => decode_pg_interval(text),
        _ => {
            if let Some(element_oid) = pg_array_element_oid(oid) {
                if let Some(items) = parse_pg_array(text) {
                    return Value::Array(
                        items
                            .into_iter()
                            .map(|item| match item {
                                Some(v) => decode_pg_text(element_oid, &v),
                                None => Value::Null,
                            })
                            .collect(),
                    );
                }
            }
            Value::String(text.to_string())
        }
    }
}

pub(crate) fn interval_json(months: i64, days: i64, micros: i64) -> Value {
    json!({
        "__interval": {
            "months": months,
            "days": days,
            "micros": micros
        }
    })
}

pub fn decode_pg_interval(text: &str) -> Value {
    match parse_interval(text) {
        Some((months, days, micros)) => interval_json(months, days, micros),
        None => Value::String(text.to_string()),
    }
}

fn parse_interval(text: &str) -> Option<(i64, i64, i64)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let unsigned = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if unsigned.starts_with('P') || unsigned.starts_with('p') {
        parse_iso_interval(trimmed)
    } else {
        parse_word_interval(trimmed)
    }
}

fn take_number(buf: &mut String) -> Option<f64> {
    if buf.is_empty() {
        return None;
    }
    let value = buf.parse::<f64>().ok()?;
    buf.clear();
    Some(value)
}

fn parse_iso_interval(text: &str) -> Option<(i64, i64, i64)> {
    let (sign, body) = match text.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, text),
    };
    let body = body.strip_prefix('P').or_else(|| body.strip_prefix('p'))?;
    let mut months = 0f64;
    let mut days = 0f64;
    let mut micros = 0f64;
    let mut buf = String::new();
    let mut in_time = false;
    let mut any = false;
    for ch in body.chars() {
        match ch {
            'T' | 't' => {
                if !buf.is_empty() {
                    return None;
                }
                in_time = true;
            }
            'Y' | 'y' => {
                let n = take_number(&mut buf)?;
                months += n * 12.0;
                any = true;
            }
            'M' | 'm' => {
                let n = take_number(&mut buf)?;
                if in_time {
                    micros += n * 60_000_000.0;
                } else {
                    months += n;
                }
                any = true;
            }
            'W' | 'w' => {
                let n = take_number(&mut buf)?;
                days += n * 7.0;
                any = true;
            }
            'D' | 'd' => {
                let n = take_number(&mut buf)?;
                days += n;
                any = true;
            }
            'H' | 'h' => {
                let n = take_number(&mut buf)?;
                micros += n * 3_600_000_000.0;
                any = true;
            }
            'S' | 's' => {
                let n = take_number(&mut buf)?;
                micros += n * 1_000_000.0;
                any = true;
            }
            c if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' => buf.push(c),
            _ => return None,
        }
    }
    if !buf.is_empty() || !any {
        return None;
    }
    Some((
        sign * months as i64,
        sign * days as i64,
        sign * micros as i64,
    ))
}

fn parse_hms(token: &str) -> Option<i64> {
    let negative = token.starts_with('-');
    let body = token.strip_prefix('-').unwrap_or(token);
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let hours: f64 = parts[0].parse().ok()?;
    let minutes: f64 = parts[1].parse().ok()?;
    let seconds: f64 = if parts.len() == 3 {
        parts[2].parse().ok()?
    } else {
        0.0
    };
    let micros = (hours * 3600.0 + minutes * 60.0 + seconds) * 1_000_000.0;
    let micros = micros.round() as i64;
    Some(if negative { -micros } else { micros })
}

fn parse_word_interval(text: &str) -> Option<(i64, i64, i64)> {
    let mut body = text.trim();
    if let Some(rest) = body.strip_prefix('@') {
        body = rest.trim();
    }
    let negative = body.ends_with("ago");
    if negative {
        body = body[..body.len().saturating_sub(3)].trim_end();
    }
    let mut months = 0f64;
    let mut days = 0f64;
    let mut micros = 0f64;
    let mut found = false;
    let tokens: Vec<&str> = body.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() {
        if let Some(hms) = parse_hms(tokens[i]) {
            micros += hms as f64;
            found = true;
            i += 1;
            continue;
        }
        let number: f64 = match tokens[i].parse() {
            Ok(v) => v,
            Err(_) => return None,
        };
        if i + 1 >= tokens.len() {
            return None;
        }
        let unit = tokens[i + 1].trim_end_matches('s').to_ascii_lowercase();
        match unit.as_str() {
            "year" => months += number * 12.0,
            "mon" | "month" => months += number,
            "week" => days += number * 7.0,
            "day" => days += number,
            "hour" => micros += number * 3_600_000_000.0,
            "min" | "minute" => micros += number * 60_000_000.0,
            "sec" | "second" => micros += number * 1_000_000.0,
            _ => return None,
        }
        found = true;
        i += 2;
    }
    if !found {
        return None;
    }
    let sign = if negative { -1.0 } else { 1.0 };
    Some((
        (months * sign) as i64,
        (days * sign) as i64,
        (micros * sign) as i64,
    ))
}

pub fn parse_pg_count(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

pub fn format_date_days(days: i32) -> String {
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn format_time_micros(total: i64) -> String {
    let negative = total < 0;
    let value = total.unsigned_abs();
    let hours = value / 3_600_000_000;
    let minutes = (value / 60_000_000) % 60;
    let seconds = (value / 1_000_000) % 60;
    let micros = value % 1_000_000;
    let sign = if negative { "-" } else { "" };
    if micros == 0 {
        format!("{sign}{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{micros:06}")
    }
}

pub fn format_timestamp_micros(micros: i64) -> String {
    let days = micros.div_euclid(86_400_000_000);
    let rem = micros.rem_euclid(86_400_000_000);
    format!(
        "{} {}",
        format_date_days(days.clamp(i32::MIN as i64, i32::MAX as i64) as i32),
        format_time_micros(rem)
    )
}

pub fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("\\x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_array_literal_parsing() {
        assert_eq!(
            parse_pg_array("{1,2,NULL}"),
            Some(vec![Some("1".into()), Some("2".into()), None])
        );
        assert_eq!(
            parse_pg_array(r#"{"a \"b\"","c,d","NULL"}"#),
            Some(vec![
                Some(r#"a "b""#.into()),
                Some("c,d".into()),
                Some("NULL".into())
            ])
        );
        assert_eq!(parse_pg_array("{}"), Some(Vec::new()));
        assert_eq!(parse_pg_array("not an array"), None);
    }

    #[test]
    fn pg_text_values_decode_by_type() {
        assert_eq!(decode_pg_text(23, "42"), json!(42));
        assert_eq!(
            decode_pg_text(20, "9007199254740993"),
            json!("9007199254740993")
        );
        assert_eq!(decode_pg_text(16, "t"), json!(true));
        assert_eq!(decode_pg_text(16, "f"), json!(false));
        assert_eq!(decode_pg_text(114, r#"{"a":[1,2]}"#), json!({"a":[1,2]}));
        assert_eq!(decode_pg_text(1007, "{1,2,NULL}"), json!([1, 2, null]));
        assert_eq!(decode_pg_text(1700, "12.500"), json!("12.500"));
        assert_eq!(decode_pg_text(25, "hello"), json!("hello"));
        assert_eq!(
            decode_pg_text(1009, r#"{"a b",NULL,"c,d"}"#),
            json!(["a b", null, "c,d"])
        );
        assert_eq!(
            decode_pg_text(1184, "2024-01-02 03:04:05+00"),
            json!("2024-01-02 03:04:05+00")
        );
    }

    #[test]
    fn pg_intervals_are_locale_neutral_on_the_wire() {
        let expected =
            json!({"__interval": {"months": 14, "days": 3, "micros": 14_706_789_000i64}});
        assert_eq!(
            decode_pg_text(1186, "1 year 2 mons 3 days 04:05:06.789"),
            expected
        );
        assert_eq!(
            decode_pg_text(1186, "@ 1 year 2 mons 3 days 04:05:06.789"),
            expected
        );
        assert_eq!(decode_pg_text(1186, "P1Y2M3DT4H5M6.789S"), expected);
        assert_eq!(
            decode_pg_text(1187, r#"{"1 year",NULL}"#),
            json!([
                {"__interval": {"months": 12, "days": 0, "micros": 0}},
                null
            ])
        );
        assert_eq!(
            decode_pg_text(1186, "-1 days -02:00:00"),
            json!({"__interval": {"months": 0, "days": -1, "micros": -7_200_000_000i64}})
        );
        assert_eq!(decode_pg_text(1186, "1 century"), json!("1 century"));
    }
}
