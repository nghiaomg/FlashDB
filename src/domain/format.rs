//! Cell and number formatting shared by the grids, exports and copy actions.
//! Port of the former `src/lib/format.ts`.

use crate::i18n;
use serde_json::{Map, Value};

/// PostgreSQL interval, carried as `{"__interval": {months, days, micros}}`.
pub fn is_interval(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.contains_key("__interval"))
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IntervalParts {
    pub months: i64,
    pub days: i64,
    pub micros: i64,
}

fn interval_parts(value: &Value) -> IntervalParts {
    let raw = value.get("__interval");
    let read = |key: &str| {
        raw.and_then(|r| r.get(key))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as i64
    };
    IntervalParts {
        months: read("months"),
        days: read("days"),
        micros: read("micros"),
    }
}

/// JavaScript `String(number)`: integers print without a fraction, and very
/// large or very small magnitudes use the exponent form.
pub fn js_number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    if !n.is_finite() {
        return if n.is_nan() {
            "NaN".to_string()
        } else if n > 0.0 {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    let magnitude = n.abs();
    if magnitude >= 1e21 || magnitude < 1e-6 {
        let text = format!("{n:e}");
        return match text.split_once('e') {
            Some((mantissa, exponent)) => {
                if exponent.starts_with('-') {
                    format!("{mantissa}e{exponent}")
                } else {
                    format!("{mantissa}e+{exponent}")
                }
            }
            None => text,
        };
    }
    if n.fract() == 0.0 {
        return format!("{}", n as i128);
    }
    format!("{n}")
}

/// Seconds with up to six fractional digits, trailing zeros removed.
fn format_seconds(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let abs = micros.unsigned_abs();
    let whole = abs / 1_000_000;
    let fraction = abs % 1_000_000;
    if fraction == 0 {
        return format!("{sign}{whole}");
    }
    let digits = format!("{fraction:06}");
    let trimmed = digits.trim_end_matches('0');
    format!("{sign}{whole}.{trimmed}")
}

/// Locale-neutral ISO-8601 duration, used for SQL literals, copy and export.
pub fn interval_to_iso(value: &Value) -> String {
    if !is_interval(value) {
        return value_text(value);
    }
    let IntervalParts {
        months,
        days,
        micros,
    } = interval_parts(value);
    let mut date_parts = String::new();
    if months != 0 {
        date_parts.push_str(&format!("{months}M"));
    }
    if days != 0 {
        date_parts.push_str(&format!("{days}D"));
    }

    let mut time_parts = String::new();
    let abs = micros.abs();
    let hours = abs / 3_600_000_000;
    let minutes = (abs % 3_600_000_000) / 60_000_000;
    let seconds = abs % 60_000_000;
    let sign = if micros < 0 { -1 } else { 1 };
    if hours != 0 {
        time_parts.push_str(&format!("{}H", sign * hours as i64));
    }
    if minutes != 0 {
        time_parts.push_str(&format!("{}M", sign * minutes as i64));
    }
    if seconds != 0 {
        time_parts.push_str(&format!("{}S", format_seconds(sign * seconds as i64)));
    }

    if date_parts.is_empty() && time_parts.is_empty() {
        return "PT0S".to_string();
    }
    let date = if date_parts.is_empty() {
        "0D".to_string()
    } else {
        date_parts
    };
    if time_parts.is_empty() {
        format!("P{date}")
    } else {
        format!("P{date}T{time_parts}")
    }
}

/// Humanized interval, phrased through the active locale's catalogs.
pub fn format_interval(value: &Value) -> String {
    if !is_interval(value) {
        return value_text(value);
    }
    let IntervalParts {
        months,
        days,
        micros,
    } = interval_parts(value);
    let mut parts: Vec<String> = Vec::new();

    if months != 0 {
        parts.push(i18n::tp("format.months", months as f64, &[]));
    }
    if days != 0 {
        parts.push(i18n::tp("format.days", days as f64, &[]));
    }

    let abs = micros.abs();
    let hours = (abs / 3_600_000_000) as i64;
    let minutes = ((abs % 3_600_000_000) / 60_000_000) as i64;
    let seconds_micros = (abs % 60_000_000) as i64;
    let sign: i64 = if micros < 0 { -1 } else { 1 };
    if hours != 0 {
        parts.push(i18n::tp("format.hours", (sign * hours) as f64, &[]));
    }
    if minutes != 0 {
        parts.push(i18n::tp("format.minutes", (sign * minutes) as f64, &[]));
    }
    if seconds_micros != 0 {
        let text = format_seconds(sign * seconds_micros);
        let seconds: f64 = text.parse::<f64>().unwrap_or(0.0);
        parts.push(i18n::tp("format.seconds", seconds, &[]));
    }

    if parts.is_empty() {
        i18n::t("format.zeroInterval")
    } else {
        parts.join(" ")
    }
}

/// Raw text of a JSON value, the way `String(value)` would print it.
fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number
            .as_f64()
            .map(js_number)
            .unwrap_or_else(|| number.to_string()),
        other => other.to_string(),
    }
}

/// Plain-text display of a cell value; intervals are localized, JSON is compact.
pub fn display_text(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Object(_) if is_interval(value) => format_interval(value),
        Value::Object(_) | Value::Array(_) => value.to_string(),
        Value::Bool(flag) => if *flag { "true" } else { "false" }.to_string(),
        other => value_text(other),
    }
}

/// Neutral value for clipboard and export: intervals become ISO-8601 strings.
pub fn neutral_value(value: &Value) -> Value {
    if is_interval(value) {
        return Value::String(interval_to_iso(value));
    }
    match value {
        Value::Array(items) => Value::Array(items.iter().map(neutral_value).collect()),
        other => other.clone(),
    }
}

pub fn neutral_row(row: &Map<String, Value>) -> Map<String, Value> {
    row.iter()
        .map(|(key, value)| (key.clone(), neutral_value(value)))
        .collect()
}

/// Relative time for a Unix timestamp in milliseconds, falling back to a date.
pub fn format_relative_time(ts_millis: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let diff = now - ts_millis;
    if diff < 60_000 {
        return i18n::t("format.justNow");
    }
    if diff < 3_600_000 {
        let minutes = diff / 60_000;
        return i18n::tp("format.minutesAgo", minutes as f64, &[]);
    }
    if diff < 86_400_000 {
        let hours = diff / 3_600_000;
        return i18n::tp("format.hoursAgo", hours as f64, &[]);
    }
    format_date(ts_millis)
}

/// Local calendar date in the active locale's order (`12/26/2026` or `26/12/2026`).
pub fn format_date(ts_millis: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(local) = Local.timestamp_millis_opt(ts_millis).single() else {
        return String::new();
    };
    match i18n::current() {
        i18n::Language::Vietnamese => {
            format!("{:02}/{:02}/{}", local.day(), local.month(), local.year())
        }
        i18n::Language::English => format!("{}/{}/{}", local.month(), local.day(), local.year()),
    }
}

/// Group-separated integer in the active locale (`1,234` or `1.234`).
pub fn format_number(value: i64) -> String {
    let sep = match i18n::current() {
        i18n::Language::Vietnamese => '.',
        i18n::Language::English => ',',
    };
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    if negative { format!("-{out}") } else { out }
}

/// Compact magnitude (`1.2K`, `3.4M`; Vietnamese uses `N`, `Tr`, `Tỷ`).
pub fn format_compact_number(value: f64) -> String {
    let abs = value.abs();
    let (scaled, suffix) = match i18n::current() {
        i18n::Language::English => {
            if abs >= 1e12 {
                (value / 1e12, "T")
            } else if abs >= 1e9 {
                (value / 1e9, "B")
            } else if abs >= 1e6 {
                (value / 1e6, "M")
            } else if abs >= 1e3 {
                (value / 1e3, "K")
            } else {
                (value, "")
            }
        }
        i18n::Language::Vietnamese => {
            if abs >= 1e9 {
                (value / 1e9, " Tỷ")
            } else if abs >= 1e6 {
                (value / 1e6, " Tr")
            } else if abs >= 1e3 {
                (value / 1e3, " N")
            } else {
                (value, "")
            }
        }
    };
    let rounded = (scaled * 10.0).round() / 10.0;
    let body = if rounded.fract() == 0.0 {
        format!("{}", rounded as i64)
    } else {
        let text = format!("{rounded:.1}");
        match i18n::current() {
            i18n::Language::Vietnamese => text.replace('.', ","),
            i18n::Language::English => text,
        }
    };
    format!("{body}{suffix}")
}
