use crate::api::error::ApiError;
use crate::models::{AccountInfo, Category, LiveStream, Movie, MovieDetails, Series, SeriesInfo};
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
    client: reqwest::Client,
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

    pub fn client(&self) -> &reqwest::Client {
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

    /// The channel's guide, including past programmes that can be replayed (catch-up).
    pub async fn epg(&self, stream_id: u32) -> Result<Vec<crate::models::epg::Programme>, ApiError> {
        let value: serde_json::Value = self
            .call(&format!("&action=get_simple_data_table&stream_id={stream_id}"))
            .await?;
        Ok(crate::models::epg::parse(&value))
    }

    /// Replays a past programme from the panel's archive.
    pub fn catchup_url(&self, stream_id: u32, programme: &crate::models::epg::Programme) -> Option<String> {
        let start = crate::models::epg::catchup_start(&programme.start_local)?;
        let minutes = ((programme.end - programme.start) / 60).max(1);
        Some(format!(
            "{}/timeshift/{}/{}/{minutes}/{start}/{stream_id}.ts",
            self.creds.base_url(),
            self.creds.username,
            self.creds.password,
        ))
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

/// Blocking client for the download threads. Downloads are long, so there's no total timeout
/// (the blocking default is 30 seconds, which would cut off large files).
pub fn download_client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(None)
        .user_agent("Mozilla/5.0 (xtream-player)")
        .build()
        .expect("Failed to build download client")
}

/// Configures TLS on a `reqwest::ClientBuilder`. On Android we use Mozilla's `webpki-roots`
/// directly in pure Rust so HTTPS (Stremio, Cinemeta, Metahub, IPTV) never fails on Android TV's
/// platform verifier JNI bridge.
pub fn configure_tls(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    #[cfg(target_os = "android")]
    {
        let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let mut config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("rustls default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        builder.tls_backend_preconfigured(config)
    }
    #[cfg(not(target_os = "android"))]
    {
        builder
    }
}

/// Shared settings for every async HTTP client in the app.
pub fn http_client() -> reqwest::Client {
    configure_tls(reqwest::Client::builder())
        .connect_timeout(Duration::from_secs(15))
        .tcp_keepalive(Duration::from_secs(30))
        .pool_max_idle_per_host(16)
        // Many panels reject requests without a browser-like user agent.
        .user_agent("Mozilla/5.0 (xtream-player)")
        .build()
        .expect("Failed to build HTTP client")
}

/// Joins an error and its sources, so the real cause (DNS, TLS, proxy...) reaches the log.
fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    text
}

async fn fetch_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, ApiError> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| ApiError::NetworkError(error_chain(&e.without_url())))?;
    let status = response.status().as_u16();
    if status == 401 || status == 403 {
        return Err(ApiError::AuthenticationFailed);
    }
    if matches!(status, 429 | 469 | 503) {
        return Err(ApiError::RateLimited);
    }
    if !(200..300).contains(&status) {
        return Err(ApiError::NetworkError(format!("HTTP {status}")));
    }
    response
        .bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| ApiError::NetworkError(error_chain(&e.without_url())))
}

pub async fn fetch_image(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, ApiError> {
    fetch_bytes(client, url).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn errors_never_contain_credentials() {
        let client = reqwest::Client::new();
        let url = "http://127.0.0.1:9/player_api.php?username=demo&password=hunter2";
        let err = fetch_bytes(&client, url).await.unwrap_err().to_string();
        assert!(!err.contains("hunter2") && !err.contains("username"), "{err}");
    }
}
