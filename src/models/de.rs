//! Lenient field deserializers for Xtream JSON.
//!
//! Providers disagree on types: the same field can arrive as a string, a number, `null`,
//! or an empty array instead of an object. These helpers accept all of them when parsing
//! JSON, and fall back to the plain derive for binary formats (the bincode cache in sled
//! is not self-describing, so it can't go through `serde_json::Value`).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::HashMap;

fn to_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(u8::from(*b).into()),
        _ => None,
    }
}

pub fn string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    if !d.is_human_readable() {
        return String::deserialize(d);
    }
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    })
}

pub fn opt_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    if !d.is_human_readable() {
        return Option::<String>::deserialize(d);
    }
    Ok(match Value::deserialize(d)? {
        Value::String(s) if !s.is_empty() => Some(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

pub fn u32<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    if !d.is_human_readable() {
        return u32::deserialize(d);
    }
    Ok(to_f64(&Value::deserialize(d)?).map_or(0, |f| f as u32))
}

pub fn i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    if !d.is_human_readable() {
        return i64::deserialize(d);
    }
    Ok(to_f64(&Value::deserialize(d)?).map_or(0, |f| f as i64))
}

pub fn f32<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    if !d.is_human_readable() {
        return f32::deserialize(d);
    }
    Ok(to_f64(&Value::deserialize(d)?).map_or(0.0, |f| f as f32))
}

/// A list of strings that may also arrive as a single string, `null`, or a list with nulls.
pub fn string_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    if !d.is_human_readable() {
        return Vec::<String>::deserialize(d);
    }
    Ok(match Value::deserialize(d)? {
        Value::String(s) if !s.is_empty() => vec![s],
        Value::Array(items) => items
            .into_iter()
            .filter_map(|v| match v {
                Value::String(s) if !s.is_empty() => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    })
}

/// An object that some providers replace with `[]`, `""` or `null` when empty.
pub fn object_or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    if !d.is_human_readable() {
        return T::deserialize(d);
    }
    Ok(match Value::deserialize(d)? {
        v @ Value::Object(_) => serde_json::from_value(v).unwrap_or_default(),
        _ => T::default(),
    })
}

/// Season → episodes. Usually an object keyed by season number, but some providers send
/// an array of per-season arrays instead.
pub fn episodes_by_season<'de, D, T>(d: D) -> Result<HashMap<String, Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + HasSeason,
{
    if !d.is_human_readable() {
        return HashMap::<String, Vec<T>>::deserialize(d);
    }
    let parse_list = |v: Value| -> Vec<T> {
        match v {
            Value::Array(items) => items
                .into_iter()
                .filter_map(|e| serde_json::from_value(e).ok())
                .collect(),
            _ => Vec::new(),
        }
    };
    let mut seasons = HashMap::new();
    match Value::deserialize(d)? {
        Value::Object(map) => {
            for (season, list) in map {
                seasons.insert(season, parse_list(list));
            }
        }
        Value::Array(lists) => {
            for list in lists {
                for episode in parse_list(list) {
                    seasons
                        .entry(episode.season().to_string())
                        .or_insert_with(Vec::new)
                        .push(episode);
                }
            }
        }
        _ => {}
    }
    Ok(seasons)
}

pub trait HasSeason {
    fn season(&self) -> u32;
}
