use crate::api::error::ApiError;
use crate::models::{AccountInfo, Category, LiveStream, Movie, MovieDetails, Series, SeriesInfo};
use isahc::config::{Configurable, RedirectPolicy};
use isahc::{AsyncReadResponseExt, HttpClient};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_ATTEMPTS: u32 = 3;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Credentials {
    pub url: String,
    pub username: String,
    pub password: String,
}

impl Credentials {
    /// Server URL without a trailing slash, with `http://` added when no scheme was typed.
    pub fn base_url(&self) -> String {
        let url = self.url.trim().trim_end_matches('/');
        if url.contains("://") {
            url.to_string()
        } else {
            format!("http://{url}")
        }
    }
}

/// Minimum pause between two API calls. Panels ban clients that burst requests (seen: HTTP 469
/// for the whole account after ~60 calls in a few seconds, lasting over ten minutes).
const MIN_SPACING: Duration = Duration::from_millis(800);

#[derive(Clone)]
pub struct Xtream {
    client: HttpClient,
    creds: Credentials,
    /// Serializes API calls (one in flight at a time) and holds the time the last one ended.
    gate: Arc<tokio::sync::Mutex<Option<Instant>>>,
}

#[derive(Deserialize)]
struct LoginResponse {
    #[serde(default)]
    user_info: Option<AccountInfo>,
}

impl Xtream {
    pub fn new(creds: Credentials) -> Self {
        Xtream {
            client: http_client(),
            creds,
            gate: Default::default(),
        }
    }

    async fn call<T: DeserializeOwned>(&self, query: &str) -> Result<T, ApiError> {
        let url = self.api_url(query);
        let mut last_error = ApiError::NetworkError("no attempt made".into());
        for attempt in 1..=MAX_ATTEMPTS {
            let result = {
                let mut last = self.gate.lock().await;
                if let Some(at) = *last {
                    tokio::time::sleep_until((at + MIN_SPACING).into()).await;
                }
                let result = fetch_bytes(&self.client, &url).await;
                *last = Some(Instant::now());
                result
            };
            match result {
                Ok(body) => {
                    return serde_json::from_slice(&body)
                        .map_err(|e| ApiError::InvalidResponse(e.to_string()));
                }
                Err(ApiError::AuthenticationFailed) => return Err(ApiError::AuthenticationFailed),
                Err(ApiError::RateLimited) => {
                    log::warn!("[API] Rate limited ({query}), attempt {attempt}/{MAX_ATTEMPTS}");
                    last_error = ApiError::RateLimited;
                    if attempt < MAX_ATTEMPTS {
                        tokio::time::sleep(Duration::from_secs(10 * attempt as u64)).await;
                    }
                }
                Err(err) => {
                    log::warn!("[API] Attempt {attempt}/{MAX_ATTEMPTS} failed ({query}): {err}");
                    last_error = err;
                    if attempt < MAX_ATTEMPTS {
                        tokio::time::sleep(Duration::from_secs(attempt as u64)).await;
                    }
                }
            }
        }
        Err(last_error)
    }

    pub fn client(&self) -> &HttpClient {
        &self.client
    }

    pub fn credentials(&self) -> &Credentials {
        &self.creds
    }

    fn api_url(&self, query: &str) -> String {
        format!(
            "{}/player_api.php?username={}&password={}{}",
            self.creds.base_url(),
            self.creds.username,
            self.creds.password,
            query
        )
    }

    pub async fn authenticate(&self) -> Result<AccountInfo, ApiError> {
        let response: LoginResponse = self.call("").await?;
        match response.user_info {
            Some(info) if info.auth == 1 => Ok(info),
            _ => Err(ApiError::AuthenticationFailed),
        }
    }

    pub async fn live_categories(&self) -> Result<Vec<Category>, ApiError> {
        self.list("&action=get_live_categories").await
    }

    pub async fn vod_categories(&self) -> Result<Vec<Category>, ApiError> {
        self.list("&action=get_vod_categories").await
    }

    pub async fn series_categories(&self) -> Result<Vec<Category>, ApiError> {
        self.list("&action=get_series_categories").await
    }

    pub async fn live_streams(&self) -> Result<Vec<LiveStream>, ApiError> {
        self.list("&action=get_live_streams").await
    }

    pub async fn vod_streams(&self) -> Result<Vec<Movie>, ApiError> {
        self.list("&action=get_vod_streams").await
    }

    pub async fn series(&self) -> Result<Vec<SeriesInfo>, ApiError> {
        self.list("&action=get_series").await
    }

    pub async fn series_info(&self, series_id: i64) -> Result<Series, ApiError> {
        self.call(&format!("&action=get_series_info&series_id={series_id}"))
            .await
    }

    pub async fn vod_info(&self, vod_id: u32) -> Result<MovieDetails, ApiError> {
        self.call(&format!("&action=get_vod_info&vod_id={vod_id}"))
            .await
    }

    async fn list<T: DeserializeOwned>(&self, query: &str) -> Result<Vec<T>, ApiError> {
        let (items, skipped) = parse_list(self.call(query).await?)?;
        if skipped > 0 {
            log::warn!("[API] Skipped {skipped} malformed entries for {query}");
        }
        Ok(items)
    }

    pub fn live_url(&self, stream: &LiveStream) -> String {
        if !stream.direct_source.is_empty() {
            return stream.direct_source.clone();
        }
        self.stream_url("live", stream.stream_id, "ts")
    }

    pub fn movie_url(&self, movie: &Movie) -> String {
        if !movie.direct_source.is_empty() {
            return movie.direct_source.clone();
        }
        self.stream_url("movie", movie.stream_id, &movie.container_extension)
    }

    pub fn episode_url(&self, episode_id: &str, extension: &str) -> String {
        format!(
            "{}/series/{}/{}/{}.{}",
            self.creds.base_url(),
            self.creds.username,
            self.creds.password,
            episode_id,
            extension
        )
    }

    fn stream_url(&self, kind: &str, id: u32, extension: &str) -> String {
        format!(
            "{}/{}/{}/{}/{}.{}",
            self.creds.base_url(),
            kind,
            self.creds.username,
            self.creds.password,
            id,
            extension
        )
    }
}

/// A list response, skipping malformed entries rather than failing on the first odd item.
/// Returns the items and how many were skipped.
pub fn parse_list<T: DeserializeOwned>(value: serde_json::Value) -> Result<(Vec<T>, usize), ApiError> {
    let values = match value {
        serde_json::Value::Array(values) => values,
        serde_json::Value::Object(map) => map.into_iter().map(|(_, v)| v).collect(),
        // Some providers answer an empty list with `null`.
        serde_json::Value::Null => Vec::new(),
        other => {
            return Err(ApiError::InvalidResponse(format!(
                "expected a list, got {}",
                other.to_string().chars().take(80).collect::<String>()
            )))
        }
    };
    let total = values.len();
    let items: Vec<T> = values
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();
    let skipped = total - items.len();
    Ok((items, skipped))
}

pub fn http_client() -> HttpClient {
    HttpClient::builder()
        .redirect_policy(RedirectPolicy::Follow)
        .connect_timeout(Duration::from_secs(15))
        .tcp_keepalive(Duration::from_secs(30))
        .max_connections_per_host(16)
        // Many panels reject requests without a browser-like user agent.
        .default_header("User-Agent", "Mozilla/5.0 (xtream-player)")
        .build()
        .expect("Failed to build HTTP client")
}

async fn fetch_bytes(client: &HttpClient, url: &str) -> Result<Vec<u8>, ApiError> {
    let mut response = client
        .get_async(url)
        .await
        .map_err(|e| ApiError::NetworkError(e.to_string()))?;
    let status = response.status();
    if status == 401 || status == 403 {
        return Err(ApiError::AuthenticationFailed);
    }
    if matches!(status.as_u16(), 429 | 469 | 503) {
        return Err(ApiError::RateLimited);
    }
    if !status.is_success() {
        return Err(ApiError::NetworkError(format!("HTTP {status}")));
    }
    response
        .bytes()
        .await
        .map_err(|e| ApiError::NetworkError(e.to_string()))
}

pub async fn fetch_image(client: &HttpClient, url: &str) -> Result<Vec<u8>, ApiError> {
    fetch_bytes(client, url).await
}
