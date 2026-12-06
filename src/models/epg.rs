//! TV guide entries from `get_simple_data_table` / `get_short_epg`. Panels base64-encode titles
//! and descriptions and send numbers as strings or numbers, so parsing is lenient.

use base64::Engine;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Programme {
    pub title: String,
    pub description: String,
    /// Unix seconds.
    pub start: i64,
    pub end: i64,
    /// Start in the panel's own time zone ("2024-01-01 10:00:00"), which catch-up URLs use.
    pub start_local: String,
    pub has_archive: bool,
}

impl Programme {
    pub fn is_live(&self, now: i64) -> bool {
        self.start <= now && now < self.end
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn number(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn decode(value: &Value) -> String {
    let raw = text(value);
    base64::engine::general_purpose::STANDARD
        .decode(raw.as_bytes())
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or(raw)
}

/// Programmes sorted by start time, without duplicates or broken entries.
pub fn parse(value: &Value) -> Vec<Programme> {
    let Some(listings) = value.get("epg_listings").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut programmes: Vec<Programme> = listings
        .iter()
        .filter_map(|item| {
            let start = number(&item["start_timestamp"]);
            let end = match number(&item["stop_timestamp"]) {
                0 => number(&item["end_timestamp"]),
                end => end,
            };
            if start <= 0 || end <= start {
                return None;
            }
            Some(Programme {
                title: decode(&item["title"]),
                description: decode(&item["description"]),
                start,
                end,
                start_local: text(&item["start"]),
                has_archive: number(&item["has_archive"]) == 1,
            })
        })
        .collect();
    programmes.sort_by_key(|p| p.start);
    programmes.dedup_by_key(|p| p.start);
    programmes
}

/// "2024-01-01 10:05:00" → "2024-01-01:10-05", the start format of timeshift URLs.
pub fn catchup_start(start_local: &str) -> Option<String> {
    let (date, time) = start_local.trim().split_once(' ')?;
    let mut parts = time.split(':');
    let (hour, minute) = (parts.next()?, parts.next()?);
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    let date_ok = date.split('-').map(str::len).eq([4, 2, 2]) && date.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    (date_ok && digits(hour, 2) && digits(minute, 2)).then(|| format!("{date}:{hour}-{minute}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_panel_listings() {
        let value: Value = serde_json::from_str(
            r#"{"epg_listings":[
                {"title":"TmV3cw==","description":"TGF0ZXN0IG5ld3M=","start":"2024-01-01 10:00:00","start_timestamp":"1704103200","stop_timestamp":"1704106800","has_archive":1},
                {"title":"U3BvcnQ=","description":"","start":"2024-01-01 09:00:00","start_timestamp":1704099600,"stop_timestamp":1704103200,"has_archive":"0"},
                {"title":"QnJva2Vu","start_timestamp":"0","stop_timestamp":"0"},
                {"title":"Plain title!","start":"2024-01-01 11:00:00","start_timestamp":"1704106800","end_timestamp":"1704110400"}
            ]}"#,
        )
        .unwrap();
        let programmes = parse(&value);
        assert_eq!(programmes.len(), 3);
        assert_eq!(programmes[0].title, "Sport");
        assert!(!programmes[0].has_archive);
        assert_eq!(programmes[1].title, "News");
        assert_eq!(programmes[1].description, "Latest news");
        assert!(programmes[1].has_archive);
        assert_eq!(programmes[2].title, "Plain title!");
        assert!(programmes[1].is_live(1_704_103_200));
        assert!(!programmes[1].is_live(1_704_106_800));
    }

    #[test]
    fn empty_or_odd_responses() {
        assert!(parse(&serde_json::json!([])).is_empty());
        assert!(parse(&serde_json::json!({"epg_listings": null})).is_empty());
    }

    #[test]
    fn catchup_starts() {
        assert_eq!(catchup_start("2024-01-01 10:05:00").as_deref(), Some("2024-01-01:10-05"));
        assert_eq!(catchup_start("2024-01-01"), None);
        assert_eq!(catchup_start("bad 10:05"), None);
    }
}
