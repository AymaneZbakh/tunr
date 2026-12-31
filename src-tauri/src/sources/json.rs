//! Lenient readers for provider JSON. IPTV servers are inconsistent: the same
//! field arrives as a number, a numeric string, an empty string or null, and
//! lists arrive as arrays or as objects keyed by index.

use serde_json::Value;

/// Field as trimmed non-empty text (numbers are stringified).
pub fn text(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty() && t != "null").then(|| t.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// First present field among `keys`.
pub fn text_any(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| text(v, k))
}

pub fn int(v: &Value, key: &str) -> Option<i64> {
    match v.get(key)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => {
            let t = s.trim();
            t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().map(|f| f as i64))
        }
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

pub fn float(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse::<f64>().ok(),
        _ => None,
    }
    .filter(|f| f.is_finite())
}

/// Truthy flag: 1, "1", true, "true", "yes".
pub fn flag(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}

/// Items of a list that may be an array, an object map, or missing.
pub fn items(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o.values().collect(),
        _ => Vec::new(),
    }
}

/// 0–10 rating from common fields; 5-based ratings are doubled.
pub fn rating(v: &Value) -> Option<f64> {
    if let Some(r) = float(v, "rating").filter(|r| *r > 0.0) {
        return Some(if r <= 10.0 { r } else { r / 10.0 });
    }
    if let Some(r) = float(v, "rating_5based").filter(|r| *r > 0.0) {
        return Some((r * 2.0).min(10.0));
    }
    float(v, "rating_imdb").filter(|r| *r > 0.0)
}

/// Four-digit year from a date-ish field or a "(1999)" suffix in a title.
pub fn year(v: &Value, keys: &[&str], title: Option<&str>) -> Option<i32> {
    for k in keys {
        if let Some(t) = text(v, k) {
            if let Some(y) = first_year(&t) {
                return Some(y);
            }
        }
    }
    title.and_then(year_in_title)
}

fn first_year(s: &str) -> Option<i32> {
    let bytes = s.as_bytes();
    (0..bytes.len().saturating_sub(3)).find_map(|i| {
        let w = &s[i..i + 4];
        let y: i32 = w.parse().ok()?;
        let boundary_ok = (i == 0 || !bytes[i - 1].is_ascii_digit()) && bytes.get(i + 4).map_or(true, |b| !b.is_ascii_digit());
        (boundary_ok && (1900..=2100).contains(&y)).then_some(y)
    })
}

pub fn year_in_title(title: &str) -> Option<i32> {
    let open = title.rfind('(')?;
    let close = title[open..].find(')')? + open;
    let inner = &title[open + 1..close];
    let y: i32 = inner.trim().parse().ok()?;
    (1900..=2100).contains(&y).then_some(y)
}

/// "1h 32m", "01:32:00", "5520" (seconds) or minutes → minutes.
pub fn duration_minutes(v: &Value) -> Option<i32> {
    if let Some(s) = int(v, "duration_secs").filter(|s| *s > 0) {
        return Some((s / 60) as i32);
    }
    let t = text_any(v, &["duration", "time", "episode_run_time"])?;
    if let Some((h, rest)) = t.split_once(':') {
        let m = rest.split(':').next()?;
        return Some(h.trim().parse::<i32>().ok()? * 60 + m.trim().parse::<i32>().ok()?);
    }
    let n: i64 = t.trim().parse().ok()?;
    Some(if n > 600 { (n / 60) as i32 } else { n as i32 }).filter(|m| *m > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_inconsistent_shapes() {
        let v = json!({"a": "12", "b": 12, "c": "", "d": null, "e": "7,5", "f": "1", "g": 0});
        assert_eq!(int(&v, "a"), Some(12));
        assert_eq!(int(&v, "b"), Some(12));
        assert_eq!(text(&v, "c"), None);
        assert_eq!(text(&v, "d"), None);
        assert_eq!(text(&v, "b").as_deref(), Some("12"));
        assert_eq!(float(&v, "e"), Some(7.5));
        assert!(flag(&v, "f"));
        assert!(!flag(&v, "g"));
    }

    #[test]
    fn lists_may_be_objects() {
        assert_eq!(items(&json!({"1": {"x": 1}, "2": {"x": 2}})).len(), 2);
        assert_eq!(items(&json!([1, 2, 3])).len(), 3);
        assert!(items(&json!(null)).is_empty());
    }

    #[test]
    fn ratings_years_and_durations() {
        assert_eq!(rating(&json!({"rating": "", "rating_5based": 4.1})), Some(8.2));
        assert_eq!(rating(&json!({"rating": "73"})), Some(7.3));
        assert_eq!(year(&json!({"releaseDate": "2019-05-01"}), &["releaseDate"], None), Some(2019));
        assert_eq!(year(&json!({}), &["year"], Some("Heat (1995)")), Some(1995));
        assert_eq!(duration_minutes(&json!({"duration": "01:45:30"})), Some(105));
        assert_eq!(duration_minutes(&json!({"duration_secs": 5400})), Some(90));
    }
}
