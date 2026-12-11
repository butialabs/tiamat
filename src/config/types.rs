//! Duration and byte size values as written in tiamat.yaml.

use std::fmt;
use std::time::Duration as StdDuration;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Accepts duration strings ("15s", "1h30m") or plain seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Duration(pub StdDuration);

impl Duration {
    pub const ZERO: Duration = Duration(StdDuration::ZERO);

    pub fn secs(s: u64) -> Self {
        Duration(StdDuration::from_secs(s))
    }
    pub fn d(self) -> StdDuration {
        self.0
    }
    pub fn as_secs_i64(self) -> i64 {
        self.0.as_secs() as i64
    }
}

/// Parses a duration: a sequence of decimal numbers with units ns, us, µs, ms, s, m, h.
pub fn parse_duration(s: &str) -> Option<StdDuration> {
    let s = s.trim();
    let s = s.strip_prefix('+').unwrap_or(s);
    if s == "0" {
        return Some(StdDuration::ZERO);
    }
    if s.is_empty() || s.starts_with('-') {
        return None;
    }
    let mut total = 0f64;
    let mut rest = s;
    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        if num_end == 0 {
            return None;
        }
        let n: f64 = rest[..num_end].parse().ok()?;
        rest = &rest[num_end..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let mult = match &rest[..unit_end] {
            "ns" => 1e-9,
            "us" | "µs" | "μs" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total += n * mult;
        rest = &rest[unit_end..];
    }
    StdDuration::try_from_secs_f64(total).ok()
}

/// Formats a duration as "1h30m0s", "1.5s" or "500ms".
pub fn duration_string(d: StdDuration) -> String {
    let ns = d.as_nanos();
    if ns == 0 {
        return "0s".into();
    }
    if ns < 1_000_000_000 {
        let (div, unit) = if ns < 1_000 {
            (1u128, "ns")
        } else if ns < 1_000_000 {
            (1_000, "µs")
        } else {
            (1_000_000, "ms")
        };
        return format!("{}{unit}", frac(ns, div));
    }
    let h = ns / 3_600_000_000_000;
    let m = (ns / 60_000_000_000) % 60;
    let s_ns = ns % 60_000_000_000;
    let mut out = String::new();
    if h > 0 {
        out += &format!("{h}h");
    }
    if h > 0 || m > 0 {
        out += &format!("{m}m");
    }
    out += &format!("{}s", frac(s_ns, 1_000_000_000));
    out
}

fn frac(v: u128, div: u128) -> String {
    let whole = v / div;
    let rem = v % div;
    if rem == 0 {
        return whole.to_string();
    }
    let width = div.to_string().len() - 1;
    let digits = format!("{rem:0width$}");
    format!("{whole}.{}", digits.trim_end_matches('0'))
}

/// The WebUI form of a duration: "0", "8760h", "1m30s".
pub fn fmt_duration(d: StdDuration) -> String {
    if d.is_zero() {
        return "0".into();
    }
    let mut s = duration_string(d);
    if s.ends_with("m0s") {
        s.truncate(s.len() - 2);
    }
    if s.ends_with("h0m") {
        s.truncate(s.len() - 2);
    }
    s
}

impl fmt::Display for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&duration_string(self.0))
    }
}

impl Serialize for Duration {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&fmt_duration(self.0))
    }
}

impl<'de> Deserialize<'de> for Duration {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl de::Visitor<'_> for V {
            type Value = Duration;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a duration such as 15s, 1h or a number of seconds")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Duration, E> {
                Ok(Duration::secs(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Duration, E> {
                u64::try_from(v)
                    .map(Duration::secs)
                    .map_err(|_| E::custom(format!("invalid duration {v}")))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Duration, E> {
                if let Ok(secs) = v.trim().parse::<u64>() {
                    return Ok(Duration::secs(secs));
                }
                parse_duration(v)
                    .map(Duration)
                    .ok_or_else(|| E::custom(format!("invalid duration {v:?}")))
            }
        }
        d.deserialize_any(V)
    }
}

/// Accepts plain bytes or suffixes KB, MB, GB (powers of 1024).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord, Hash)]
pub struct ByteSize(pub i64);

pub fn parse_byte_size(s: &str) -> Result<i64, String> {
    let up = s.trim().to_ascii_uppercase();
    let mut num = up.as_str();
    let mut mult = 1i64;
    for (suffix, m) in [
        ("GB", 1i64 << 30),
        ("MB", 1 << 20),
        ("KB", 1 << 10),
        ("B", 1),
    ] {
        if let Some(n) = up.strip_suffix(suffix) {
            num = n.trim();
            mult = m;
            break;
        }
    }
    match num.parse::<f64>() {
        Ok(f) if f >= 0.0 && f.is_finite() => Ok((f * mult as f64) as i64),
        _ => Err(format!("invalid byte size {num:?}")),
    }
}

pub fn fmt_bytes(b: i64) -> String {
    for (s, n) in [("GB", 1i64 << 30), ("MB", 1 << 20), ("KB", 1 << 10)] {
        if b >= n && b % n == 0 {
            return format!("{}{s}", b / n);
        }
    }
    b.to_string()
}

impl Serialize for ByteSize {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&fmt_bytes(self.0))
    }
}

impl<'de> Deserialize<'de> for ByteSize {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl de::Visitor<'_> for V {
            type Value = ByteSize;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a byte size such as 30MB")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<ByteSize, E> {
                Ok(ByteSize(v as i64))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<ByteSize, E> {
                if v < 0 {
                    return Err(E::custom(format!("invalid byte size {v}")));
                }
                Ok(ByteSize(v))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<ByteSize, E> {
                parse_byte_size(&v.to_string())
                    .map(ByteSize)
                    .map_err(E::custom)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<ByteSize, E> {
                parse_byte_size(v).map(ByteSize).map_err(E::custom)
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_size() {
        for (input, want) in [
            ("10", 10),
            ("1KB", 1024),
            ("1.5MB", 1536 << 10),
            ("2gb", 2i64 << 30),
        ] {
            assert_eq!(parse_byte_size(input), Ok(want), "{input}");
        }
        assert!(parse_byte_size("-1").is_err());
        assert_eq!(fmt_bytes(30 << 20), "30MB");
        assert_eq!(fmt_bytes(1000), "1000");
    }

    #[test]
    fn durations() {
        let h = StdDuration::from_secs(3600);
        assert_eq!(
            parse_duration("1h30m"),
            Some(h + StdDuration::from_secs(1800))
        );
        assert_eq!(parse_duration("500ms"), Some(StdDuration::from_millis(500)));
        assert_eq!(parse_duration("1.5s"), Some(StdDuration::from_millis(1500)));
        assert_eq!(parse_duration("abc"), None);
        assert_eq!(
            duration_string(StdDuration::from_secs(8760 * 3600)),
            "8760h0m0s"
        );
        assert_eq!(duration_string(StdDuration::from_millis(1500)), "1.5s");
        assert_eq!(duration_string(StdDuration::from_millis(500)), "500ms");
        assert_eq!(fmt_duration(StdDuration::from_secs(8760 * 3600)), "8760h");
        assert_eq!(fmt_duration(StdDuration::from_secs(300)), "5m");
        assert_eq!(fmt_duration(StdDuration::from_secs(90)), "1m30s");
        assert_eq!(fmt_duration(StdDuration::ZERO), "0");
    }
}
