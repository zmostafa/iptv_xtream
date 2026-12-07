//! Free metadata for provider content: posters, backdrops, cast, ratings and episode guides.
//!
//! - Cinemeta (Stremio's public catalog, no key) for movies and series.
//! - TVmaze (no key) as the series fallback; it also finds Arabic titles.
//! - Wikidata maps the provider's TMDB id to an IMDb id, the key every Stremio addon uses, and
//!   has photos of the cast (TVmaze has them for series).
//! - Metahub (Cinemeta's image host) has a landscape backdrop for most IMDb ids.
//!
//! Matches are cached (misses too, for a week) so each title is looked up once.

use crate::db::Database;
use crate::models::display;
use crate::search::normalize;
use crate::stremio::{encode, Meta, MetaPreview, Person, Video};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CINEMETA: &str = "https://v3-cinemeta.strem.io";
const MISS_TTL_SECS: u64 = 7 * 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Movie,
    Series,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Movie => "movie",
            Kind::Series => "series",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Cached {
    meta: Option<Meta>,
    fetched_at: u64,
}

#[derive(Serialize, Deserialize)]
struct CachedText {
    text: Option<String>,
    fetched_at: u64,
}

#[derive(Serialize, Deserialize)]
struct CachedPeople {
    people: Vec<Person>,
    fetched_at: u64,
}

/// Cinemeta's landscape backdrop for an IMDb id (it may not exist for obscure titles).
pub fn metahub_background(imdb_id: &str) -> String {
    format!("https://images.metahub.space/background/medium/{}/img", encode(imdb_id))
}

/// Cinemeta's title logo (a transparent image of the title) for an IMDb id.
pub fn metahub_logo(imdb_id: &str) -> String {
    format!("https://images.metahub.space/logo/medium/{}/img", encode(imdb_id))
}

/// A Wikimedia Commons file link (`.../Special:FilePath/Name.jpg`) as a small thumbnail.
fn commons_thumbnail(file: &str) -> String {
    format!("{}?width=240", file.replacen("http://", "https://", 1))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct Metadata {
    client: reqwest::Client,
    db: Database,
}

impl Metadata {
    pub fn new(db: Database) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            // Wikidata asks clients to identify themselves.
            .user_agent("xtream-player/0.4 (https://github.com/zyadmostafa/iptv_xtream)")
            .build()
            .expect("Failed to build HTTP client");
        Metadata { client, db }
    }

    fn cache_key(kind: Kind, key: &str) -> String {
        format!("meta_{}_{key}", kind.as_str())
    }

    /// The cached match, if this title was looked up before (`Some(None)`: known miss).
    pub fn cached(&self, kind: Kind, key: &str) -> Option<Option<Meta>> {
        let cached: Cached = self.db.get(&Self::cache_key(kind, key))?;
        let partial = cached.meta.as_ref().is_none_or(|m| m.name.is_empty());
        if partial && now_secs().saturating_sub(cached.fetched_at) > MISS_TTL_SECS {
            return None;
        }
        Some(cached.meta)
    }

    /// Looks up `name` (cleaned of provider prefixes and tags), preferring an exact id when the
    /// provider sent a TMDB id. `key` identifies the provider item in the cache.
    pub async fn lookup(&self, kind: Kind, key: &str, name: &str, year: Option<u16>, tmdb_id: Option<&str>) -> Option<Meta> {
        if let Some(cached) = self.cached(kind, key) {
            return cached;
        }
        let meta = self.find(kind, name, year, tmdb_id).await;
        self.db.save(
            &Self::cache_key(kind, key),
            &Cached {
                meta: meta.clone(),
                fetched_at: now_secs(),
            },
        );
        meta
    }

    async fn find(&self, kind: Kind, name: &str, year: Option<u16>, tmdb_id: Option<&str>) -> Option<Meta> {
        let mut imdb_id = None;
        if let Some(tmdb) = tmdb_id.and_then(display::present) {
            if let Some(imdb) = self.imdb_from_tmdb(kind, tmdb).await {
                if let Some(meta) = self.cinemeta_meta(kind, &imdb).await {
                    return Some(meta);
                }
                imdb_id = Some(imdb);
            }
        }
        let meta = self.find_by_title(kind, name, year).await;
        // Cinemeta unreachable: the IMDb id alone still finds a backdrop and cast photos.
        meta.or_else(|| {
            imdb_id.map(|imdb| Meta {
                id: imdb.clone(),
                kind: kind.as_str().into(),
                imdb_id: imdb,
                ..Default::default()
            })
        })
    }

    async fn find_by_title(&self, kind: Kind, name: &str, year: Option<u16>) -> Option<Meta> {
        let title = clean_title(name);
        if title.is_empty() {
            return None;
        }
        if let Some(preview) = self.cinemeta_search(kind, &title, year).await {
            if let Some(meta) = self.cinemeta_meta(kind, &preview.id).await {
                return Some(meta);
            }
        }
        if kind == Kind::Series {
            return self.tvmaze(&title, year).await;
        }
        None
    }

    fn people_key(imdb_id: &str) -> String {
        format!("people_{imdb_id}")
    }

    /// The cast photos found earlier for `imdb_id`, if it was looked up (misses for a week).
    pub fn cached_people(&self, imdb_id: &str) -> Option<Vec<Person>> {
        let cached: CachedPeople = self.db.get(&Self::people_key(imdb_id))?;
        if cached.people.is_empty() && now_secs().saturating_sub(cached.fetched_at) > MISS_TTL_SECS {
            return None;
        }
        Some(cached.people)
    }

    /// Cast members with a photo on Wikidata (names in English and Arabic), cached per title.
    pub async fn people(&self, imdb_id: &str) -> Vec<Person> {
        if let Some(people) = self.cached_people(imdb_id) {
            return people;
        }
        if !imdb_id.starts_with("tt") || !imdb_id[2..].chars().all(|c| c.is_ascii_digit()) {
            return Vec::new();
        }
        let query = format!(
            "SELECT ?actor ?name ?image WHERE {{ ?film wdt:P345 \"{imdb_id}\"; wdt:P161 ?actor. \
             ?actor wdt:P18 ?image; rdfs:label ?name. FILTER(LANG(?name) IN (\"en\", \"ar\")) }} LIMIT 300"
        );
        let url = format!("https://query.wikidata.org/sparql?format=json&query={}", encode(&query));
        let Some(response) = self.get::<serde_json::Value>(&url).await else {
            return Vec::new();
        };
        let people = wikidata_people(&response);
        self.db.save(
            &Self::people_key(imdb_id),
            &CachedPeople {
                people: people.clone(),
                fetched_at: now_secs(),
            },
        );
        people
    }

    fn arabic_key(imdb_id: &str) -> String {
        format!("ar_summary_{imdb_id}")
    }

    /// The Arabic summary found earlier for `imdb_id` (`Some(None)`: none, rechecked after a week).
    pub fn cached_arabic_summary(&self, imdb_id: &str) -> Option<Option<String>> {
        let cached: CachedText = self.db.get(&Self::arabic_key(imdb_id))?;
        if cached.text.is_none() && now_secs().saturating_sub(cached.fetched_at) > MISS_TTL_SECS {
            return None;
        }
        Some(cached.text)
    }

    /// The opening of the title's Arabic Wikipedia article (found through Wikidata), which
    /// describes the story; cached per title.
    pub async fn arabic_summary(&self, imdb_id: &str) -> Option<String> {
        if let Some(cached) = self.cached_arabic_summary(imdb_id) {
            return cached;
        }
        if !imdb_id.starts_with("tt") || !imdb_id[2..].chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let query = format!(
            "SELECT ?article WHERE {{ ?item wdt:P345 \"{imdb_id}\". \
             ?article schema:about ?item; schema:isPartOf <https://ar.wikipedia.org/>. }} LIMIT 1"
        );
        let url = format!("https://query.wikidata.org/sparql?format=json&query={}", encode(&query));
        let response: serde_json::Value = self.get(&url).await?;
        let article = response["results"]["bindings"][0]["article"]["value"].as_str().map(str::to_owned);
        let text = match article.as_deref().and_then(|a| a.strip_prefix("https://ar.wikipedia.org/wiki/")) {
            Some(title) => {
                #[derive(Deserialize)]
                struct Summary {
                    #[serde(default)]
                    extract: String,
                }
                let url = format!("https://ar.wikipedia.org/api/rest_v1/page/summary/{title}");
                // A failed request isn't cached, so it is tried again next time.
                let summary: Summary = self.get(&url).await?;
                display::present(&summary.extract).map(str::to_owned)
            }
            None => None,
        };
        self.db.save(
            &Self::arabic_key(imdb_id),
            &CachedText {
                text: text.clone(),
                fetched_at: now_secs(),
            },
        );
        text
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Option<T> {
        let response = match self.client.get(url).send().await {
            Ok(r) => r,
            Err(err) => {
                log::debug!("[META] {err}");
                return None;
            }
        };
        if !response.status().is_success() {
            return None;
        }
        let body = response.bytes().await.ok()?;
        serde_json::from_slice(&body).ok()
    }

    async fn imdb_from_tmdb(&self, kind: Kind, tmdb_id: &str) -> Option<String> {
        if !tmdb_id.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let property = match kind {
            Kind::Movie => "P4947",
            Kind::Series => "P4983",
        };
        let query = format!("SELECT ?imdb WHERE {{ ?item wdt:{property} \"{tmdb_id}\". ?item wdt:P345 ?imdb. }} LIMIT 1");
        let url = format!("https://query.wikidata.org/sparql?format=json&query={}", encode(&query));
        let response: serde_json::Value = self.get(&url).await?;
        response["results"]["bindings"][0]["imdb"]["value"]
            .as_str()
            .filter(|id| id.starts_with("tt"))
            .map(str::to_owned)
    }

    async fn cinemeta_meta(&self, kind: Kind, imdb_id: &str) -> Option<Meta> {
        #[derive(Deserialize)]
        struct Response {
            meta: Option<Meta>,
        }
        let url = format!("{CINEMETA}/meta/{}/{}.json", kind.as_str(), encode(imdb_id));
        let meta = self.get::<Response>(&url).await?.meta?;
        (!meta.name.is_empty()).then_some(meta)
    }

    async fn cinemeta_search(&self, kind: Kind, title: &str, year: Option<u16>) -> Option<MetaPreview> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            metas: Vec<MetaPreview>,
        }
        let url = format!("{CINEMETA}/catalog/{}/top/search={}.json", kind.as_str(), encode(title));
        let results = self.get::<Response>(&url).await?.metas;
        best_match(&results, title, year, |m| (m.name.clone(), m.release_info.clone())).cloned()
    }

    async fn tvmaze(&self, title: &str, year: Option<u16>) -> Option<Meta> {
        let url = format!(
            "https://api.tvmaze.com/singlesearch/shows?q={}&embed%5B%5D=episodes&embed%5B%5D=cast",
            encode(title)
        );
        let show: TvmazeShow = self.get(&url).await?;
        let premiered = show.premiered.clone().unwrap_or_default();
        if best_match(std::slice::from_ref(&show), title, year, |s| (s.name.clone(), premiered.clone())).is_none() {
            return None;
        }
        // Cinemeta has better artwork when TVmaze knows the IMDb id.
        if let Some(imdb) = show.externals.imdb.as_deref() {
            if let Some(mut meta) = self.cinemeta_meta(Kind::Series, imdb).await {
                meta.people = show.people();
                return Some(meta);
            }
        }
        Some(show.into_meta())
    }
}

/// The result whose normalized name matches `title`, with a year within one of `year` when
/// both are known. Non-Latin titles can't be compared with English names, so the top result
/// is taken when its year agrees.
fn best_match<'a, T>(results: &'a [T], title: &str, year: Option<u16>, fields: impl Fn(&T) -> (String, String)) -> Option<&'a T> {
    let wanted = normalize(title);
    let latin = title.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_ascii());
    let year_ok = |release: &str| match (year, display::year(release, "")) {
        (Some(a), Some(b)) => a.abs_diff(b) <= 1,
        _ => true,
    };
    let exact = results.iter().find(|r| {
        let (name, release) = fields(r);
        normalize(&clean_title(&name)) == wanted && year_ok(&release)
    });
    exact.or_else(|| {
        let first = results.first()?;
        let (name, release) = fields(first);
        let close = latin && {
            let name = normalize(&clean_title(&name));
            !name.is_empty() && (name.starts_with(&wanted) || wanted.starts_with(&name))
        };
        ((close || !latin) && year_ok(&release) && (year.is_some() || !latin)).then_some(first)
    })
}

/// Strips what providers add around titles: country/language prefixes ("AR - ", "|EN| ",
/// "4K-"), numbering ("044-"), years, quality and dubbing tags.
pub fn clean_title(name: &str) -> String {
    const TAGS: &[&str] = &[
        "4k", "uhd", "fhd", "hd", "sd", "hevc", "x265", "x264", "1080p", "720p", "2160p", "multi", "multisub",
        "vostfr", "vf", "dub", "dubbed", "sub", "subbed", "مدبلج", "مترجم", "netflix", "nf", "hdr", "3d",
    ];
    let mut text = name.to_string();
    // Bracketed parts: "[4K]", "(2023)", "(US)", "|AR|".
    for (open, close) in [('[', ']'), ('(', ')'), ('{', '}')] {
        while let Some(a) = text.find(open) {
            let Some(b) = text[a + 1..].find(close).map(|b| a + 1 + b) else {
                break;
            };
            text.replace_range(a..b + 1, " ");
        }
    }
    while let Some(a) = text.find('|') {
        match text[a + 1..].find('|') {
            Some(b) => text.replace_range(a..a + b + 2, " "),
            None => text.replace_range(a..a + 1, " "),
        }
    }
    // Leading "AR - ", "EN: ", "044-", "4K-".
    loop {
        let trimmed = text.trim_start();
        let Some((head, rest)) = trimmed.split_once(['-', ':', '–']) else {
            break;
        };
        let head = head.trim();
        let letters = head.chars().count();
        let is_prefix = (1..=4).contains(&letters) && head.chars().all(|c| c.is_ascii_digit())
            || (2..=3).contains(&letters) && head.chars().all(|c| c.is_ascii_uppercase())
            || TAGS.contains(&head.to_lowercase().as_str());
        if !is_prefix || rest.trim().is_empty() {
            break;
        }
        text = rest.to_string();
    }
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|w| {
            let lower = w.to_lowercase();
            let year = w.len() == 4 && display::year(w, "").is_some();
            !TAGS.contains(&lower.as_str()) && !year
        })
        .collect();
    let mut cleaned = words.join(" ");
    // Season markers: "Show S01", "Show Season 2".
    for marker in [" S0", " S1", " Season ", " season "] {
        if let Some(i) = cleaned.find(marker) {
            if i > 0 {
                cleaned.truncate(i);
            }
        }
    }
    cleaned.trim_matches(|c: char| c.is_whitespace() || "-:._".contains(c)).to_string()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeImage {
    medium: Option<String>,
    original: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeExternals {
    imdb: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeRating {
    average: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeEpisode {
    season: u32,
    number: Option<u32>,
    name: Option<String>,
    airdate: Option<String>,
    image: Option<TvmazeImage>,
    summary: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazePerson {
    name: String,
    image: Option<TvmazeImage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeCharacter {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeCast {
    person: TvmazePerson,
    character: TvmazeCharacter,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeEmbedded {
    episodes: Vec<TvmazeEpisode>,
    cast: Vec<TvmazeCast>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TvmazeShow {
    id: u64,
    name: String,
    genres: Vec<String>,
    premiered: Option<String>,
    runtime: Option<u32>,
    rating: TvmazeRating,
    image: Option<TvmazeImage>,
    summary: Option<String>,
    externals: TvmazeExternals,
    #[serde(rename = "_embedded")]
    embedded: TvmazeEmbedded,
}

impl TvmazeShow {
    fn people(&self) -> Vec<Person> {
        self.embedded
            .cast
            .iter()
            .map(|c| Person {
                name: c.person.name.clone(),
                character: c.character.name.clone(),
                photo: c.person.image.as_ref().and_then(|i| i.medium.clone()).unwrap_or_default(),
                ..Default::default()
            })
            .collect()
    }

    fn into_meta(self) -> Meta {
        let people = self.people();
        let image = self.image.unwrap_or_default();
        Meta {
            id: format!("tvmaze:{}", self.id),
            kind: "series".into(),
            name: self.name,
            poster: image.medium.clone().unwrap_or_default(),
            background: image.original.unwrap_or_default(),
            description: strip_html(self.summary.as_deref().unwrap_or_default()),
            year: self.premiered.as_deref().unwrap_or_default().chars().take(4).collect(),
            runtime: self.runtime.map(|r| format!("{r} min")).unwrap_or_default(),
            imdb_rating: self.rating.average.map(|r| format!("{r:.1}")).unwrap_or_default(),
            genres: self.genres,
            imdb_id: self.externals.imdb.unwrap_or_default(),
            videos: self
                .embedded
                .episodes
                .into_iter()
                .map(|e| Video {
                    id: String::new(),
                    name: e.name.unwrap_or_default(),
                    season: e.season,
                    episode: e.number.unwrap_or(0),
                    released: e.airdate.unwrap_or_default(),
                    thumbnail: e.image.and_then(|i| i.medium).unwrap_or_default(),
                    overview: strip_html(e.summary.as_deref().unwrap_or_default()),
                    ..Default::default()
                })
                .collect(),
            people,
            ..Default::default()
        }
    }
}

/// One person per Wikidata item, in the order they come, with the English label as the name.
fn wikidata_people(response: &serde_json::Value) -> Vec<Person> {
    let mut people: Vec<(String, Person)> = Vec::new();
    for row in response["results"]["bindings"].as_array().into_iter().flatten() {
        let (Some(actor), Some(name), Some(image)) = (
            row["actor"]["value"].as_str(),
            row["name"]["value"].as_str(),
            row["image"]["value"].as_str(),
        ) else {
            continue;
        };
        let english = row["name"]["xml:lang"].as_str() == Some("en");
        let index = match people.iter().position(|(id, _)| id == actor) {
            Some(i) => i,
            None => {
                people.push((
                    actor.to_string(),
                    Person {
                        photo: commons_thumbnail(image),
                        ..Default::default()
                    },
                ));
                people.len() - 1
            }
        };
        let person = &mut people[index].1;
        if english && !person.name.is_empty() {
            person.other_names.push(std::mem::replace(&mut person.name, name.to_string()));
        } else if english || person.name.is_empty() {
            person.name = name.to_string();
        } else {
            person.other_names.push(name.to_string());
        }
    }
    people.into_iter().map(|(_, p)| p).collect()
}

fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(clean_title("044-Friends"), "Friends");
        assert_eq!(clean_title("AR - الهيبة"), "الهيبة");
        assert_eq!(clean_title("|EN| The Office (US) [4K]"), "The Office");
        assert_eq!(clean_title("خاص بالنساء ( 2023 )"), "خاص بالنساء");
        assert_eq!(clean_title("Dune: Part Two 2024 FHD"), "Dune: Part Two");
        assert_eq!(clean_title("Breaking Bad S01"), "Breaking Bad");
        assert_eq!(clean_title("4K-Oppenheimer"), "Oppenheimer");
    }

    #[test]
    fn matching() {
        let results = vec![
            ("Dune".to_string(), "1984".to_string()),
            ("Dune".to_string(), "2021".to_string()),
        ];
        let pick = best_match(&results, "Dune", Some(2021), |r| (r.0.clone(), r.1.clone())).unwrap();
        assert_eq!(pick.1, "2021");
        assert!(best_match(&results, "Something Else", None, |r| (r.0.clone(), r.1.clone())).is_none());
        assert!(best_match(&results, "الهيبة", None, |r| (r.0.clone(), r.1.clone())).is_some());
    }

    #[test]
    fn wikidata_cast() {
        let response = serde_json::json!({"results": {"bindings": [
            {"actor": {"value": "Q38111"}, "name": {"xml:lang": "ar", "value": "ليوناردو دي كابريو"},
             "image": {"value": "http://commons.wikimedia.org/wiki/Special:FilePath/Leo.jpg"}},
            {"actor": {"value": "Q38111"}, "name": {"xml:lang": "en", "value": "Leonardo DiCaprio"},
             "image": {"value": "http://commons.wikimedia.org/wiki/Special:FilePath/Leo.jpg"}},
            {"actor": {"value": "Q8877"}, "name": {"xml:lang": "en", "value": "Tom Hardy"},
             "image": {"value": "http://commons.wikimedia.org/wiki/Special:FilePath/Tom.jpg"}}
        ]}});
        let people = wikidata_people(&response);
        assert_eq!(people.len(), 2);
        assert_eq!(people[0].name, "Leonardo DiCaprio");
        assert_eq!(people[0].other_names, vec!["ليوناردو دي كابريو".to_string()]);
        assert_eq!(people[0].photo, "https://commons.wikimedia.org/wiki/Special:FilePath/Leo.jpg?width=240");
        assert_eq!(people[1].name, "Tom Hardy");
    }

    /// Hits Wikidata and Wikipedia: `cargo test arabic_summary_live -- --ignored`.
    #[test]
    #[ignore]
    fn arabic_summary_live() {
        let dir = std::env::temp_dir().join(format!("xtream_meta_live_{}", std::process::id()));
        let metadata = Metadata::new(Database::new(&dir));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let text = runtime.block_on(metadata.arabic_summary("tt1375666")).expect("summary");
        assert!(display::is_arabic(&text), "{text}");
        let people = runtime.block_on(metadata.people("tt1375666"));
        assert!(people.iter().any(|p| p.name == "Leonardo DiCaprio" && !p.photo.is_empty()));
    }

    #[test]
    fn html() {
        assert_eq!(strip_html("<p>A <b>bold</b> show &amp; more</p>"), "A bold show & more");
    }
}
