use super::de::{self, HasSeason};
use super::display;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// An entry of `get_series`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SeriesInfo {
    #[serde(deserialize_with = "de::u32")]
    pub num: u32,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::i64")]
    pub series_id: i64,
    #[serde(deserialize_with = "de::string")]
    pub cover: String,
    #[serde(deserialize_with = "de::string")]
    pub plot: String,
    #[serde(deserialize_with = "de::string")]
    pub cast: String,
    #[serde(deserialize_with = "de::string")]
    pub director: String,
    #[serde(deserialize_with = "de::string")]
    pub genre: String,
    // Both spellings can appear together, so not a serde alias.
    #[serde(deserialize_with = "de::string", rename = "releaseDate")]
    pub release_date: String,
    #[serde(deserialize_with = "de::string", rename = "release_date")]
    pub release_date_alt: String,
    #[serde(deserialize_with = "de::i64")]
    pub last_modified: i64,
    #[serde(deserialize_with = "de::string")]
    pub rating: String,
    #[serde(deserialize_with = "de::f32")]
    pub rating_5based: f32,
    #[serde(deserialize_with = "de::opt_string")]
    pub category_id: Option<String>,
    #[serde(deserialize_with = "de::string_list")]
    pub backdrop_path: Vec<String>,
    #[serde(deserialize_with = "de::string")]
    pub youtube_trailer: String,
    #[serde(deserialize_with = "de::string")]
    pub episode_run_time: String,
}

impl SeriesInfo {
    pub fn poster(&self) -> Option<&str> {
        display::image_url(&self.cover)
    }

    pub fn backdrop(&self) -> Option<&str> {
        self.backdrop_path.iter().find_map(|b| display::image_url(b))
    }

    pub fn rating(&self) -> Option<f32> {
        display::rating10(&self.rating, self.rating_5based)
    }

    pub fn release_date(&self) -> Option<&str> {
        display::present(&self.release_date).or_else(|| display::present(&self.release_date_alt))
    }

    pub fn year(&self) -> Option<u16> {
        display::year(self.release_date().unwrap_or_default(), &self.name)
    }

    pub fn plot(&self) -> Option<&str> {
        display::present(&self.plot)
    }

    pub fn cast(&self) -> Option<&str> {
        display::present(&self.cast)
    }

    pub fn director(&self) -> Option<&str> {
        display::present(&self.director)
    }

    pub fn genre(&self) -> Option<&str> {
        display::present(&self.genre)
    }

    pub fn trailer(&self) -> Option<&str> {
        display::present(&self.youtube_trailer)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct EpisodeInfo {
    #[serde(deserialize_with = "de::string")]
    pub movie_image: String,
    #[serde(deserialize_with = "de::string")]
    pub plot: String,
    #[serde(deserialize_with = "de::string")]
    pub duration: String,
    #[serde(deserialize_with = "de::u32")]
    pub duration_secs: u32,
    #[serde(deserialize_with = "de::string")]
    pub releasedate: String,
    #[serde(deserialize_with = "de::string")]
    pub rating: String,
}

impl EpisodeInfo {
    pub fn thumbnail(&self) -> Option<&str> {
        display::image_url(&self.movie_image)
    }

    pub fn plot(&self) -> Option<&str> {
        display::present(&self.plot)
    }

    pub fn duration(&self) -> Option<String> {
        display::duration(&self.duration, self.duration_secs.into())
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Episode {
    #[serde(deserialize_with = "de::string")]
    pub id: String,
    #[serde(deserialize_with = "de::u32")]
    pub episode_num: u32,
    #[serde(deserialize_with = "de::string")]
    pub title: String,
    #[serde(deserialize_with = "de::string")]
    pub container_extension: String,
    #[serde(deserialize_with = "de::u32")]
    pub season: u32,
    #[serde(deserialize_with = "de::object_or_default")]
    pub info: EpisodeInfo,
}

impl Episode {
    /// Episode ids are numeric strings; downloads and the watched list key on the number.
    pub fn numeric_id(&self) -> u32 {
        self.id.trim().parse().unwrap_or(0)
    }
}

impl HasSeason for Episode {
    fn season(&self) -> u32 {
        self.season
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SerieDetails {
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::string")]
    pub cover: String,
    #[serde(deserialize_with = "de::string")]
    pub plot: String,
    #[serde(deserialize_with = "de::string")]
    pub cast: String,
    #[serde(deserialize_with = "de::string")]
    pub genre: String,
    #[serde(deserialize_with = "de::string", rename = "releaseDate")]
    pub release_date: String,
    #[serde(deserialize_with = "de::string", rename = "release_date")]
    pub release_date_alt: String,
    #[serde(deserialize_with = "de::string")]
    pub director: String,
    #[serde(deserialize_with = "de::string")]
    pub rating: String,
    #[serde(deserialize_with = "de::f32")]
    pub rating_5based: f32,
    #[serde(deserialize_with = "de::string_list")]
    pub backdrop_path: Vec<String>,
    #[serde(deserialize_with = "de::string")]
    pub youtube_trailer: String,
}

impl SerieDetails {
    pub fn poster(&self) -> Option<&str> {
        display::image_url(&self.cover)
    }

    pub fn backdrop(&self) -> Option<&str> {
        self.backdrop_path.iter().find_map(|b| display::image_url(b))
    }

    pub fn rating(&self) -> Option<f32> {
        display::rating10(&self.rating, self.rating_5based)
    }

    pub fn release_date(&self) -> Option<&str> {
        display::present(&self.release_date).or_else(|| display::present(&self.release_date_alt))
    }

    pub fn plot(&self) -> Option<&str> {
        display::present(&self.plot)
    }

    pub fn cast(&self) -> Option<&str> {
        display::present(&self.cast)
    }

    pub fn director(&self) -> Option<&str> {
        display::present(&self.director)
    }

    pub fn genre(&self) -> Option<&str> {
        display::present(&self.genre)
    }
}

/// Response of `get_series_info`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Series {
    #[serde(deserialize_with = "de::object_or_default")]
    pub info: SerieDetails,
    #[serde(deserialize_with = "de::episodes_by_season")]
    pub episodes: HashMap<String, Vec<Episode>>,
}

impl Series {
    /// Season keys in numeric order ("2" before "10").
    pub fn sorted_seasons(&self) -> Vec<String> {
        let mut seasons: Vec<String> = self.episodes.keys().cloned().collect();
        seasons.sort_by_key(|s| (s.parse::<u32>().unwrap_or(u32::MAX), s.clone()));
        seasons
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RecentlyWatchedSerie {
    pub category_id: String,
    pub id: i64,
    pub watched_at: u64,
}
