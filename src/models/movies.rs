use super::{de, display};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Movie {
    #[serde(deserialize_with = "de::u32")]
    pub num: u32,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::u32")]
    pub stream_id: u32,
    #[serde(deserialize_with = "de::string")]
    pub stream_icon: String,
    #[serde(deserialize_with = "de::f32")]
    pub rating_5based: f32,
    #[serde(deserialize_with = "de::i64")]
    pub added: i64,
    #[serde(deserialize_with = "de::string")]
    pub category_id: String,
    #[serde(deserialize_with = "de::string")]
    pub container_extension: String,
    #[serde(deserialize_with = "de::string")]
    pub direct_source: String,
    /// Out of 10; arrives as a string, number or null.
    #[serde(deserialize_with = "de::string")]
    pub rating: String,
    #[serde(deserialize_with = "de::u32")]
    pub is_adult: u32,
}

impl Movie {
    pub fn poster(&self) -> Option<&str> {
        display::image_url(&self.stream_icon)
    }

    pub fn rating(&self) -> Option<f32> {
        display::rating10(&self.rating, self.rating_5based)
    }

    pub fn year(&self) -> Option<u16> {
        display::year("", &self.name)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RecentlyWatchedMovie {
    pub category_id: String,
    pub stream_id: u32,
    pub watched_at: u64,
}

/// Response of `get_vod_info`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MovieDetails {
    #[serde(deserialize_with = "de::object_or_default")]
    pub info: MovieInfo,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MovieInfo {
    #[serde(deserialize_with = "de::string")]
    pub movie_image: String,
    #[serde(deserialize_with = "de::string_list")]
    pub backdrop_path: Vec<String>,
    #[serde(deserialize_with = "de::string")]
    pub backdrop: String,
    // Providers send either or both spellings of these, so they can't be serde aliases
    // (a duplicate key would fail the whole object).
    #[serde(deserialize_with = "de::string")]
    pub plot: String,
    #[serde(deserialize_with = "de::string")]
    pub description: String,
    #[serde(deserialize_with = "de::string")]
    pub cast: String,
    #[serde(deserialize_with = "de::string")]
    pub actors: String,
    #[serde(deserialize_with = "de::string")]
    pub director: String,
    #[serde(deserialize_with = "de::string")]
    pub genre: String,
    #[serde(deserialize_with = "de::string")]
    pub releasedate: String,
    #[serde(deserialize_with = "de::string")]
    pub release_date: String,
    #[serde(deserialize_with = "de::string")]
    pub rating: String,
    #[serde(deserialize_with = "de::string")]
    pub duration: String,
    #[serde(deserialize_with = "de::u32")]
    pub duration_secs: u32,
    #[serde(deserialize_with = "de::string")]
    pub youtube_trailer: String,
    #[serde(deserialize_with = "de::string")]
    pub tmdb_id: String,
}

fn first<'a>(a: &'a str, b: &'a str) -> Option<&'a str> {
    display::present(a).or_else(|| display::present(b))
}

impl MovieInfo {
    pub fn plot(&self) -> Option<&str> {
        first(&self.plot, &self.description)
    }

    /// Both description fields; panels sometimes put a different language in each.
    pub fn plots(&self) -> impl Iterator<Item = &str> {
        [self.plot.as_str(), self.description.as_str()].into_iter().filter_map(display::present)
    }

    pub fn cast(&self) -> Option<&str> {
        first(&self.cast, &self.actors)
    }

    pub fn release_date(&self) -> Option<&str> {
        first(&self.releasedate, &self.release_date)
    }

    pub fn genre(&self) -> Option<&str> {
        display::present(&self.genre)
    }

    pub fn director(&self) -> Option<&str> {
        display::present(&self.director)
    }

    pub fn rating(&self) -> Option<f32> {
        display::rating10(&self.rating, 0.0)
    }

    pub fn duration(&self) -> Option<String> {
        display::duration(&self.duration, self.duration_secs.into())
    }

    pub fn poster(&self) -> Option<&str> {
        display::image_url(&self.movie_image)
    }

    pub fn backdrop(&self) -> Option<&str> {
        self.backdrop_path
            .iter()
            .find_map(|b| display::image_url(b))
            .or_else(|| display::image_url(&self.backdrop))
    }

    pub fn trailer(&self) -> Option<&str> {
        display::present(&self.youtube_trailer)
    }
}
