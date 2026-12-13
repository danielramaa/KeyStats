//! Number formatting for the interface, in English style (comma thousands separator, decimal point).

/// 42318 → "42,318"
pub fn int(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        out.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Short version for small spaces (inside the keys): 937, "9.1k", "12k", "1.2M".
pub fn compact(n: i64) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    // Decide on the value as it will be shown (after rounding), so 9,960 is "10k" and not
    // "10.0k", and 999,600 is "1.0M" and not "1000k".
    let (v, unit) = if (n as f64 / 1e3).round() < 1_000.0 { (n as f64 / 1e3, "k") } else { (n as f64 / 1e6, "M") };
    if (v * 10.0).round() < 100.0 {
        format!("{v:.1}{unit}")
    } else {
        format!("{v:.0}{unit}")
    }
}

/// Distance: "8.5 m", "456 m" or "1.23 km".
pub fn metres(m: f64) -> String {
    if m < 10.0 {
        format!("{m:.1} m")
    } else if m < 1000.0 {
        format!("{m:.0} m")
    } else {
        format!("{:.2} km", m / 1000.0)
    }
}

/// Day YYYYMMDD → "06/12/2026" (day/month/year, as in Portugal).
pub fn day(d: u32) -> String {
    format!("{:02}/{:02}/{}", d % 100, d / 100 % 100, d / 10_000)
}

/// Percentage with one decimal place: (1, 8) → "12.5%". Without a total returns "—".
pub fn percent(part: i64, total: i64) -> String {
    if total <= 0 {
        return "—".to_string();
    }
    format!("{:.1}%", part as f64 * 100.0 / total as f64)
}

/// Milliseconds → "3 h 05 min", "12 min" or "45 s".
pub fn duration(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    if h > 0 {
        format!("{h} h {m:02} min")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{secs} s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints() {
        assert_eq!(int(0), "0");
        assert_eq!(int(999), "999");
        assert_eq!(int(1000), "1,000");
        assert_eq!(int(42318), "42,318");
        assert_eq!(int(1234567), "1,234,567");
        assert_eq!(int(-1234), "-1,234");
    }

    #[test]
    fn compacts() {
        assert_eq!(compact(937), "937");
        assert_eq!(compact(9_100), "9.1k");
        assert_eq!(compact(12_403), "12k");
        assert_eq!(compact(1_234_567), "1.2M");
        // Rounding boundaries.
        assert_eq!(compact(9_940), "9.9k");
        assert_eq!(compact(9_960), "10k");
        assert_eq!(compact(999_400), "999k");
        assert_eq!(compact(999_600), "1.0M");
        assert_eq!(compact(9_960_000), "10M");
    }

    #[test]
    fn days() {
        assert_eq!(day(20261206), "06/12/2026");
    }

    #[test]
    fn distances() {
        assert_eq!(metres(8.54), "8.5 m");
        assert_eq!(metres(456.2), "456 m");
        assert_eq!(metres(1234.0), "1.23 km");
    }

    #[test]
    fn percents() {
        assert_eq!(percent(1, 8), "12.5%");
        assert_eq!(percent(1, 3), "33.3%");
        assert_eq!(percent(0, 10), "0.0%");
        assert_eq!(percent(5, 0), "—");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(45_400), "45 s");
        assert_eq!(duration(12 * 60_000), "12 min");
        assert_eq!(duration(3 * 3_600_000 + 5 * 60_000), "3 h 05 min");
        assert_eq!(duration(-5), "0 s");
    }
}
