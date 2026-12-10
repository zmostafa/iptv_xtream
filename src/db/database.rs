use crate::api::Credentials;
use crate::models::{
    AccountInfo, Category, LiveStream, Movie, MovieDetails, RecentlyWatchedMovie,
    RecentlyWatchedSerie, Series, SeriesInfo,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sled::Db;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Bump when the layout of cached content changes; cached content is then dropped and refetched.
const SCHEMA_VERSION: u32 = 3;
const CONTENT_PREFIXES: &[&str] = &[
    "live_categories",
    "movies_categories",
    "series_categories",
    "live_stream_",
    "movie_",
    "serie_",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FavoriteKind {
    Live,
    Movie,
    Series,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Favorite {
    pub kind: FavoriteKind,
    pub category_id: String,
    pub id: i64,
}

/// Keys shared by every profile; they live in the first profile's database ("home").
const GLOBAL_PREFIXES: &[&str] = &[
    "pro_license",
    "profiles",
    "active_profile",
    "theme_",
    "parental_",
    "use_external_player",
    "stremio_addons",
    "sync_",
    "auto_download",
    "up_next_",
];

/// Per-profile keys that "continue watching" sync carries between devices.
const SYNC_PREFIXES: &[&str] = &["favorite_", "watched_", "recently_watched_", "resume_"];
/// Tree recording when each synced key last changed (big-endian unix milliseconds).
const JOURNAL: &str = "sync_journal";

fn is_synced(key: &str) -> bool {
    SYNC_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One synced key: its stored bytes (`None` once deleted) and when it last changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncEntry {
    pub key: String,
    pub value: Option<Vec<u8>>,
    pub changed: u64,
}

/// Where playback stopped, for resuming (here or on another device).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    pub position: f64,
    pub duration: f64,
}

fn is_global(key: &str) -> bool {
    GLOBAL_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

/// The app's key-value store. Every clone follows [`Database::switch_to`], so the downloader,
/// metadata cache and UI all move to another profile together.
#[derive(Clone, Debug)]
pub struct Database {
    inner: Arc<Inner>,
}

/// Categories hidden by the parental lock (by category id), and whether items the panel marks
/// as adult are hidden too.
#[derive(Clone, Debug, Default)]
pub struct ContentFilter {
    pub live: HashSet<String>,
    pub movies: HashSet<String>,
    pub series: HashSet<String>,
    pub adult_items: bool,
}

impl ContentFilter {
    fn live_ok(&self, s: &LiveStream) -> bool {
        !(self.adult_items && s.is_adult == 1) && !s.category_id.as_ref().is_some_and(|c| self.live.contains(c))
    }
    fn movie_ok(&self, m: &Movie) -> bool {
        !(self.adult_items && m.is_adult == 1) && !self.movies.contains(&m.category_id)
    }
    fn series_ok(&self, s: &SeriesInfo) -> bool {
        !s.category_id.as_ref().is_some_and(|c| self.series.contains(c))
    }
}

#[derive(Debug)]
struct Inner {
    filter: RwLock<Option<Arc<ContentFilter>>>,
    home: Db,
    home_path: PathBuf,
    active: RwLock<(PathBuf, Db)>,
    /// sled allows one handle per folder per process, so handles are kept and reused.
    open: Mutex<HashMap<PathBuf, Db>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Database {
    pub fn new(path: &Path) -> Self {
        log::info!("[DB] Opening {}", path.display());
        let db = sled::open(path).expect("Failed to open database");
        let database = Database {
            inner: Arc::new(Inner {
                filter: RwLock::new(None),
                home: db.clone(),
                home_path: path.to_path_buf(),
                active: RwLock::new((path.to_path_buf(), db.clone())),
                open: Mutex::new(HashMap::from([(path.to_path_buf(), db)])),
            }),
        };
        database.migrate();
        database
    }

    fn handle(&self, path: &Path) -> Result<Db, String> {
        let mut open = self.inner.open.lock().unwrap_or_else(|e| e.into_inner());
        match open.get(path) {
            Some(db) => Ok(db.clone()),
            None => {
                log::info!("[DB] Opening {}", path.display());
                let db = sled::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
                open.insert(path.to_path_buf(), db.clone());
                Ok(db)
            }
        }
    }

    /// The provider login (url, username) saved in another profile's database.
    pub fn login_in(&self, path: &Path) -> Option<(String, String)> {
        let db = self.handle(path).ok()?;
        let read = |key: &str| -> Option<String> { serde_json::from_slice(&db.get(key).ok()??).ok() };
        Some((read("api_url")?, read("username")?))
    }

    /// Makes the database in `path` the active profile (opening it if needed).
    pub fn switch_to(&self, path: &Path) -> Result<(), String> {
        let db = self.handle(path)?;
        self.flush();
        *self.inner.active.write().unwrap_or_else(|e| e.into_inner()) = (path.to_path_buf(), db);
        self.migrate();
        Ok(())
    }

    /// Closes a profile's database so its folder can be deleted. The active one stays open.
    pub fn close(&self, path: &Path) -> bool {
        if self.active_path() == path || self.inner.home_path == path {
            return false;
        }
        self.inner.open.lock().unwrap_or_else(|e| e.into_inner()).remove(path);
        true
    }

    /// Hides locked content from every list (`None` shows everything).
    pub fn set_filter(&self, filter: Option<ContentFilter>) {
        *self.inner.filter.write().unwrap_or_else(|e| e.into_inner()) = filter.map(Arc::new);
    }

    fn filter(&self) -> Option<Arc<ContentFilter>> {
        self.inner.filter.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn visible_categories(&self, key: &str, hidden: impl Fn(&ContentFilter) -> &HashSet<String>) -> Vec<Category> {
        let mut categories: Vec<Category> = self.get_bin(key).unwrap_or_default();
        if let Some(filter) = self.filter() {
            let hidden = hidden(&filter);
            categories.retain(|c| !hidden.contains(&c.category_id));
        }
        categories
    }

    /// Every category, ignoring the parental lock: (live, movies, series).
    pub fn all_categories(&self) -> (Vec<Category>, Vec<Category>, Vec<Category>) {
        (
            self.get_bin("live_categories").unwrap_or_default(),
            self.get_bin("movies_categories").unwrap_or_default(),
            self.get_bin("series_categories").unwrap_or_default(),
        )
    }

    pub fn active_path(&self) -> PathBuf {
        self.inner.active.read().unwrap_or_else(|e| e.into_inner()).0.clone()
    }

    fn active(&self) -> Db {
        self.inner.active.read().unwrap_or_else(|e| e.into_inner()).1.clone()
    }

    /// The tree holding `key`.
    fn t(&self, key: &str) -> Db {
        if is_global(key) {
            self.inner.home.clone()
        } else {
            self.active()
        }
    }

    fn migrate(&self) {
        if self.get::<u32>("schema_version") == Some(SCHEMA_VERSION) {
            return;
        }
        log::info!("[DB] Cache schema changed, dropping cached content");
        for prefix in CONTENT_PREFIXES {
            self.remove_prefix(prefix);
        }
        self.save("schema_version", &SCHEMA_VERSION);
    }

    pub fn save<T: Serialize>(&self, key: &str, value: &T) {
        let serialized = serde_json::to_vec(value).expect("Failed to serialize value");
        if let Err(err) = self.t(key).insert(key, serialized) {
            log::error!("[DB] Failed to save {key}: {err}");
        }
        self.touch(key);
    }

    /// Records that a synced key changed now.
    fn touch(&self, key: &str) {
        if is_synced(key) {
            if let Ok(journal) = self.active().open_tree(JOURNAL) {
                let _ = journal.insert(key, &now_ms().to_be_bytes());
            }
        }
    }

    /// Every synced key with its value and change time. Keys written before the journal existed
    /// count as changed at time 1, so any real change elsewhere wins over them.
    pub fn sync_snapshot(&self) -> Vec<SyncEntry> {
        let active = self.active();
        let journal = active.open_tree(JOURNAL).ok();
        let changed = |key: &[u8]| {
            journal
                .as_ref()
                .and_then(|j| j.get(key).ok().flatten())
                .and_then(|v| <[u8; 8]>::try_from(v.as_ref()).ok())
                .map_or(1, u64::from_be_bytes)
        };
        let mut entries: HashMap<String, SyncEntry> = HashMap::new();
        for prefix in SYNC_PREFIXES {
            for (key, value) in active.scan_prefix(prefix).flatten() {
                if let Ok(name) = String::from_utf8(key.to_vec()) {
                    let entry = SyncEntry {
                        changed: changed(&key),
                        key: name.clone(),
                        value: Some(value.to_vec()),
                    };
                    entries.insert(name, entry);
                }
            }
        }
        if let Some(journal) = &journal {
            for (key, at) in journal.iter().flatten() {
                let Ok(name) = String::from_utf8(key.to_vec()) else { continue };
                if !entries.contains_key(&name) {
                    let changed = <[u8; 8]>::try_from(at.as_ref()).map_or(1, u64::from_be_bytes);
                    entries.insert(name.clone(), SyncEntry { key: name, value: None, changed });
                }
            }
        }
        let mut entries: Vec<SyncEntry> = entries.into_values().collect();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        entries
    }

    /// Applies entries that changed on another device, keeping their change times.
    pub fn apply_sync(&self, entries: &[SyncEntry]) {
        let active = self.active();
        let journal = active.open_tree(JOURNAL).ok();
        for entry in entries.iter().filter(|e| is_synced(&e.key)) {
            let result = match &entry.value {
                Some(value) => active.insert(entry.key.as_bytes(), value.as_slice()).map(|_| ()),
                None => active.remove(entry.key.as_bytes()).map(|_| ()),
            };
            if let Err(err) = result {
                log::error!("[DB] Failed to apply synced {}: {err}", entry.key);
            }
            if let Some(journal) = &journal {
                let _ = journal.insert(entry.key.as_bytes(), &entry.changed.to_be_bytes());
            }
        }
        self.flush();
    }

    // Resume positions ------------------------------------------------------------------

    /// Saves where `id` stopped; near the start or the end there's nothing to resume.
    pub fn save_resume(&self, id: u32, position: f64, duration: f64) {
        let key = format!("resume_{id}");
        if !(duration > 0.0 && position.is_finite()) {
            return;
        }
        if position < 30.0 || position > duration - 60.0 || position > duration * 0.95 {
            if self.get::<Resume>(&key).is_some() {
                self.remove(&key);
                self.persist();
            }
            return;
        }
        self.save(&key, &Resume { position, duration });
        self.persist();
    }

    pub fn resume(&self, id: u32) -> Option<Resume> {
        self.get(&format!("resume_{id}"))
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.t(key)
            .get(key)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_slice(&v).ok())
    }

    /// Writes the active profile to disk now. For the user's own changes (favourites, watched
    /// marks, resume points): iOS can kill the app at any moment without a shutdown.
    fn persist(&self) {
        if let Err(err) = self.active().flush() {
            log::error!("[DB] Flush failed: {err}");
        }
    }

    fn put_bin<T: Serialize>(&self, key: &str, value: &T) {
        let serialized = bincode::serialize(value).expect("Failed to serialize value");
        if let Err(err) = self.t(key).insert(key, serialized) {
            log::error!("[DB] Failed to save {key}: {err}");
        }
        self.touch(key);
    }

    fn get_bin<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.t(key)
            .get(key)
            .ok()
            .flatten()
            .and_then(|v| bincode::deserialize(&v).ok())
    }

    fn scan_bin<T: DeserializeOwned>(&self, prefix: &str) -> Vec<T> {
        self.t(prefix)
            .scan_prefix(prefix)
            .values()
            .filter_map(|v| v.ok().and_then(|v| bincode::deserialize(&v).ok()))
            .collect()
    }

    /// Keys under `prefix`, without reading the values.
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.t(prefix)
            .scan_prefix(prefix)
            .keys()
            .flatten()
            .filter_map(|k| String::from_utf8(k.to_vec()).ok())
            .collect()
    }

    fn remove_prefix(&self, prefix: &str) {
        let tree = self.t(prefix);
        let mut batch = sled::Batch::default();
        let mut removed = Vec::new();
        for key in tree.scan_prefix(prefix).keys().flatten() {
            removed.push(key.clone());
            batch.remove(key);
        }
        if let Err(err) = tree.apply_batch(batch) {
            log::error!("[DB] Failed to clear {prefix}: {err}");
        }
        for key in removed {
            if let Ok(key) = std::str::from_utf8(&key) {
                self.touch(key);
            }
        }
    }

    /// Replaces every entry under `prefix` in one batch, so refreshed content drops items the
    /// provider removed.
    fn replace_prefix<T: Serialize>(&self, prefix: &str, items: impl Iterator<Item = (String, T)>) {
        let tree = self.t(prefix);
        let mut batch = sled::Batch::default();
        for key in tree.scan_prefix(prefix).keys().flatten() {
            batch.remove(key);
        }
        for (key, item) in items {
            match bincode::serialize(&item) {
                Ok(bytes) => batch.insert(key.as_bytes(), bytes),
                Err(err) => log::warn!("[DB] Skipping {key}: {err}"),
            }
        }
        if let Err(err) = tree.apply_batch(batch) {
            log::error!("[DB] Failed to save {prefix}: {err}");
        }
    }

    pub fn remove(&self, key: &str) {
        if let Err(err) = self.t(key).remove(key) {
            log::error!("[DB] Failed to remove {key}: {err}");
        }
        self.touch(key);
    }

    /// Raw entries whose key starts with one of `prefixes` (for backups).
    pub fn export_entries(&self, prefixes: &[&str]) -> Vec<(String, Vec<u8>)> {
        prefixes
            .iter()
            .flat_map(|prefix| self.t(prefix).scan_prefix(prefix).flatten())
            .filter_map(|(key, value)| Some((String::from_utf8(key.to_vec()).ok()?, value.to_vec())))
            .collect()
    }

    /// Writes raw entries back in one batch (restoring a backup).
    pub fn import_entries(&self, entries: &[(String, Vec<u8>)]) {
        let (mut home, mut active) = (sled::Batch::default(), sled::Batch::default());
        for (key, value) in entries {
            let batch = if is_global(key) { &mut home } else { &mut active };
            batch.insert(key.as_bytes(), value.as_slice());
        }
        for (tree, batch) in [(self.inner.home.clone(), home), (self.active(), active)] {
            if let Err(err) = tree.apply_batch(batch) {
                log::error!("[DB] Failed to restore entries: {err}");
            }
        }
        for (key, _) in entries {
            self.touch(key);
        }
        self.flush();
    }

    pub fn flush(&self) {
        for tree in [self.inner.home.clone(), self.active()] {
            if let Err(err) = tree.flush() {
                log::error!("[DB] Flush failed: {err}");
            }
        }
    }

    // Credentials -----------------------------------------------------------------------

    /// The password lives in the OS keychain when there is one; a password still in the database
    /// (older versions, restored backups, no keychain) is moved there on first read.
    pub fn credentials(&self) -> Credentials {
        let url: String = self.get("api_url").unwrap_or_default();
        let username: String = self.get("username").unwrap_or_default();
        let account = crate::secrets::account(&url, &username);
        let password = match self.get::<String>("password").filter(|p| !p.is_empty()) {
            Some(password) => {
                if crate::secrets::set(&account, &password) {
                    self.remove("password");
                    self.flush();
                }
                password
            }
            None => crate::secrets::get(&account).unwrap_or_default(),
        };
        Credentials { url, username, password }
    }

    pub fn save_credentials(&self, creds: &Credentials) {
        self.save("api_url", &creds.url);
        self.save("username", &creds.username);
        if crate::secrets::set(&crate::secrets::account(&creds.url, &creds.username), &creds.password) {
            self.remove("password");
        } else {
            self.save("password", &creds.password);
        }
        self.flush();
    }

    pub fn account_info(&self) -> Option<AccountInfo> {
        self.get("account_info")
    }

    pub fn save_account_info(&self, info: &AccountInfo) {
        self.save("account_info", info);
    }

    pub fn last_refresh(&self) -> Option<u64> {
        self.get("last_refresh")
    }

    pub fn mark_refreshed(&self) {
        self.save("last_refresh", &now_secs());
    }

    // Categories ------------------------------------------------------------------------

    pub fn save_live_categories(&self, categories: &[Category]) {
        self.put_bin("live_categories", &categories);
    }

    pub fn get_live_categories(&self) -> Vec<Category> {
        self.visible_categories("live_categories", |f| &f.live)
    }

    pub fn save_movies_categories(&self, categories: &[Category]) {
        self.put_bin("movies_categories", &categories);
    }

    pub fn get_movies_categories(&self) -> Vec<Category> {
        self.visible_categories("movies_categories", |f| &f.movies)
    }

    pub fn save_series_categories(&self, categories: &[Category]) {
        self.put_bin("series_categories", &categories);
    }

    pub fn get_series_categories(&self) -> Vec<Category> {
        self.visible_categories("series_categories", |f| &f.series)
    }

    // Streams ---------------------------------------------------------------------------

    pub fn replace_live_streams(&self, streams: Vec<LiveStream>) {
        self.replace_prefix(
            "live_stream_",
            streams.into_iter().map(|s| {
                let category = s.category_id.clone().unwrap_or_default();
                (format!("live_stream_{}_{}", category, s.stream_id), s)
            }),
        );
    }

    pub fn get_live_streams(&self, category_id: &str) -> Vec<LiveStream> {
        let mut streams: Vec<LiveStream> = self.scan_bin(&format!("live_stream_{category_id}_"));
        if let Some(filter) = self.filter() {
            streams.retain(|s| filter.live_ok(s));
        }
        streams.sort_by_key(|s| s.num);
        streams
    }

    pub fn get_live_stream(&self, category_id: &str, stream_id: u32) -> Option<LiveStream> {
        let stream: LiveStream = self.get_bin(&format!("live_stream_{category_id}_{stream_id}"))?;
        self.filter().is_none_or(|f| f.live_ok(&stream)).then_some(stream)
    }

    pub fn replace_movies(&self, movies: Vec<Movie>) {
        self.replace_prefix(
            "movie_",
            movies
                .into_iter()
                .map(|m| (format!("movie_{}_{}", m.category_id, m.stream_id), m)),
        );
    }

    /// Movies of a category, newest first.
    pub fn get_movies_streams(&self, category_id: &str) -> Vec<Movie> {
        let mut movies: Vec<Movie> = self.scan_bin(&format!("movie_{category_id}_"));
        if let Some(filter) = self.filter() {
            movies.retain(|m| filter.movie_ok(m));
        }
        movies.sort_by(|a, b| b.added.cmp(&a.added));
        movies
    }

    pub fn get_all_movies(&self) -> Vec<Movie> {
        let mut movies: Vec<Movie> = self.scan_bin("movie_");
        if let Some(filter) = self.filter() {
            movies.retain(|m| filter.movie_ok(m));
        }
        movies
    }

    pub fn get_individual_movie(&self, category_id: &str, stream_id: u32) -> Option<Movie> {
        let movie: Movie = self.get_bin(&format!("movie_{category_id}_{stream_id}"))?;
        self.filter().is_none_or(|f| f.movie_ok(&movie)).then_some(movie)
    }

    pub fn replace_series(&self, series: Vec<SeriesInfo>) {
        self.replace_prefix(
            "serie_",
            series.into_iter().map(|s| {
                let category = s.category_id.clone().unwrap_or_default();
                (format!("serie_{}_{}", category, s.series_id), s)
            }),
        );
    }

    /// Series of a category, most recently updated first.
    pub fn get_series_list(&self, category_id: &str) -> Vec<SeriesInfo> {
        let mut series: Vec<SeriesInfo> = self.scan_bin(&format!("serie_{category_id}_"));
        if let Some(filter) = self.filter() {
            series.retain(|s| filter.series_ok(s));
        }
        series.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
        series
    }

    pub fn get_all_series(&self) -> Vec<SeriesInfo> {
        let mut series: Vec<SeriesInfo> = self.scan_bin("serie_");
        if let Some(filter) = self.filter() {
            series.retain(|s| filter.series_ok(s));
        }
        series
    }

    pub fn get_serie_info_for_serie(&self, category_id: &str, serie_id: i64) -> Option<SeriesInfo> {
        let series: SeriesInfo = self.get_bin(&format!("serie_{category_id}_{serie_id}"))?;
        self.filter().is_none_or(|f| f.series_ok(&series)).then_some(series)
    }

    // Details (cached `get_series_info` / `get_vod_info`) --------------------------------

    pub fn save_series_details(&self, series_id: i64, series: &Series) {
        self.put_bin(&format!("series_details_{series_id}"), series);
    }

    pub fn get_series_details(&self, series_id: i64) -> Option<Series> {
        self.get_bin(&format!("series_details_{series_id}"))
    }

    pub fn save_movie_details(&self, stream_id: u32, details: &MovieDetails) {
        self.put_bin(&format!("vod_details_{stream_id}"), details);
    }

    pub fn get_movie_details(&self, stream_id: u32) -> Option<MovieDetails> {
        self.get_bin(&format!("vod_details_{stream_id}"))
    }

    // Downloads and watched marks -------------------------------------------------------

    pub fn save_download(&self, stream_id: u32, file_path: &str) {
        self.save(&format!("download_{stream_id}"), &file_path);
    }

    /// Path of a finished download, if the file is still on disk. Paths saved before the
    /// data folder moved are looked up by file name in the current downloads folder.
    pub fn get_download_path(&self, stream_id: u32) -> Option<String> {
        let saved = self.get::<String>(&format!("download_{stream_id}"))?;
        let path = std::path::Path::new(&saved);
        if path.exists() {
            return Some(saved);
        }
        let moved = crate::paths::downloads_dir().join(path.file_name()?);
        moved.exists().then(|| moved.to_string_lossy().into_owned())
    }

    /// Finished downloads still on disk: (id, path).
    pub fn downloads(&self) -> Vec<(u32, String)> {
        self.active()
            .scan_prefix("download_")
            .keys()
            .flatten()
            .filter_map(|key| {
                let id = std::str::from_utf8(&key).ok()?.strip_prefix("download_")?.parse().ok()?;
                Some((id, self.get_download_path(id)?))
            })
            .collect()
    }

    // Stremio addons --------------------------------------------------------------------

    pub fn addons(&self) -> Vec<crate::stremio::Addon> {
        self.get("stremio_addons").unwrap_or_default()
    }

    pub fn save_addons(&self, addons: &[crate::stremio::Addon]) {
        self.save("stremio_addons", &addons);
    }

    pub fn remove_download(&self, stream_id: u32) {
        if let Some(path) = self.get::<String>(&format!("download_{stream_id}")) {
            if let Err(err) = std::fs::remove_file(&path) {
                log::warn!("[DB] Could not delete {path}: {err}");
            }
        }
        let _ = self.active().remove(format!("download_{stream_id}"));
    }

    pub fn save_watched(&self, stream_id: u32) {
        let key = format!("watched_{stream_id}");
        if self.get::<bool>(&key) != Some(true) {
            self.save(&key, &true);
            self.persist();
        }
    }

    pub fn is_watched(&self, stream_id: u32) -> bool {
        self.get::<bool>(&format!("watched_{stream_id}")).unwrap_or(false)
    }

    // Recently watched ------------------------------------------------------------------

    pub fn save_recently_watched_movie(&self, category_id: &str, stream_id: u32) {
        self.put_bin(
            &format!("recently_watched_movie_{category_id}_{stream_id}"),
            &RecentlyWatchedMovie {
                category_id: category_id.to_string(),
                stream_id,
                watched_at: now_secs(),
            },
        );
        self.persist();
    }

    /// Most recent first. Entries written before timestamps existed sort last.
    pub fn get_recently_watched_movies(&self) -> Vec<Movie> {
        #[derive(Deserialize)]
        struct Legacy {
            category_id: String,
            stream_id: u32,
        }
        let mut entries: Vec<RecentlyWatchedMovie> = self
            .active()
            .scan_prefix("recently_watched_movie_")
            .values()
            .flatten()
            .filter_map(|v| {
                bincode::deserialize::<RecentlyWatchedMovie>(&v).ok().or_else(|| {
                    bincode::deserialize::<Legacy>(&v)
                        .ok()
                        .map(|l| RecentlyWatchedMovie {
                            category_id: l.category_id,
                            stream_id: l.stream_id,
                            watched_at: 0,
                        })
                })
            })
            .collect();
        entries.sort_by(|a, b| b.watched_at.cmp(&a.watched_at));
        entries
            .iter()
            .filter_map(|e| self.get_individual_movie(&e.category_id, e.stream_id))
            .collect()
    }

    pub fn save_recently_watched_serie(&self, category_id: &str, id: i64) {
        self.put_bin(
            &format!("recently_watched_serie_{category_id}_{id}"),
            &RecentlyWatchedSerie {
                category_id: category_id.to_string(),
                id,
                watched_at: now_secs(),
            },
        );
        self.persist();
    }

    pub fn get_recently_watched_series(&self) -> Vec<SeriesInfo> {
        #[derive(Deserialize)]
        struct Legacy {
            category_id: String,
            id: i64,
        }
        let mut entries: Vec<RecentlyWatchedSerie> = self
            .active()
            .scan_prefix("recently_watched_serie_")
            .values()
            .flatten()
            .filter_map(|v| {
                bincode::deserialize::<RecentlyWatchedSerie>(&v).ok().or_else(|| {
                    bincode::deserialize::<Legacy>(&v)
                        .ok()
                        .map(|l| RecentlyWatchedSerie {
                            category_id: l.category_id,
                            id: l.id,
                            watched_at: 0,
                        })
                })
            })
            .collect();
        entries.sort_by(|a, b| b.watched_at.cmp(&a.watched_at));
        entries
            .iter()
            .filter_map(|e| self.get_serie_info_for_serie(&e.category_id, e.id))
            .collect()
    }

    pub fn remove_recently_watched_movie(&self, category_id: &str, stream_id: u32) {
        self.remove(&format!("recently_watched_movie_{category_id}_{stream_id}"));
        self.remove(&format!("resume_{stream_id}"));
        self.persist();
    }

    pub fn remove_recently_watched_serie(&self, category_id: &str, id: i64) {
        self.remove(&format!("recently_watched_serie_{category_id}_{id}"));
        self.persist();
    }

    pub fn clear_recently_watched(&self) {
        self.remove_prefix("recently_watched_");
    }

    // Favorites -------------------------------------------------------------------------

    fn favorite_key(kind: FavoriteKind, id: i64) -> String {
        format!("favorite_{kind:?}_{id}")
    }

    pub fn is_favorite(&self, kind: FavoriteKind, id: i64) -> bool {
        self.active()
            .contains_key(Self::favorite_key(kind, id))
            .unwrap_or(false)
    }

    /// Returns the new state.
    pub fn toggle_favorite(&self, kind: FavoriteKind, category_id: &str, id: i64) -> bool {
        let key = Self::favorite_key(kind, id);
        let tree = self.active();
        let favorite = if tree.contains_key(&key).unwrap_or(false) {
            let _ = tree.remove(&key);
            self.touch(&key);
            false
        } else {
            self.put_bin(
                &key,
                &Favorite {
                    kind,
                    category_id: category_id.to_string(),
                    id,
                },
            );
            true
        };
        self.persist();
        favorite
    }

    pub fn favorites(&self, kind: FavoriteKind) -> Vec<Favorite> {
        self.scan_bin(&format!("favorite_{kind:?}_"))
    }

    pub fn favorite_movies(&self) -> Vec<Movie> {
        self.favorites(FavoriteKind::Movie)
            .iter()
            .filter_map(|f| self.get_individual_movie(&f.category_id, f.id as u32))
            .collect()
    }

    pub fn favorite_series(&self) -> Vec<SeriesInfo> {
        self.favorites(FavoriteKind::Series)
            .iter()
            .filter_map(|f| self.get_serie_info_for_serie(&f.category_id, f.id))
            .collect()
    }

    pub fn favorite_live_streams(&self) -> Vec<LiveStream> {
        self.favorites(FavoriteKind::Live)
            .iter()
            .filter_map(|f| self.get_live_stream(&f.category_id, f.id as u32))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_from_continue_watching() {
        let dir = std::env::temp_dir().join(format!("xtream-db-cw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Database::new(&dir);
        db.save_recently_watched_movie("10", 42);
        db.save_resume(42, 300.0, 3600.0);
        db.save_recently_watched_serie("20", 99);
        assert!(db.resume(42).is_some());
        assert!(db.active().contains_key("recently_watched_movie_10_42").unwrap());
        assert!(db.active().contains_key("recently_watched_serie_20_99").unwrap());

        db.remove_recently_watched_movie("10", 42);
        assert!(db.resume(42).is_none());
        assert!(!db.active().contains_key("recently_watched_movie_10_42").unwrap());

        db.remove_recently_watched_serie("20", 99);
        assert!(!db.active().contains_key("recently_watched_serie_20_99").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn passwords_live_in_the_keychain() {
        let dir = std::env::temp_dir().join(format!("xtream-db-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Database::new(&dir);
        let creds = Credentials {
            url: "http://keychain-test.example".into(),
            username: "unit".into(),
            password: "s3cret".into(),
        };
        db.save_credentials(&creds);
        assert_eq!(db.get::<String>("password"), None);
        assert_eq!(db.credentials(), creds);

        // A password left in the database by an older version moves to the keychain.
        db.save("password", &"older".to_string());
        assert_eq!(db.credentials().password, "older");
        assert_eq!(db.get::<String>("password"), None);
        assert_eq!(db.credentials().password, "older");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
