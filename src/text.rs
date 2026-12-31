//! Small helpers for JSON values, jq-style raw output, @uri and ISO times.

use serde_json::Value;

/// jq `-r` on one value: strings unquoted, a missing or null value as `null`.
pub fn raw(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => "null".to_string(),
        Some(other) => other.to_string(),
    }
}

/// The raw value at a JSON pointer such as `/head/sha`.
pub fn at(v: &Value, pointer: &str) -> String {
    raw(v.pointer(pointer))
}

/// jq `@uri`: keep unreserved bytes, percent-encode the rest.
pub fn uri_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Epoch seconds of an ISO 8601 UTC time `YYYY-MM-DDTHH:MM:SSZ`.
/// shortcut: only this basic form parses, upgrade if GitHub sends fractions or offsets.
pub fn epoch_seconds(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    let shape_ok = b.len() == 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z';
    if !shape_ok {
        return None;
    }
    let num = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    Some(days_from_civil(y, m, d) * 86_400 + hh * 3_600 + mm * 60 + ss)
}

/// Days since 1970-01-01 (Howard Hinnant's civil-calendar algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_of_unix_start_is_zero() {
        assert_eq!(epoch_seconds("1970-01-01T00:00:00Z"), Some(0));
    }

    #[test]
    fn epoch_of_2000_03_01() {
        assert_eq!(epoch_seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
    }

    #[test]
    fn epoch_rejects_other_shapes() {
        assert_eq!(epoch_seconds("2000-03-01"), None);
        assert_eq!(epoch_seconds("2000-03-01T00:00:00+00:00"), None);
    }

    #[test]
    fn uri_encodes_refs_with_slashes_and_spaces() {
        assert_eq!(uri_encode("refs/heads/a b"), "refs%2Fheads%2Fa%20b");
        assert_eq!(uri_encode("ci.yml"), "ci.yml");
    }

    #[test]
    fn raw_prints_null_for_missing_values() {
        assert_eq!(raw(None), "null");
        assert_eq!(raw(Some(&Value::String("x".into()))), "x");
    }
}
