//! Cell and number formatting shared by the grids, exports and copy actions.
//! Port of the former `src/lib/format.ts`.

use crate::core::number::js_number;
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

pub fn interval_parts(value: &Value) -> IntervalParts {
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
        time_parts.push_str(&format!("{}H", sign * hours));
    }
    if minutes != 0 {
        time_parts.push_str(&format!("{}M", sign * minutes));
    }
    if seconds != 0 {
        time_parts.push_str(&format!("{}S", format_seconds(sign * seconds)));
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
    let hours = abs / 3_600_000_000;
    let minutes = (abs % 3_600_000_000) / 60_000_000;
    let seconds_micros = abs % 60_000_000;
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

/// Local calendar date in the active language's order: `12/26/2026` in
/// English, `26/12/2026` in Vietnamese, `2026-12-26` in Swedish and so on.
pub fn format_date(ts_millis: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    use i18n::Language::*;
    let Some(local) = Local.timestamp_millis_opt(ts_millis).single() else {
        return String::new();
    };
    let (year, month, day) = (local.year(), local.month(), local.day());
    match i18n::current() {
        English => format!("{month}/{day}/{year}"),
        ChineseSimplified | ChineseTraditional | Japanese => format!("{year}/{month}/{day}"),
        Korean => format!("{year}. {month}. {day}."),
        Swedish => format!("{year}-{month:02}-{day:02}"),
        German | Russian | Ukrainian | Polish | Czech | Turkish => {
            format!("{day:02}.{month:02}.{year}")
        }
        Dutch => format!("{day:02}-{month:02}-{year}"),
        Vietnamese | Spanish | PortugueseBrazil | French | Italian | Hindi | Thai | Indonesian
        | Malay => format!("{day:02}/{month:02}/{year}"),
    }
}

/// A byte count in B, KB or MB, as the lists and the monitor show it.
pub fn size_text(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let size = bytes as f64;
    if size < KIB {
        format!("{bytes} B")
    } else if size < KIB * KIB {
        format!("{:.1} KB", size / KIB)
    } else {
        format!("{:.1} MB", size / (KIB * KIB))
    }
}

/// A span of seconds in its two largest units: `3d 4h`, `2h 5m`, `7m 3s`, `42s`.
pub fn span_text(seconds: u64) -> String {
    let (days, hours, minutes, secs) = (
        seconds / 86_400,
        seconds / 3_600 % 24,
        seconds / 60 % 60,
        seconds % 60,
    );
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

/// A duration given in microseconds: `512 µs`, `12.3 ms` or `1.25 s`.
pub fn duration_text(micros: u64) -> String {
    if micros < 1_000 {
        format!("{micros} µs")
    } else if micros < 1_000_000 {
        format!("{:.1} ms", micros as f64 / 1_000.0)
    } else {
        format!("{:.2} s", micros as f64 / 1_000_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_the_largest_unit_that_fits() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn spans_keep_two_units() {
        assert_eq!(span_text(42), "42s");
        assert_eq!(span_text(425), "7m 5s");
        assert_eq!(span_text(7_500), "2h 5m");
        assert_eq!(span_text(3 * 86_400 + 4 * 3_600 + 59), "3d 4h");
    }

    #[test]
    fn durations_pick_micro_milli_or_seconds() {
        assert_eq!(duration_text(512), "512 µs");
        assert_eq!(duration_text(12_345), "12.3 ms");
        assert_eq!(duration_text(1_250_000), "1.25 s");
    }
}
