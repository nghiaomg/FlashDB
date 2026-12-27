//! Numbers written the way JavaScript writes them.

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
