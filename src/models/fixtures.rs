//! Parsing checks against real panel responses (`tests/fixtures`, samples chosen to cover
//! every type variant the panel sent: numbers as strings, nulls, lists vs strings, …).

use super::*;
use crate::api::parse_list;
use serde::de::DeserializeOwned;
use serde::Serialize;

macro_rules! fixture {
    ($name:literal) => {
        serde_json::from_str::<serde_json::Value>(include_str!(concat!("../../tests/fixtures/", $name)))
            .expect("fixture is valid JSON")
    };
}

/// Parses like the API client does, asserting nothing was dropped.
fn parse_all<T: DeserializeOwned>(value: serde_json::Value) -> Vec<T> {
    let total = value.as_array().map_or(0, Vec::len);
    let (items, skipped) = parse_list::<T>(value).expect("list parses");
    assert_eq!(skipped, 0, "malformed entries");
    assert_eq!(items.len(), total);
    items
}

/// The sled cache stores bincode, which bypasses the lenient JSON path.
fn assert_bincode_roundtrip<T: Serialize + DeserializeOwned>(items: &[T]) {
    let bytes = bincode::serialize(items).expect("bincode serialize");
    let back: Vec<T> = bincode::deserialize(&bytes).expect("bincode deserialize");
    assert_eq!(
        serde_json::to_value(items).unwrap(),
        serde_json::to_value(&back).unwrap()
    );
}

fn assert_display_safe(text: Option<&str>) {
    if let Some(text) = text {
        assert_eq!(display::present(text), Some(text), "placeholder leaked: {text:?}");
    }
}

fn assert_image(url: Option<&str>) {
    if let Some(url) = url {
        assert!(url.starts_with("http"), "bad image url {url:?}");
    }
}

fn assert_rating(rating: Option<f32>) {
    if let Some(r) = rating {
        assert!(r > 0.0 && r <= 10.0, "rating out of range: {r}");
    }
}

#[test]
fn categories() {
    for value in [
        fixture!("get_live_categories.json"),
        fixture!("get_vod_categories.json"),
        fixture!("get_series_categories.json"),
    ] {
        let categories: Vec<Category> = parse_all(value);
        for c in &categories {
            assert!(!c.category_id.is_empty());
            assert!(!c.category_name.trim().is_empty());
        }
        assert_bincode_roundtrip(&categories);
    }
}

#[test]
fn live_streams() {
    let streams: Vec<LiveStream> = parse_all(fixture!("get_live_streams.json"));
    for s in &streams {
        assert!(s.stream_id > 0, "{s:?}");
        assert!(!s.name.trim().is_empty());
        assert!(s.category_id.is_some());
        assert_image(s.logo());
    }
    // The fixture contains channels without a logo; those must not produce an image URL.
    assert!(streams.iter().any(|s| s.logo().is_none()));
    assert_bincode_roundtrip(&streams);
}

#[test]
fn movies() {
    let movies: Vec<Movie> = parse_all(fixture!("get_vod_streams.json"));
    for m in &movies {
        assert!(m.stream_id > 0);
        assert!(!m.name.trim().is_empty());
        assert!(!m.container_extension.is_empty());
        assert_image(m.poster());
        assert_rating(m.rating());
        assert_ne!(m.rating, "null");
    }
    // A null category_id arrives as an empty string rather than failing the movie.
    assert!(movies.iter().any(|m| m.category_id.is_empty()));
    assert_bincode_roundtrip(&movies);
}

#[test]
fn series_list() {
    let series: Vec<SeriesInfo> = parse_all(fixture!("get_series.json"));
    for s in &series {
        assert!(s.series_id > 0);
        assert!(!s.name.trim().is_empty());
        assert_image(s.poster());
        assert_image(s.backdrop());
        assert_rating(s.rating());
        for text in [s.plot(), s.cast(), s.director(), s.genre(), s.release_date(), s.trailer()] {
            assert_display_safe(text);
        }
    }
    // backdrop_path arrives both as a list and as a plain string.
    assert!(series.iter().any(|s| s.backdrop().is_some()));
    assert_bincode_roundtrip(&series);
}

#[test]
fn movie_details() {
    let fixtures = [
        fixture!("vod_info_404466.json"),
        fixture!("vod_info_511266.json"),
        fixture!("vod_info_594846.json"),
        fixture!("vod_info_597933.json"),
        fixture!("vod_info_665349.json"),
        fixture!("vod_info_831113.json"),
        fixture!("vod_info_725448.json"),
    ];
    for raw in fixtures {
        let details: MovieDetails = serde_json::from_value(raw.clone()).expect("vod_info parses");
        let info = &details.info;
        let raw_info = &raw["info"];
        if raw_info["plot"].as_str().is_some_and(|p| !p.trim().is_empty()) {
            assert!(info.plot().is_some(), "plot lost");
        }
        if raw_info["duration_secs"].as_u64().unwrap_or(0) > 60 {
            assert!(info.duration().is_some(), "duration lost");
        }
        assert_image(info.poster());
        assert_image(info.backdrop());
        assert_rating(info.rating());
        for text in [info.plot(), info.cast(), info.director(), info.genre(), info.release_date(), info.trailer()] {
            assert_display_safe(text);
        }
        let json = serde_json::to_string(&details).unwrap();
        let back: MovieDetails = serde_json::from_str(&json).unwrap();
        assert_eq!(back.info.plot(), info.plot());
    }
}

#[test]
fn series_details() {
    // 248: episode info with nulls and numeric ratings; 461: thumbnails and plots;
    // 196: ten seasons.
    let fixtures = [
        fixture!("series_info_248.json"),
        fixture!("series_info_461.json"),
        fixture!("series_info_196.json"),
    ];
    for raw in fixtures {
        let series: Series = serde_json::from_value(raw.clone()).expect("series_info parses");
        let raw_episodes = raw["episodes"].as_object().expect("episodes by season");
        assert_eq!(series.episodes.len(), raw_episodes.len(), "season lost");
        let seasons = series.sorted_seasons();
        let numbers: Vec<u32> = seasons.iter().map(|s| s.parse().unwrap()).collect();
        assert!(numbers.windows(2).all(|w| w[0] < w[1]), "seasons out of order: {seasons:?}");
        for (season, episodes) in &series.episodes {
            assert_eq!(episodes.len(), raw_episodes[season].as_array().unwrap().len(), "episode lost");
            for e in episodes {
                assert!(e.numeric_id() > 0, "{e:?}");
                assert!(!e.title.trim().is_empty());
                assert!(!e.container_extension.is_empty());
                assert_eq!(e.season.to_string(), *season);
                assert_image(e.info.thumbnail());
                assert_display_safe(e.info.plot());
                assert!(e.info.duration().is_some(), "duration lost: {e:?}");
            }
        }
        let info = &series.info;
        assert!(!info.name.trim().is_empty());
        assert_image(info.poster());
        assert_image(info.backdrop());
        assert_rating(info.rating());
        for text in [info.plot(), info.cast(), info.director(), info.genre(), info.release_date()] {
            assert_display_safe(text);
        }
        let bytes = bincode::serialize(&series).unwrap();
        let back: Series = bincode::deserialize(&bytes).unwrap();
        assert_eq!(back.episodes.len(), series.episodes.len());
    }
}

/// `XTREAM_DUMP_DIR=<dir with get_*.json> cargo test full_catalogue -- --ignored`
/// runs the same checks over a complete panel dump.
#[test]
#[ignore]
fn full_catalogue() {
    let dir = std::env::var("XTREAM_DUMP_DIR").expect("set XTREAM_DUMP_DIR");
    let load = |name: &str| -> serde_json::Value {
        let text = std::fs::read_to_string(format!("{dir}/{name}.json")).expect("dump file");
        serde_json::from_str(&text).expect("valid JSON")
    };
    let started = std::time::Instant::now();
    let live: Vec<LiveStream> = parse_all(load("get_live_streams"));
    let movies: Vec<Movie> = parse_all(load("get_vod_streams"));
    let series: Vec<SeriesInfo> = parse_all(load("get_series"));
    println!(
        "parsed {} live, {} movies, {} series in {:?}",
        live.len(),
        movies.len(),
        series.len(),
        started.elapsed()
    );
    for s in &live {
        assert!(s.stream_id > 0 && !s.name.trim().is_empty());
        assert_image(s.logo());
    }
    for m in &movies {
        assert!(m.stream_id > 0 && !m.name.trim().is_empty());
        assert_image(m.poster());
        assert_rating(m.rating());
    }
    for s in &series {
        assert!(s.series_id > 0 && !s.name.trim().is_empty());
        assert_image(s.poster());
        assert_rating(s.rating());
        for text in [s.plot(), s.cast(), s.director(), s.genre(), s.release_date()] {
            assert_display_safe(text);
        }
    }
    assert_bincode_roundtrip(&movies);
    assert_bincode_roundtrip(&series);
    let missing = |n: usize, total: usize| format!("{n}/{total}");
    println!(
        "no logo {}, no poster {}, no series poster {}, no series plot {}",
        missing(live.iter().filter(|s| s.logo().is_none()).count(), live.len()),
        missing(movies.iter().filter(|m| m.poster().is_none()).count(), movies.len()),
        missing(series.iter().filter(|s| s.poster().is_none()).count(), series.len()),
        missing(series.iter().filter(|s| s.plot().is_none()).count(), series.len()),
    );
}

#[test]
fn movie_info_with_both_key_spellings() {
    let details: MovieDetails = serde_json::from_value(serde_json::json!({
        "info": {"plot": "", "description": "وصف", "cast": "A", "actors": "B", "rating": "0",
                 "releasedate": "", "release_date": "2020-01-01", "duration": "", "duration_secs": "5400"}
    }))
    .unwrap();
    assert_eq!(details.info.plot(), Some("وصف"));
    assert_eq!(details.info.cast(), Some("A"));
    assert_eq!(details.info.rating(), None);
    assert_eq!(details.info.release_date(), Some("2020-01-01"));
    assert_eq!(details.info.duration().as_deref(), Some("1h 30m"));
}

#[test]
fn empty_info_shapes() {
    for info in [serde_json::json!([]), serde_json::json!(null), serde_json::json!("")] {
        let details: MovieDetails = serde_json::from_value(serde_json::json!({ "info": info })).unwrap();
        assert_eq!(details.info.plot(), None);
        let series: Series =
            serde_json::from_value(serde_json::json!({ "info": [], "episodes": [] })).unwrap();
        assert!(series.episodes.is_empty());
    }
}
