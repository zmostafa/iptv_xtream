use super::de;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Category {
    #[serde(deserialize_with = "de::string")]
    pub category_id: String,
    #[serde(deserialize_with = "de::string")]
    pub category_name: String,
    #[serde(deserialize_with = "de::u32")]
    pub parent_id: u32,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveStream {
    #[serde(deserialize_with = "de::u32")]
    pub num: u32,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::u32")]
    pub stream_id: u32,
    #[serde(deserialize_with = "de::string")]
    pub stream_icon: String,
    #[serde(deserialize_with = "de::opt_string")]
    pub epg_channel_id: Option<String>,
    #[serde(deserialize_with = "de::i64")]
    pub added: i64,
    #[serde(deserialize_with = "de::opt_string")]
    pub category_id: Option<String>,
    #[serde(deserialize_with = "de::u32")]
    pub tv_archive: u32,
    #[serde(deserialize_with = "de::string")]
    pub direct_source: String,
    #[serde(deserialize_with = "de::u32")]
    pub is_adult: u32,
}

impl LiveStream {
    pub fn logo(&self) -> Option<&str> {
        super::display::image_url(&self.stream_icon)
    }
}

/// `user_info` block returned by `player_api.php` on login.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct AccountInfo {
    #[serde(deserialize_with = "de::string")]
    pub username: String,
    #[serde(deserialize_with = "de::u32")]
    pub auth: u32,
    #[serde(deserialize_with = "de::string")]
    pub status: String,
    #[serde(deserialize_with = "de::opt_string")]
    pub exp_date: Option<String>,
    #[serde(deserialize_with = "de::u32")]
    pub max_connections: u32,
    #[serde(deserialize_with = "de::u32")]
    pub active_cons: u32,
}
