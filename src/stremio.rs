//! Stremio addon protocol client.
//!
//! An addon is a base URL serving `manifest.json` and `/{resource}/{type}/{id}[/{extra}].json`.
//! Catalog/meta addons (Cinemeta) provide posters and descriptions; stream addons (Torrentio
//! configured with a debrid service, MediaFusion, Comet, …) return playable HTTP links.
//!
//! Addon URLs can embed a debrid API key, so they are never logged.

use crate::models::de;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const CINEMETA: &str = "https://v3-cinemeta.strem.io/manifest.json";

#[derive(Debug)]
pub struct StremioError(pub String);

impl std::fmt::Display for StremioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StremioError {}

type Result<T> = std::result::Result<T, StremioError>;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogExtra {
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(rename = "isRequired")]
    pub is_required: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Catalog {
    #[serde(rename = "type", deserialize_with = "de::string")]
    pub kind: String,
    #[serde(deserialize_with = "de::string")]
    pub id: String,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    pub extra: Vec<CatalogExtra>,
}

impl Catalog {
    pub fn supports(&self, extra: &str) -> bool {
        self.extra.iter().any(|e| e.name == extra)
    }

    /// Catalogs that can be listed without a search query or other required argument.
    pub fn is_browsable(&self) -> bool {
        !self.extra.iter().any(|e| e.is_required)
    }
}

/// `resources` entries are either a name or `{ "name": .., "types": [..], "idPrefixes": [..] }`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Resource {
    Name(String),
    Full {
        name: String,
        #[serde(default)]
        types: Vec<String>,
        #[serde(default, rename = "idPrefixes")]
        id_prefixes: Option<Vec<String>>,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    #[serde(deserialize_with = "de::string")]
    pub id: String,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::string")]
    pub version: String,
    #[serde(deserialize_with = "de::string")]
    pub description: String,
    #[serde(deserialize_with = "de::string")]
    pub logo: String,
    pub types: Vec<String>,
    pub catalogs: Vec<Catalog>,
    pub resources: Vec<Resource>,
    #[serde(rename = "idPrefixes")]
    pub id_prefixes: Option<Vec<String>>,
}

impl Manifest {
    /// Whether the addon serves `resource` for `kind` items whose id starts with a supported prefix.
    pub fn provides(&self, resource: &str, kind: &str, id: &str) -> bool {
        let prefix_ok = |prefixes: &Option<Vec<String>>| {
            prefixes
                .as_ref()
                .is_none_or(|p| p.is_empty() || p.iter().any(|prefix| id.starts_with(prefix.as_str())))
        };
        self.resources.iter().any(|r| match r {
            Resource::Name(name) => {
                name == resource && self.types.iter().any(|t| t == kind) && prefix_ok(&self.id_prefixes)
            }
            Resource::Full {
                name,
                types,
                id_prefixes,
            } => {
                name == resource
                    && (types.is_empty() && self.types.iter().any(|t| t == kind) || types.iter().any(|t| t == kind))
                    && prefix_ok(if id_prefixes.is_some() { id_prefixes } else { &self.id_prefixes })
            }
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Addon {
    /// Full `.../manifest.json` URL as entered by the user (may contain a debrid key).
    pub manifest_url: String,
    pub manifest: Manifest,
}

impl Addon {
    pub fn base_url(&self) -> &str {
        base_url(&self.manifest_url)
    }

    pub fn provides(&self, resource: &str, kind: &str, id: &str) -> bool {
        self.manifest.provides(resource, kind, id)
    }
}

fn base_url(manifest_url: &str) -> &str {
    let url = manifest_url.trim().trim_end_matches('/');
    url.strip_suffix("/manifest.json").unwrap_or(url)
}

/// Accepts `stremio://host/.../manifest.json` links (what addon pages' "Install" buttons open)
/// and bare base URLs.
pub fn normalize_manifest_url(input: &str) -> String {
    let url = input.trim();
    let url = match url.strip_prefix("stremio://") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_string(),
    };
    if url.ends_with("manifest.json") {
        url
    } else {
        format!("{}/manifest.json", url.trim_end_matches('/'))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MetaPreview {
    #[serde(deserialize_with = "de::string")]
    pub id: String,
    #[serde(rename = "type", deserialize_with = "de::string")]
    pub kind: String,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::string")]
    pub poster: String,
    #[serde(deserialize_with = "de::string")]
    pub background: String,
    #[serde(deserialize_with = "de::string")]
    pub logo: String,
    #[serde(deserialize_with = "de::string")]
    pub description: String,
    #[serde(rename = "releaseInfo", deserialize_with = "de::string")]
    pub release_info: String,
    #[serde(rename = "imdbRating", deserialize_with = "de::string")]
    pub imdb_rating: String,
    #[serde(deserialize_with = "de::string_list")]
    pub genres: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    #[serde(deserialize_with = "de::string")]
    pub id: String,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::string")]
    pub title: String,
    #[serde(deserialize_with = "de::u32")]
    pub season: u32,
    #[serde(deserialize_with = "de::u32")]
    pub episode: u32,
    #[serde(deserialize_with = "de::string")]
    pub released: String,
    #[serde(deserialize_with = "de::string")]
    pub thumbnail: String,
    #[serde(deserialize_with = "de::string")]
    pub overview: String,
    #[serde(deserialize_with = "de::string")]
    pub description: String,
}

impl Video {
    pub fn title(&self) -> &str {
        crate::models::display::present(&self.name)
            .or_else(|| crate::models::display::present(&self.title))
            .unwrap_or_default()
    }

    pub fn overview(&self) -> Option<&str> {
        crate::models::display::present(&self.overview)
            .or_else(|| crate::models::display::present(&self.description))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Trailer {
    #[serde(deserialize_with = "de::string")]
    pub source: String,
    #[serde(rename = "type", deserialize_with = "de::string")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    #[serde(deserialize_with = "de::string")]
    pub id: String,
    #[serde(rename = "type", deserialize_with = "de::string")]
    pub kind: String,
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::string")]
    pub poster: String,
    #[serde(deserialize_with = "de::string")]
    pub background: String,
    #[serde(deserialize_with = "de::string")]
    pub logo: String,
    #[serde(deserialize_with = "de::string")]
    pub description: String,
    #[serde(rename = "releaseInfo", deserialize_with = "de::string")]
    pub release_info: String,
    #[serde(deserialize_with = "de::string")]
    pub year: String,
    #[serde(deserialize_with = "de::string")]
    pub runtime: String,
    #[serde(rename = "imdbRating", deserialize_with = "de::string")]
    pub imdb_rating: String,
    #[serde(deserialize_with = "de::string_list")]
    pub genres: Vec<String>,
    #[serde(deserialize_with = "de::string_list")]
    pub cast: Vec<String>,
    #[serde(deserialize_with = "de::string_list")]
    pub director: Vec<String>,
    #[serde(deserialize_with = "de::string")]
    pub imdb_id: String,
    pub trailers: Vec<Trailer>,
    pub videos: Vec<Video>,
    /// Cast with photos, added by `metadata` (TVmaze, Wikidata); not part of Stremio's format.
    pub people: Vec<Person>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub name: String,
    /// The name in other languages, to match a provider's cast list (often Arabic).
    pub other_names: Vec<String>,
    pub character: String,
    pub photo: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyHeaders {
    #[serde(default)]
    pub request: std::collections::HashMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorHints {
    #[serde(rename = "bingeGroup", deserialize_with = "de::string")]
    pub binge_group: String,
    #[serde(deserialize_with = "de::string")]
    pub filename: String,
    #[serde(rename = "videoSize", deserialize_with = "de::i64")]
    pub video_size: i64,
    #[serde(rename = "notWebReady")]
    pub not_web_ready: bool,
    #[serde(rename = "proxyHeaders")]
    pub proxy_headers: ProxyHeaders,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stream {
    #[serde(deserialize_with = "de::string")]
    pub name: String,
    #[serde(deserialize_with = "de::string")]
    pub title: String,
    #[serde(deserialize_with = "de::string")]
    pub description: String,
    #[serde(deserialize_with = "de::string")]
    pub url: String,
    #[serde(rename = "ytId", deserialize_with = "de::string")]
    pub yt_id: String,
    #[serde(rename = "infoHash", deserialize_with = "de::string")]
    pub info_hash: String,
    #[serde(rename = "externalUrl", deserialize_with = "de::string")]
    pub external_url: String,
    #[serde(rename = "behaviorHints")]
    pub behavior_hints: BehaviorHints,
}

impl Stream {
    /// A direct HTTP(S) link the player can safely open (debrid-resolved or plain HTTP).
    /// Any P2P/torrent stream (`infoHash`, `magnet:`, `.torrent`, loopback torrent daemon, or
    /// non-HTTP(S) scheme) is hard-blocked.
    pub fn playable_url(&self) -> Option<&str> {
        if !self.info_hash.trim().is_empty() {
            return None;
        }
        let url = self.url.trim();
        crate::player::is_safe_http_url(url).then_some(url)
    }

    /// Custom HTTP request headers required by the stream (`behaviorHints.proxyHeaders.request`).
    pub fn request_headers(&self) -> Vec<(String, String)> {
        let mut headers: Vec<(String, String)> = self
            .behavior_hints
            .proxy_headers
            .request
            .iter()
            .filter_map(|(k, v)| {
                let k = k.trim();
                let v = v.trim();
                (!k.is_empty() && !v.is_empty()).then(|| (k.to_string(), v.to_string()))
            })
            .collect();
        headers.sort_by(|a, b| a.0.cmp(&b.0));
        headers
    }

    /// Addons put the quality/source on the first line of `name` and the release details
    /// in `title`/`description`.
    pub fn label(&self) -> String {
        self.name.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn details(&self) -> String {
        let text = if self.title.trim().is_empty() {
            &self.description
        } else {
            &self.title
        };
        text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

#[derive(Deserialize)]
struct CatalogResponse {
    #[serde(default)]
    metas: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct MetaResponse {
    #[serde(default)]
    meta: Option<Meta>,
}

#[derive(Deserialize)]
struct StreamsResponse {
    #[serde(default)]
    streams: Vec<serde_json::Value>,
}

#[derive(Clone)]
pub struct Stremio {
    client: reqwest::Client,
}

impl Default for Stremio {
    fn default() -> Self {
        Self::new()
    }
}

impl Stremio {
    pub fn new() -> Self {
        let client = crate::api::configure_tls(reqwest::Client::builder())
            .connect_timeout(Duration::from_secs(15))
            // Stream addons resolve debrid links on request; that can take a while.
            .timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(4)
            .user_agent("Mozilla/5.0 (xtream-player)")
            .build()
            .expect("Failed to build HTTP client");
        Stremio { client }
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| StremioError(format!("Network error: {e:?}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(StremioError(format!("HTTP {status}")));
        }
        let body = response
            .bytes()
            .await
            .map_err(|e| StremioError(format!("Network error: {}", e.without_url())))?;
        serde_json::from_slice(&body).map_err(|e| StremioError(format!("Invalid response: {e}")))
    }

    pub async fn install(&self, input: &str) -> Result<Addon> {
        let manifest_url = normalize_manifest_url(input);
        let manifest: Manifest = self.get(&manifest_url).await?;
        if manifest.id.is_empty() || manifest.name.is_empty() {
            return Err(StremioError("Not a Stremio addon manifest".into()));
        }
        Ok(Addon { manifest_url, manifest })
    }

    pub async fn catalog(&self, addon: &Addon, catalog: &Catalog, search: Option<&str>, skip: usize) -> Result<Vec<MetaPreview>> {
        let mut extra = Vec::new();
        if let Some(query) = search {
            extra.push(format!("search={}", encode(query)));
        }
        if skip > 0 {
            extra.push(format!("skip={skip}"));
        }
        let url = if extra.is_empty() {
            format!("{}/catalog/{}/{}.json", addon.base_url(), catalog.kind, encode(&catalog.id))
        } else {
            format!(
                "{}/catalog/{}/{}/{}.json",
                addon.base_url(),
                catalog.kind,
                encode(&catalog.id),
                extra.join("&")
            )
        };
        let response: CatalogResponse = self.get(&url).await?;
        Ok(response
            .metas
            .into_iter()
            .filter_map(|m| serde_json::from_value::<MetaPreview>(m).ok())
            .filter(|m| !m.id.is_empty() && !m.name.trim().is_empty())
            .collect())
    }

    pub async fn meta(&self, addon: &Addon, kind: &str, id: &str) -> Result<Option<Meta>> {
        let url = format!("{}/meta/{kind}/{}.json", addon.base_url(), encode(id));
        Ok(self.get::<MetaResponse>(&url).await?.meta)
    }

    /// `id` is an IMDb id for movies and `tt…:season:episode` for episodes.
    pub async fn streams(&self, addon: &Addon, kind: &str, id: &str) -> Result<Vec<Stream>> {
        let url = format!("{}/stream/{kind}/{}.json", addon.base_url(), encode(id));
        let response: StreamsResponse = self.get(&url).await?;
        Ok(response
            .streams
            .into_iter()
            .filter_map(|s| serde_json::from_value(s).ok())
            .collect())
    }
}

/// Percent-encodes a path segment (ids keep `:` so episode ids stay readable to addons).
pub fn encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_urls() {
        assert_eq!(
            normalize_manifest_url("stremio://torrentio.strem.fun/realdebrid=KEY/manifest.json"),
            "https://torrentio.strem.fun/realdebrid=KEY/manifest.json"
        );
        assert_eq!(
            normalize_manifest_url("https://v3-cinemeta.strem.io/"),
            "https://v3-cinemeta.strem.io/manifest.json"
        );
        assert_eq!(base_url("https://a.b/c/manifest.json"), "https://a.b/c");
    }

    #[test]
    fn resources() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"id":"t","name":"T","types":["movie","series"],"idPrefixes":["tt"],
                "resources":["stream",{"name":"meta","types":["series"],"idPrefixes":["kitsu"]}],
                "catalogs":[{"type":"movie","id":"top","extra":[{"name":"search","isRequired":true}]}]}"#,
        )
        .unwrap();
        assert!(manifest.provides("stream", "movie", "tt0111161"));
        assert!(!manifest.provides("stream", "movie", "kitsu:1"));
        assert!(manifest.provides("meta", "series", "kitsu:1"));
        assert!(!manifest.provides("meta", "movie", "kitsu:1"));
        assert!(!manifest.catalogs[0].is_browsable());
    }

    #[test]
    fn streams() {
        let stream: Stream = serde_json::from_str(
            r#"{"name":"[RD+] Torrentio\n4k","title":"Movie.2024.2160p\n👤 12 💾 20 GB","url":"https://x/y.mkv"}"#,
        )
        .unwrap();
        assert_eq!(stream.label(), "[RD+] Torrentio 4k");
        assert_eq!(stream.playable_url(), Some("https://x/y.mkv"));
        let torrent: Stream = serde_json::from_str(r#"{"name":"Torrentio","infoHash":"abc"}"#).unwrap();
        assert_eq!(torrent.playable_url(), None);
        // Even if both infoHash and url are present, or url points to local Stremio daemon, block it.
        let mixed: Stream = serde_json::from_str(
            r#"{"name":"Mixed","infoHash":"abc","url":"https://example.com/video.mkv"}"#,
        )
        .unwrap();
        assert_eq!(mixed.playable_url(), None);
        let local_p2p: Stream =
            serde_json::from_str(r#"{"name":"Local","url":"http://127.0.0.1:11470/abc/0"}"#).unwrap();
        assert_eq!(local_p2p.playable_url(), None);
    }
}
