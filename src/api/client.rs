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
/// for the whole account after ~60 calls in a few seconds, lasting over half an hour).
const MIN_SPACING: Duration = Duration::from_millis(1000);
/// After the panel answers "too many requests", nothing is sent to it for this long: retrying
/// while banned only extends the ban.
const COOLDOWN: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct Gate {
    last: Option<Instant>,
    blocked_until: Option<Instant>,
}

#[derive(Clone)]
pub struct Xtream {
    client: HttpClient,
    creds: Credentials,
    /// Serializes requests to the panel (one in flight at a time).
    gate: Arc<tokio::sync::Mutex<Gate>>,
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

    /// Fetches `url` from the panel through the request gate.
    async fn gated_fetch(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let mut gate = self.gate.lock().await;
        if gate.blocked_until.is_some_and(|until| Instant::now() < until) {
            return Err(ApiError::RateLimited);
        }
        if let Some(at) = gate.last {
            tokio::time::sleep_until((at + MIN_SPACING).into()).await;
        }
        let result = fetch_bytes(&self.client, url).await;
        gate.last = Some(Instant::now());
        if matches!(result, Err(ApiError::RateLimited)) {
            log::warn!("[API] Panel is rate limiting; pausing requests for {}s", COOLDOWN.as_secs());
            gate.blocked_until = Some(Instant::now() + COOLDOWN);
        }
        result
    }

    /// Time left before requests are sent to the panel again after it rate limited us.
    pub async fn cooldown_remaining(&self) -> Option<Duration> {
        let gate = self.gate.lock().await;
        gate.blocked_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
    }

    /// Images hosted on the panel itself go through the same gate as API calls.
    pub fn is_panel_url(&self, url: &str) -> bool {
        fn host(url: &str) -> &str {
            let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
            rest.split(['/', '?']).next().unwrap_or_default()
        }
        !self.creds.url.trim().is_empty() && host(url).eq_ignore_ascii_case(host(&self.creds.base_url()))
    }

    pub async fn fetch_panel_image(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        self.gated_fetch(url).await
    }

    async fn call<T: DeserializeOwned>(&self, query: &str) -> Result<T, ApiError> {
        let url = self.api_url(query);
        let mut last_error = ApiError::NetworkError("no attempt made".into());
        for attempt in 1..=MAX_ATTEMPTS {
            match self.gated_fetch(&url).await {
                Ok(body) => {
                    return serde_json::from_slice(&body)
                        .map_err(|e| ApiError::InvalidResponse(e.to_string()));
                }
                Err(err @ (ApiError::AuthenticationFailed | ApiError::RateLimited)) => return Err(err),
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
