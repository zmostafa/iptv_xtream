//! Scheduled downloads (Pro): keeps the next episodes of favourite series downloaded, so they're
//! ready offline. Which episodes to fetch is decided here; the UI runs it after login.

use crate::models::series::{Episode, Series};
use serde::{Deserialize, Serialize};

/// Global key (all profiles) holding [`Settings`].
pub const SETTINGS_KEY: &str = "auto_download";
/// Per-profile key: unix time of the last check.
pub const CHECKED_KEY: &str = "autodl_checked";
/// Hours between automatic checks.
pub const INTERVAL_HOURS: u64 = 6;
/// Most downloads one check starts, so a long list of favourites doesn't flood the provider.
pub const MAX_PER_CHECK: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    /// Episodes to keep ready after the last one watched.
    pub ahead: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, ahead: 2 }
    }
}

/// Episodes in watching order: seasons ascending with specials (season 0) last.
fn in_order(series: &Series) -> Vec<&Episode> {
    let mut episodes: Vec<&Episode> = series.episodes.values().flatten().filter(|e| e.numeric_id() > 0).collect();
    episodes.sort_by_key(|e| (e.season == 0, e.season, e.episode_num));
    episodes
}

/// The episodes to download now: the `ahead` episodes after the last watched one (from the
/// start if none was watched), minus those already downloaded or downloading.
pub fn next_episodes<'a>(
    series: &'a Series,
    ahead: usize,
    watched: impl Fn(u32) -> bool,
    have: impl Fn(u32) -> bool,
) -> Vec<&'a Episode> {
    let episodes = in_order(series);
    let start = episodes
        .iter()
        .rposition(|e| watched(e.numeric_id()))
        .map_or(0, |last| last + 1);
    episodes
        .into_iter()
        .skip(start)
        .take(ahead)
        .filter(|e| !have(e.numeric_id()))
        .collect()
}

pub fn due(last_checked: Option<u64>, now: u64) -> bool {
    last_checked.is_none_or(|at| now.saturating_sub(at) >= INTERVAL_HOURS * 3600)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn series(seasons: &[(u32, u32)]) -> Series {
        let mut episodes: HashMap<String, Vec<Episode>> = HashMap::new();
        for &(season, count) in seasons {
            let list = (1..=count)
                .map(|n| Episode {
                    id: (season * 100 + n).to_string(),
                    season,
                    episode_num: n,
                    ..Default::default()
                })
                .collect();
            episodes.insert(season.to_string(), list);
        }
        Series {
            episodes,
            ..Default::default()
        }
    }

    fn ids(episodes: Vec<&Episode>) -> Vec<u32> {
        episodes.iter().map(|e| e.numeric_id()).collect()
    }

    #[test]
    fn picks_the_episodes_after_the_last_watched_across_seasons() {
        let show = series(&[(2, 2), (1, 3), (0, 1)]);
        let watched = |id| id == 101 || id == 103;
        assert_eq!(ids(next_episodes(&show, 2, watched, |_| false)), [201, 202]);
        assert_eq!(ids(next_episodes(&show, 2, watched, |id| id == 201)), [202]);
        assert_eq!(ids(next_episodes(&show, 3, |_| false, |_| false)), [101, 102, 103]);
        // Everything watched: nothing left but the special, which comes last.
        assert_eq!(ids(next_episodes(&show, 2, |id| id != 1, |_| false)), [1]);
        assert!(next_episodes(&show, 2, |_| true, |_| false).is_empty());
    }

    #[test]
    fn checks_every_few_hours() {
        assert!(due(None, 100));
        assert!(!due(Some(1_000), 1_000 + 3600));
        assert!(due(Some(1_000), 1_000 + INTERVAL_HOURS * 3600));
    }
}
