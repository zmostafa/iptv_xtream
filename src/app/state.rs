use super::video::VideoPlayer;
use super::views;
use crate::api::{Credentials, Xtream};
use crate::db::Database;
use crate::downloads::Downloads;
use crate::models::{AccountInfo, Category, Episode, LiveStream, Movie, MovieDetails, Series, SeriesInfo};
use crate::player::{PlayItem, PlayRequest};
use crate::search::SearchIndex;
use crate::sync::{refresh_content, RefreshSummary};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const CACHE_DIR: &str = "iptv_cache";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Live,
    Movies,
    Series,
}

#[derive(Clone)]
pub enum AppView {
    Login,
    Home,
    Categories(Section),
    LiveStreams {
        category: Category,
        streams: Arc<Vec<LiveStream>>,
    },
    Movies {
        category: Category,
        movies: Arc<Vec<Movie>>,
    },
    MovieDetails(Movie),
    SeriesList {
        category: Category,
        series: Arc<Vec<SeriesInfo>>,
    },
    SeriesDetails(SeriesInfo),
    Search,
    Favorites(Arc<Library>),
    Recent(Arc<Library>),
    Settings,
    Player,
}

#[derive(Default)]
pub struct Library {
    pub live: Vec<LiveStream>,
    pub movies: Vec<Movie>,
    pub series: Vec<SeriesInfo>,
}

pub struct SearchIndexes {
    pub movies: SearchIndex<Movie>,
    pub series: SearchIndex<SeriesInfo>,
    pub live: SearchIndex<LiveStream>,
}

pub enum AppEvent {
    SearchIndexed(SearchIndexes),
    LoggedIn {
        creds: Credentials,
        result: Result<AccountInfo, String>,
        silent: bool,
    },
    Refreshed(Result<RefreshSummary, String>),
    SeriesLoaded(i64, Result<Series, String>),
    MovieLoaded(u32, Result<MovieDetails, String>),
}

pub struct Message {
    pub text: String,
    pub error: bool,
    pub until: Instant,
}

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub last_query: String,
    pub results: Library,
    pub indexes: Option<SearchIndexes>,
    pub indexing: bool,
}

/// Indices of the current view's items matching `filter`, recomputed only when it changes.
#[derive(Default)]
pub struct FilterCache {
    pub filter: Option<String>,
    pub indices: Arc<Vec<usize>>,
}

pub struct IPTVApp {
    pub ctx: egui::Context,
    pub db: Database,
    pub api: Xtream,
    pub login_form: Credentials,
    pub account: Option<AccountInfo>,
    pub view: AppView,
    pub history: Vec<AppView>,
    pub filter: String,
    pub filter_cache: FilterCache,
    pub tab: usize,
    pub search: SearchState,
    pub categories: HashMap<Section, Arc<Vec<Category>>>,
    pub downloads: Downloads,
    pub video: VideoPlayer,
    pub busy: Option<String>,
    pub message: Option<Message>,
    pub series_details: HashMap<i64, Series>,
    pub movie_details: HashMap<u32, MovieDetails>,
    pub fetched: HashSet<String>,
    pub selected_season: HashMap<i64, String>,
    pub use_external_player: bool,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
}

impl IPTVApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let cache_dir = PathBuf::from(CACHE_DIR);
        let _ = std::fs::create_dir_all(&cache_dir);
        let db = Database::new(CACHE_DIR);

        let creds = db.credentials();
        let api = Xtream::new(creds.clone());
        let repaint_ctx = ctx.clone();
        let downloads = Downloads::new(
            api.client().clone(),
            db.clone(),
            &cache_dir.join("downloads"),
            move || repaint_ctx.request_repaint(),
        );
        let (tx, rx) = channel();

        let mut app = IPTVApp {
            video: VideoPlayer::new(cc, &cache_dir),
            ctx,
            account: db.account_info(),
            use_external_player: db.get("use_external_player").unwrap_or(false),
            api,
            login_form: creds.clone(),
            view: AppView::Login,
            history: Vec::new(),
            filter: String::new(),
            filter_cache: FilterCache::default(),
            tab: 0,
            search: SearchState::default(),
            categories: HashMap::new(),
            downloads,
            busy: None,
            message: None,
            series_details: HashMap::new(),
            movie_details: HashMap::new(),
            fetched: HashSet::new(),
            selected_season: HashMap::new(),
            db,
            tx,
            rx,
        };
        app.reload_categories();

        // With saved credentials go straight in (cached content and downloads work offline)
        // and validate the account in the background.
        if !creds.url.is_empty() && !creds.username.is_empty() {
            app.view = AppView::Home;
            app.login(creds, true);
        }

        // `xtream --play <file or URL>` opens the player directly.
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--play" {
                if let Some(target) = args.next() {
                    app.view = AppView::Home;
                    app.play(PlayRequest::single(target.clone(), target, None, false));
                }
            }
        }
        #[cfg(debug_assertions)]
        app.debug_start();
        app
    }

    /// Debug builds only: `XTREAM_LOGIN="url|user|pass"` signs in, and `XTREAM_OPEN` opens a
    /// view (`login`, `settings`, `favorites`, `recent`, `search:<query>`,
    /// `categories:<live|movies|series>`, `live:<cat>`, `movies:<cat>`, `series:<cat>`,
    /// `movie:<cat>:<id>`, `seriesinfo:<cat>:<id>`) so views can be checked with screenshots.
    #[cfg(debug_assertions)]
    fn debug_start(&mut self) {
        if let Ok(login) = std::env::var("XTREAM_LOGIN") {
            let parts: Vec<&str> = login.splitn(3, '|').collect();
            if let [url, username, password] = parts[..] {
                let creds = Credentials {
                    url: url.into(),
                    username: username.into(),
                    password: password.into(),
                };
                self.login_form = creds.clone();
                self.login(creds, false);
            }
        }
        let Ok(open) = std::env::var("XTREAM_OPEN") else {
            return;
        };
        let parts: Vec<&str> = open.splitn(3, ':').collect();
        let section = |s: &str| match s {
            "live" => Section::Live,
            "series" => Section::Series,
            _ => Section::Movies,
        };
        let category = |section: Section, id: &str| {
            self.categories
                .get(&section)
                .and_then(|c| c.iter().find(|c| c.category_id == id).cloned())
        };
        match parts[..] {
            ["login"] => self.view = AppView::Login,
            ["settings"] => self.open_root(AppView::Settings),
            ["favorites"] => self.open_root(AppView::Favorites(Arc::new(self.favorites()))),
            ["recent"] => self.open_root(AppView::Recent(Arc::new(self.recent()))),
            ["search", query] => {
                self.open_root(AppView::Search);
                self.search.query = query.into();
            }
            ["categories", s] => self.open_root(AppView::Categories(section(s))),
            [s @ ("live" | "movies" | "series"), id] => {
                if let Some(c) = category(section(s), id) {
                    self.open_root(AppView::Categories(section(s)));
                    self.open_category(section(s), c);
                }
            }
            ["movie", cat, id] => {
                if let Some(movie) = self.db.get_individual_movie(cat, id.parse().unwrap_or(0)) {
                    self.open_root(AppView::MovieDetails(movie));
                }
            }
            ["seriesinfo", cat, id] => {
                if let Some(series) = self.db.get_serie_info_for_serie(cat, id.parse().unwrap_or(0)) {
                    self.open_root(AppView::SeriesDetails(series));
                }
            }
            _ => log::warn!("Unknown XTREAM_OPEN value {open}"),
        }
    }

    // Navigation ------------------------------------------------------------------------

    fn reset_view_state(&mut self) {
        self.filter.clear();
        self.filter_cache = FilterCache::default();
        self.tab = 0;
    }

    pub fn navigate(&mut self, view: AppView) {
        let previous = std::mem::replace(&mut self.view, view);
        if !matches!(previous, AppView::Login | AppView::Player) {
            self.history.push(previous);
        }
        self.reset_view_state();
    }

    /// Top-level sections reset the history to Home.
    pub fn open_root(&mut self, view: AppView) {
        self.stop_playback();
        self.history = if matches!(view, AppView::Home) {
            Vec::new()
        } else {
            vec![AppView::Home]
        };
        self.view = view;
        self.reset_view_state();
        if matches!(self.view, AppView::Search) {
            self.build_search_index();
        }
    }

    pub fn back(&mut self) {
        if matches!(self.view, AppView::Player) {
            self.stop_playback();
        }
        self.view = self.history.pop().unwrap_or(AppView::Home);
        self.reset_view_state();
        // Lists may have changed while away (e.g. a favorite was removed).
        match self.view {
            AppView::Favorites(_) => self.view = AppView::Favorites(Arc::new(self.favorites())),
            AppView::Recent(_) => self.view = AppView::Recent(Arc::new(self.recent())),
            _ => {}
        }
    }

    /// Indices of `items` whose name matches the filter box.
    pub fn filtered<T>(&mut self, items: &[T], name: impl Fn(&T) -> &str) -> Arc<Vec<usize>> {
        if self.filter_cache.filter.as_deref() != Some(self.filter.as_str()) {
            let query = crate::search::normalize(self.filter.trim());
            let indices = items
                .iter()
                .enumerate()
                .filter(|(_, item)| query.is_empty() || crate::search::normalize(name(item)).contains(&query))
                .map(|(i, _)| i)
                .collect();
            self.filter_cache = FilterCache {
                filter: Some(self.filter.clone()),
                indices: Arc::new(indices),
            };
        }
        self.filter_cache.indices.clone()
    }

    pub fn favorites(&self) -> Library {
        Library {
            live: self.db.favorite_live_streams(),
            movies: self.db.favorite_movies(),
            series: self.db.favorite_series(),
        }
    }

    pub fn recent(&self) -> Library {
        Library {
            live: Vec::new(),
            movies: self.db.get_recently_watched_movies(),
            series: self.db.get_recently_watched_series(),
        }
    }

    pub fn build_search_index(&mut self) {
        if self.search.indexes.is_some() || self.search.indexing {
            return;
        }
        self.search.indexing = true;
        let db = self.db.clone();
        let live_categories = self.categories.get(&Section::Live).cloned().unwrap_or_default();
        self.spawn(async move {
            let indexes = tokio::task::spawn_blocking(move || SearchIndexes {
                movies: SearchIndex::new(db.get_all_movies(), |m| &m.name),
                series: SearchIndex::new(db.get_all_series(), |s| &s.name),
                live: SearchIndex::new(
                    live_categories
                        .iter()
                        .flat_map(|c| db.get_live_streams(&c.category_id))
                        .collect(),
                    |l| &l.name,
                ),
            })
            .await
            .expect("search index task panicked");
            AppEvent::SearchIndexed(indexes)
        });
    }

    pub fn run_search(&mut self) {
        let query = self.search.query.trim().to_owned();
        if query == self.search.last_query {
            return;
        }
        let Some(indexes) = &self.search.indexes else {
            return;
        };
        const LIMIT: usize = 300;
        self.search.results = if query.chars().count() < 2 {
            Library::default()
        } else {
            Library {
                live: indexes.live.search(&query, LIMIT),
                movies: indexes.movies.search(&query, LIMIT),
                series: indexes.series.search(&query, LIMIT),
            }
        };
        self.search.last_query = query;
    }

    pub fn show_message(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        if error {
            log::error!("{text}");
        }
        self.message = Some(Message {
            text,
            error,
            until: Instant::now() + Duration::from_secs(if error { 8 } else { 4 }),
        });
    }

    // Data ------------------------------------------------------------------------------

    pub fn reload_categories(&mut self) {
        self.categories
            .insert(Section::Live, Arc::new(self.db.get_live_categories()));
        self.categories
            .insert(Section::Movies, Arc::new(self.db.get_movies_categories()));
        self.categories
            .insert(Section::Series, Arc::new(self.db.get_series_categories()));
        self.search = SearchState::default();
    }

    pub fn has_content(&self) -> bool {
        self.categories.values().any(|c| !c.is_empty())
    }

    pub fn open_category(&mut self, section: Section, category: Category) {
        let view = match section {
            Section::Live => AppView::LiveStreams {
                streams: Arc::new(self.db.get_live_streams(&category.category_id)),
                category,
            },
            Section::Movies => AppView::Movies {
                movies: Arc::new(self.db.get_movies_streams(&category.category_id)),
                category,
            },
            Section::Series => AppView::SeriesList {
                series: Arc::new(self.db.get_series_list(&category.category_id)),
                category,
            },
        };
        self.navigate(view);
    }

    fn spawn(&self, task: impl std::future::Future<Output = AppEvent> + Send + 'static) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move {
            let _ = tx.send(task.await);
            ctx.request_repaint();
        });
    }

    pub fn login(&mut self, creds: Credentials, silent: bool) {
        if !silent {
            self.busy = Some("Signing in…".into());
        }
        let api = if self.api.credentials() == &creds {
            self.api.clone()
        } else {
            Xtream::new(creds.clone())
        };
        self.spawn(async move {
            let result = api.authenticate().await.map_err(|e| e.to_string());
            AppEvent::LoggedIn { creds, result, silent }
        });
    }

    pub fn logout(&mut self) {
        self.stop_playback();
        self.history.clear();
        self.view = AppView::Login;
    }

    pub fn refresh_content(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Updating content… large playlists can take a minute".into());
        let api = self.api.clone();
        let db = self.db.clone();
        self.spawn(async move {
            AppEvent::Refreshed(refresh_content(&api, &db).await.map_err(|e| e.to_string()))
        });
    }

    /// Cached series info shows immediately; a fresh copy is fetched once per session so new
    /// episodes appear.
    pub fn ensure_series_details(&mut self, series_id: i64) {
        if !self.series_details.contains_key(&series_id) {
            if let Some(cached) = self.db.get_series_details(series_id) {
                self.series_details.insert(series_id, cached);
            }
        }
        if self.fetched.insert(format!("series_{series_id}")) {
            let api = self.api.clone();
            self.spawn(async move {
                AppEvent::SeriesLoaded(series_id, api.series_info(series_id).await.map_err(|e| e.to_string()))
            });
        }
    }

    pub fn ensure_movie_details(&mut self, stream_id: u32) {
        if !self.movie_details.contains_key(&stream_id) {
            if let Some(cached) = self.db.get_movie_details(stream_id) {
                self.movie_details.insert(stream_id, cached);
                return;
            }
        }
        if self.fetched.insert(format!("movie_{stream_id}")) {
            let api = self.api.clone();
            self.spawn(async move {
                AppEvent::MovieLoaded(stream_id, api.vod_info(stream_id).await.map_err(|e| e.to_string()))
            });
        }
    }

    fn handle_events(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                AppEvent::SearchIndexed(indexes) => {
                    self.search.indexing = false;
                    self.search.indexes = Some(indexes);
                    self.search.last_query = String::from("\0");
                    self.run_search();
                }
                AppEvent::LoggedIn { creds, result, silent } => {
                    if !silent {
                        self.busy = None;
                    }
                    match result {
                        Ok(account) => {
                            self.db.save_credentials(&creds);
                            self.db.save_account_info(&account);
                            self.account = Some(account);
                            if self.api.credentials() != &creds {
                                self.api = Xtream::new(creds);
                            }
                            if matches!(self.view, AppView::Login) {
                                self.view = AppView::Home;
                            }
                            if !self.has_content() {
                                self.refresh_content();
                            }
                        }
                        Err(err) if silent => {
                            self.show_message(format!("Could not reach the server: {err}"), true)
                        }
                        Err(err) => self.show_message(err, true),
                    }
                }
                AppEvent::Refreshed(result) => {
                    self.busy = None;
                    match result {
                        Ok(summary) => {
                            self.reload_categories();
                            self.show_message(
                                format!(
                                    "Updated: {} channels, {} movies, {} series",
                                    summary.live, summary.movies, summary.series
                                ),
                                false,
                            );
                        }
                        Err(err) => self.show_message(format!("Update failed: {err}"), true),
                    }
                }
                AppEvent::SeriesLoaded(id, result) => match result {
                    Ok(series) => {
                        self.db.save_series_details(id, &series);
                        self.series_details.insert(id, series);
                    }
                    Err(err) => self.show_message(format!("Could not load episodes: {err}"), true),
                },
                AppEvent::MovieLoaded(id, result) => match result {
                    Ok(details) => {
                        self.db.save_movie_details(id, &details);
                        self.movie_details.insert(id, details);
                    }
                    Err(err) => log::warn!("Could not load movie info for {id}: {err}"),
                },
            }
        }
    }

    // Playback --------------------------------------------------------------------------

    pub fn play(&mut self, request: PlayRequest) {
        if let Some(id) = request.current_item(request.start as i64).and_then(|i| i.watch_id) {
            self.db.save_watched(id);
        }
        let request_title = request.title.clone();
        match self.video.play(request, self.use_external_player) {
            Ok(true) => self.navigate(AppView::Player),
            Ok(false) => self.show_message(format!("Playing \"{}\" in mpv", request_title), false),
            Err(err) => self.show_message(err, true),
        }
    }

    pub fn play_live(&mut self, stream: &LiveStream) {
        let url = self.api.live_url(stream);
        self.play(PlayRequest::single(&stream.name, url, None, true));
    }

    pub fn play_movie(&mut self, movie: &Movie) {
        self.db
            .save_recently_watched_movie(&movie.category_id, movie.stream_id);
        let url = self
            .db
            .get_download_path(movie.stream_id)
            .unwrap_or_else(|| self.api.movie_url(movie));
        self.play(PlayRequest::single(&movie.name, url, Some(movie.stream_id), false));
    }

    /// Plays a season as a playlist starting at `start`, so next/previous work in the player.
    pub fn play_episodes(&mut self, series: &SeriesInfo, episodes: &[Episode], start: usize) {
        self.db.save_recently_watched_serie(
            series.category_id.as_deref().unwrap_or_default(),
            series.series_id,
        );
        let items = episodes
            .iter()
            .map(|episode| PlayItem {
                url: self
                    .db
                    .get_download_path(episode.numeric_id())
                    .unwrap_or_else(|| self.api.episode_url(&episode.id, &episode.container_extension)),
                title: episode_title(&series.name, episode),
                watch_id: Some(episode.numeric_id()),
            })
            .collect();
        self.play(PlayRequest {
            title: series.name.clone(),
            items,
            start,
            live: false,
        });
    }

    pub fn download_movie(&mut self, movie: &Movie) {
        let url = self.api.movie_url(movie);
        self.downloads
            .start(movie.stream_id, url, &movie.name, &movie.container_extension);
    }

    pub fn download_episode(&mut self, series: &SeriesInfo, episode: &Episode) {
        let url = self.api.episode_url(&episode.id, &episode.container_extension);
        self.downloads.start(
            episode.numeric_id(),
            url,
            &episode_title(&series.name, episode),
            &episode.container_extension,
        );
    }

    pub fn stop_playback(&mut self) {
        self.video.stop();
    }
}

/// `XTREAM_SCREENSHOT=out.png [XTREAM_SCREENSHOT_AFTER=secs]`: saves one frame and quits.
/// Used to check rendering (RTL text, embedded video) without a screen recorder.
fn debug_screenshot(ctx: &egui::Context) {
    let Ok(path) = std::env::var("XTREAM_SCREENSHOT") else {
        return;
    };
    let after: f64 = std::env::var("XTREAM_SCREENSHOT_AFTER")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(5.0);
    static REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ctx.input(|i| i.time) >= after && !REQUESTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let ctx2 = ctx.clone();
        ctx.request_screenshot(move |image| {
            let [w, h] = image.resolution();
            let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
            match image::RgbaImage::from_raw(w as u32, h as u32, bytes).map(|img| img.save(&path)) {
                Some(Ok(())) => log::info!("Saved screenshot to {path}"),
                other => log::error!("Screenshot failed: {other:?}"),
            }
            ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx2.request_repaint();
        });
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
}

pub fn episode_title(series_name: &str, episode: &Episode) -> String {
    if episode.title.trim().is_empty() {
        format!("{series_name} S{:02}E{:02}", episode.season, episode.episode_num)
    } else {
        episode.title.trim().to_owned()
    }
}

impl eframe::App for IPTVApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let _ = frame;
        self.handle_events();
        if self.message.as_ref().is_some_and(|m| Instant::now() > m.until) {
            self.message = None;
        }
        views::show(self, ui);
        debug_screenshot(ui.ctx());
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.video.shutdown(gl);
        self.db.flush();
    }
}
