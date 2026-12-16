use super::browse::BrowseState;
use super::cards::*;
use super::details::{DetailsState, SourceEntry};
use super::discover::DiscoverCache;
use super::downloads_page::DownloadEntry;
use super::player::{Player, Started};
use super::runtime;
use super::search::SearchState;
#[cfg(not(target_os = "ios"))]
use super::images::{self, ImageSize};
use super::{AppWindow, Page, Store};
use crate::api::{ApiError, Credentials, Xtream};
use crate::db::{Database, ImageCache};
use crate::downloads::Downloads;
use crate::metadata::Metadata;
use crate::models::{AccountInfo, Episode, LiveStream, Movie, SeriesInfo};
use crate::player::{PlayItem, PlayRequest};
use crate::stremio::{Addon, MetaPreview, Stremio};
use crate::{paths, stremio};
use slint::{ComponentHandle, ModelRc};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone)]
pub enum Target {
    Movie(Movie),
    Series(SeriesInfo),
    Stremio(MetaPreview),
}

#[derive(Clone)]
pub enum Route {
    Page(Page),
    Details(Target),
    Guide(LiveStream),
    Player,
}

pub struct App {
    pub ui: slint::Weak<AppWindow>,
    pub db: Database,
    pub api: RefCell<Xtream>,
    pub metadata: Metadata,
    pub stremio: Stremio,
    pub addons: RefCell<Vec<Addon>>,
    pub downloads: Downloads,
    pub player: Player,
    pub route: RefCell<Route>,
    pub history: RefCell<Vec<Route>>,
    pub browse: RefCell<BrowseState>,
    pub grid: Rc<GridModel>,
    pub details: RefCell<Option<DetailsState>>,
    pub guide: RefCell<Option<super::guide::GuideState>>,
    /// The backdrop and logo of the title on the details page, for the player's loading screen.
    pub details_artwork: RefCell<crate::player::Artwork>,
    pub sources: RefCell<Vec<SourceEntry>>,
    pub search: RefCell<SearchState>,
    pub discover: RefCell<DiscoverCache>,
    pub stremio_previews: RefCell<HashMap<String, MetaPreview>>,
    pub download_rows: RefCell<Vec<DownloadEntry>>,
    /// Bumped after every content update so cached views rebuild.
    pub content_version: Cell<u64>,
    /// Details fetched from the panel this session (each item at most once).
    pub fetched: RefCell<HashSet<String>>,
    pub use_external: Cell<bool>,
    pub pro: RefCell<crate::pro::Entitlements>,
    pub refreshing: Cell<bool>,
    pub parental: super::parental::ParentalState,
    pub sync: super::sync::SyncState,
    toast_timer: slint::Timer,
    status_timer: slint::Timer,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Runs `f` with the app (UI thread only; no-op before startup or after shutdown).
pub fn with_app(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app {
        f(&app);
    }
}

pub fn cinemeta_fallback() -> Addon {
    let catalog = |kind: &str, id: &str, name: &str| stremio::Catalog {
        kind: kind.into(),
        id: id.into(),
        name: name.into(),
        extra: vec![stremio::CatalogExtra {
            name: "search".into(),
            is_required: false,
        }],
    };
    Addon {
        manifest_url: stremio::CINEMETA.into(),
        manifest: stremio::Manifest {
            id: "com.linvo.cinemeta".into(),
            name: "Cinemeta".into(),
            description: "The official addon for movie and series catalogs".into(),
            types: vec!["movie".into(), "series".into()],
            catalogs: vec![
                catalog("movie", "top", "Popular"),
                catalog("series", "top", "Popular"),
                catalog("movie", "imdbRating", "Featured"),
                catalog("series", "imdbRating", "Featured"),
            ],
            resources: vec![
                stremio::Resource::Name("catalog".into()),
                stremio::Resource::Name("meta".into()),
            ],
            id_prefixes: Some(vec!["tt".into()]),
            ..Default::default()
        },
    }
}

impl App {
    pub fn new(ui: &AppWindow) -> Rc<App> {
        let db = Database::new(&paths::database_dir());
        crate::profiles::open_saved(&db);
        crate::db::remove_legacy_image_cache(paths::legacy_image_cache_dir());
        super::images::init(ImageCache::new(&paths::image_cache_dir()), crate::api::http_client());
        let api = Xtream::new(db.credentials());
        super::images::set_panel(api.clone());

        let downloads = Downloads::new(crate::api::download_client(), db.clone(), &paths::downloads_dir(), || {
            let _ = slint::invoke_from_event_loop(|| with_app(|app| app.downloads_changed()));
        });

        let mut addons = db.addons();
        if !addons.iter().any(|a| a.manifest.id == "com.linvo.cinemeta") {
            addons.insert(0, cinemeta_fallback());
        }

        let app = Rc::new(App {
            ui: ui.as_weak(),
            metadata: Metadata::new(db.clone()),
            stremio: Stremio::new(),
            addons: RefCell::new(addons),
            player: Player::new(ui, &paths::player_dir()),
            use_external: Cell::new(db.get("use_external_player").unwrap_or(false)),
            pro: RefCell::new(crate::pro::Entitlements::load(&db, super::pro::now_secs())),
            api: RefCell::new(api),
            downloads,
            route: RefCell::new(Route::Page(Page::Login)),
            history: RefCell::new(Vec::new()),
            browse: RefCell::new(BrowseState::default()),
            grid: GridModel::new(),
            details: RefCell::new(None),
            guide: RefCell::new(None),
            details_artwork: Default::default(),
            sources: RefCell::new(Vec::new()),
            search: RefCell::new(SearchState::default()),
            discover: RefCell::new(DiscoverCache::default()),
            stremio_previews: RefCell::new(HashMap::new()),
            download_rows: RefCell::new(Vec::new()),
            content_version: Cell::new(1),
            fetched: RefCell::new(HashSet::new()),
            refreshing: Cell::new(false),
            parental: Default::default(),
            sync: Default::default(),
            toast_timer: slint::Timer::default(),
            status_timer: slint::Timer::default(),
            db,
        });
        APP.with(|a| *a.borrow_mut() = Some(app.clone()));
        app
    }

    pub fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("the main window is gone")
    }

    pub fn start(self: &Rc<Self>) {
        crate::player::set_up_next_seconds(self.db.get(crate::player::UP_NEXT_KEY).unwrap_or(crate::player::UP_NEXT_DEFAULT));
        self.apply_parental_filter();
        let ui = self.ui();
        let store = ui.global::<Store>();
        let creds = self.db.credentials();
        store.set_login_url(creds.url.clone().into());
        store.set_login_user(creds.username.clone().into());
        store.set_login_pass(creds.password.clone().into());
        store.set_embedded_available(self.player.has_embedded());
        // iOS and Android play through their own VLC player, so the external mpv switch has no meaning there.
        store.set_external_player_supported(cfg!(not(any(target_os = "ios", target_os = "android"))));
        store.set_android_ui(cfg!(any(target_os = "android", target_os = "ios")));
        ui.global::<super::Theme>().set_aio(cfg!(any(target_os = "android", target_os = "ios")));
        store.set_clipboard_supported(cfg!(target_os = "ios"));
        store.set_external_player(self.use_external.get() || !self.player.has_embedded());
        store.set_data_dir(paths::data_dir().display().to_string().into());
        store.set_has_saved_content(self.has_content());
        store.set_grid_rows(ModelRc::from(self.grid.clone() as Rc<dyn slint::Model<Data = super::CardRow>>));
        self.refresh_addon_rows();
        self.refresh_downloads();
        self.refresh_profiles();
        self.apply_appearance();

        // Saved credentials: straight in (cached content works offline), account checked quietly.
        if !creds.url.is_empty() && !creds.username.is_empty() {
            self.show_route(Route::Page(Page::Discover));
            self.login(creds, true);
        } else {
            self.show_route(Route::Page(Page::Login));
        }
        self.refresh_cinemeta();

        let weak = Rc::downgrade(self);
        self.status_timer.start(slint::TimerMode::Repeated, Duration::from_millis(250), move || {
            if let Some(app) = weak.upgrade() {
                if matches!(*app.route.borrow(), Route::Player) {
                    app.player.poll(&app.ui(), &app.db);
                } else {
                    app.maybe_rotate_discover_hero();
                    // On Android TV, async plugin/shelf refreshes can destroy the currently focused
                    // card, leaving WindowInner.focus_item as None (which drops all D-pad events).
                    // Automatically restore focus to a live focusable widget.
                    #[cfg(target_os = "android")]
                    if !matches!(*app.route.borrow(), Route::Page(Page::Login)) {
                        super::spatial_focus::ensure_focus(app.ui().window());
                    }
                }
            }
        });

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--play" {
                if let Some(target) = args.next() {
                    self.play(PlayRequest::single(target.clone(), target, None, false));
                }
            }
        }
        #[cfg(debug_assertions)]
        super::debug::start(self);
    }

    pub fn shutdown(&self) {
        self.player.shutdown();
        self.db.flush();
        APP.with(|a| a.borrow_mut().take());
    }

    pub fn has_content(&self) -> bool {
        !self.db.get_movies_categories().is_empty()
            || !self.db.get_series_categories().is_empty()
            || !self.db.get_live_categories().is_empty()
    }

    /// Re-reads the saved addons, e.g. after restoring a backup.
    pub fn reload_addons(&self) {
        let mut addons = self.db.addons();
        if !addons.iter().any(|a| a.manifest.id == "com.linvo.cinemeta") {
            addons.insert(0, cinemeta_fallback());
        }
        self.addons.replace(addons);
    }

    // Messages --------------------------------------------------------------------------

    pub fn toast(&self, text: impl Into<String>, error: bool) {
        let text = text.into();
        if error {
            log::warn!("{text}");
        }
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_toast_text(text.into());
        store.set_toast_error(error);
        let weak = self.ui.clone();
        self.toast_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(if error { 7 } else { 4 }),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<Store>().set_toast_text("".into());
                }
            },
        );
    }

    pub fn set_busy(&self, text: Option<&str>) {
        self.ui().global::<Store>().set_busy_text(text.unwrap_or_default().into());
    }

    // Navigation ------------------------------------------------------------------------

    pub fn navigate(self: &Rc<Self>, page: Page) {
        let root = !matches!(page, Page::Details | Page::Guide | Page::Player);
        if root {
            // Sidebar sections start a fresh history from Discover.
            let mut history = self.history.borrow_mut();
            history.clear();
            if page != Page::Discover && page != Page::Login {
                history.push(Route::Page(Page::Discover));
            }
        }
        self.leave_player();
        self.show_route(Route::Page(page));
    }

    pub fn push(self: &Rc<Self>, route: Route) {
        let current = self.route.borrow().clone();
        if !matches!(current, Route::Page(Page::Login) | Route::Player) {
            self.history.borrow_mut().push(current);
        }
        self.show_route(route);
    }

    pub fn back(self: &Rc<Self>) {
        if self.ui().global::<Store>().get_sources_visible() {
            self.close_sources();
            return;
        }
        self.leave_player();
        let previous = self.history.borrow_mut().pop();
        self.show_route(previous.unwrap_or(Route::Page(Page::Discover)));
    }

    fn leave_player(self: &Rc<Self>) {
        if matches!(*self.route.borrow(), Route::Player) {
            self.player.save_position(&self.db);
            self.player.stop();
            self.db.flush();
            self.sync_soon();
            let ui = self.ui();
            if ui.window().is_fullscreen() {
                ui.window().set_fullscreen(false);
                ui.global::<Store>().set_fullscreen(false);
            }
        }
    }

    pub fn show_route(self: &Rc<Self>, route: Route) {
        *self.route.borrow_mut() = route.clone();
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_can_go_back(!self.history.borrow().is_empty());
        store.set_sources_visible(false);
        let page = match &route {
            Route::Page(page) => *page,
            Route::Details(_) => Page::Details,
            Route::Guide(_) => Page::Guide,
            Route::Player => Page::Player,
        };
        store.set_page(page);
        match route {
            Route::Page(Page::Discover) => self.show_discover(),
            Route::Page(Page::Live) => self.show_browse(super::browse::Section::Live),
            Route::Page(Page::Movies) => self.show_browse(super::browse::Section::Movies),
            Route::Page(Page::Series) => self.show_browse(super::browse::Section::Series),
            Route::Page(Page::Search) => self.show_search(),
            Route::Page(Page::Library) => self.show_library(),
            Route::Page(Page::Downloads) => self.refresh_downloads(),
            Route::Page(Page::Stremio) => self.show_stremio(),
            Route::Page(Page::Settings) => self.show_settings(),
            Route::Details(target) => self.show_details(target),
            Route::Guide(stream) => self.show_guide(stream),
            _ => {}
        }
        #[cfg(target_os = "android")]
        if matches!(page, Page::Details | Page::Guide | Page::Settings | Page::Discover) {
            let ui = self.ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = ui.upgrade() {
                    super::spatial_focus::move_focus(ui.window(), 0, 0);
                }
            });
        }
    }

    pub fn open_card(self: &Rc<Self>, card: &super::Card) {
        let key = card.key.as_str();
        let (category, id) = key.rsplit_once(':').unwrap_or(("", key));
        match card.kind {
            KIND_LIVE => {
                if let Some(stream) = self.db.get_live_stream(category, id.parse().unwrap_or(0)) {
                    if self.pro.borrow().allows(crate::pro::Feature::TvGuide) {
                        self.open_guide(&stream);
                    } else {
                        self.play_live(&stream);
                    }
                }
            }
            KIND_MOVIE => match self.db.get_individual_movie(category, id.parse().unwrap_or(0)) {
                Some(movie) => self.push(Route::Details(Target::Movie(movie))),
                None => self.toast("This movie is no longer in your provider's list.", true),
            },
            KIND_SERIES => match self.db.get_serie_info_for_serie(category, id.parse().unwrap_or(0)) {
                Some(series) => self.push(Route::Details(Target::Series(series))),
                None => self.toast("This series is no longer in your provider's list.", true),
            },
            _ => {
                let preview = self.stremio_previews.borrow().get(key).cloned();
                if let Some(preview) = preview {
                    self.push(Route::Details(Target::Stremio(preview)));
                }
            }
        }
    }

    // Account and content ---------------------------------------------------------------

    /// Fills the Stremio addon field from the system clipboard (iOS only; touch screens have no Cmd+V).
    pub fn paste_addon_url(&self) {
        if let Some(text) = system_clipboard_text() {
            self.ui().global::<Store>().set_addon_url(text.trim().into());
        }
    }

    pub fn login_from_form(self: &Rc<Self>) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let creds = Credentials {
            url: store.get_login_url().trim().to_string(),
            username: store.get_login_user().trim().to_string(),
            password: store.get_login_pass().to_string(),
        };
        if creds.url.is_empty() || creds.username.is_empty() {
            store.set_login_error("Enter the server URL, username and password.".into());
            return;
        }
        store.set_login_error("".into());
        self.login(creds, false);
    }

    pub fn login(self: &Rc<Self>, creds: Credentials, silent: bool) {
        let api = if self.api.borrow().credentials() == &creds {
            self.api.borrow().clone()
        } else {
            Xtream::new(creds.clone())
        };
        if !silent {
            self.ui().global::<Store>().set_login_busy(true);
        }
        let app = self.clone();
        let task_api = api.clone();
        let profile = crate::profiles::active(&self.db);
        runtime::spawn(async move { task_api.authenticate().await }, move |result: Result<AccountInfo, ApiError>| {
            if crate::profiles::active(&app.db) != profile {
                return;
            }
            let ui = app.ui();
            let store = ui.global::<Store>();
            store.set_login_busy(false);
            match result {
                Ok(account) => {
                    app.db.save_credentials(&creds);
                    app.name_profile_after(&creds);
                    app.db.save_account_info(&account);
                    super::images::set_panel(api.clone());
                    *app.api.borrow_mut() = api;
                    app.sync_now(false);
                    app.auto_download_check(false);
                    if matches!(*app.route.borrow(), Route::Page(Page::Login)) {
                        app.navigate(Page::Discover);
                    }
                    if !app.has_content() {
                        app.refresh_content();
                    } else if app.content_is_stale() {
                        app.refresh_content_quietly();
                    }
                }
                Err(err) if silent => {
                    let text = match err {
                        ApiError::RateLimited => err.to_string(),
                        ApiError::AuthenticationFailed => {
                            "Your provider rejected the saved login. Check it in Settings.".to_string()
                        }
                        other => format!("Offline: {other}"),
                    };
                    app.toast(text, true);
                }
                Err(err) => store.set_login_error(err.to_string().into()),
            }
        });
    }

    pub fn logout(self: &Rc<Self>) {
        self.player.stop();
        self.history.borrow_mut().clear();
        self.ui().global::<Store>().set_has_saved_content(self.has_content());
        self.show_route(Route::Page(Page::Login));
    }

    /// Downloads the channel, movie and series lists, showing progress and the result.
    pub fn refresh_content(self: &Rc<Self>) {
        self.start_refresh(true);
    }

    /// Downloads the lists without a progress indicator or toasts; a failure is only logged.
    pub fn refresh_content_quietly(self: &Rc<Self>) {
        self.start_refresh(false);
    }

    /// True when the lists were never downloaded or are more than a day old.
    pub fn content_is_stale(&self) -> bool {
        const DAY_SECS: u64 = 24 * 3600;
        match self.db.last_refresh() {
            Some(at) => super::pro::now_secs().saturating_sub(at) > DAY_SECS,
            None => true,
        }
    }

    fn start_refresh(self: &Rc<Self>, announce: bool) {
        if self.refreshing.replace(true) {
            return;
        }
        if announce {
            self.set_busy(Some("Updating content…"));
        }
        let api = self.api.borrow().clone();
        let db = self.db.clone();
        let app = self.clone();
        runtime::spawn(
            async move { crate::sync::refresh_content(&api, &db).await },
            move |result| {
                app.refreshing.set(false);
                if announce {
                    app.set_busy(None);
                }
                match result {
                    Ok(summary) => {
                        app.content_changed();
                        if announce {
                            app.toast(
                                format!(
                                    "Updated: {} channels, {} movies, {} series",
                                    summary.live, summary.movies, summary.series
                                ),
                                false,
                            );
                        }
                    }
                    Err(err) if announce => app.toast(format!("Update failed: {err}"), true),
                    Err(err) => log::warn!("[SYNC] Quiet content update failed: {err}"),
                }
            },
        );
    }

    /// Favourites, history or resume points changed behind the UI's back (a sync).
    pub fn library_changed(self: &Rc<Self>) {
        *self.discover.borrow_mut() = DiscoverCache::default();
        let route = self.route.borrow().clone();
        if matches!(route, Route::Page(_)) {
            self.show_route(route);
        }
    }

    pub fn content_changed(self: &Rc<Self>) {
        self.apply_parental_filter();
        self.content_version.set(self.content_version.get() + 1);
        *self.search.borrow_mut() = SearchState::default();
        *self.discover.borrow_mut() = DiscoverCache::default();
        self.browse.borrow_mut().reset();
        self.ui().global::<Store>().set_has_saved_content(self.has_content());
        let route = self.route.borrow().clone();
        if matches!(route, Route::Page(_)) {
            self.show_route(route);
        }
    }

    /// Replaces the built-in Cinemeta manifest with the live one (new catalogs appear).
    fn refresh_cinemeta(self: &Rc<Self>) {
        let stremio = self.stremio.clone();
        let app = self.clone();
        runtime::spawn(async move { stremio.install(stremio::CINEMETA).await }, move |result| {
            if let Ok(addon) = result {
                let mut addons = app.addons.borrow_mut();
                if let Some(existing) = addons.iter_mut().find(|a| a.manifest.id == addon.manifest.id) {
                    *existing = addon;
                }
                let saved = addons.clone();
                drop(addons);
                app.db.save_addons(&saved);
            }
        });
    }

    // Playback --------------------------------------------------------------------------

    pub fn play(self: &Rc<Self>, mut request: PlayRequest) {
        if matches!(*self.route.borrow(), Route::Details(_)) {
            let details_art = self.details_artwork.borrow();
            if request.artwork.backdrop.is_empty() {
                request.artwork.backdrop = details_art.backdrop.clone();
            }
            if request.artwork.poster.is_empty() {
                request.artwork.poster = details_art.poster.clone();
            }
            if request.artwork.logo.is_empty() {
                request.artwork.logo = details_art.logo.clone();
            }
        }
        if !request.live {
            for item in &mut request.items {
                if let Some(resume) = item.watch_id.and_then(|id| self.db.resume(id)) {
                    item.resume = resume.position;
                }
            }
        }
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_player_title(request.title.clone().into());
        store.set_player_loaded(false);
        store.set_player_episode(request.episode_label(request.start as i64).into());
        store.set_player_backdrop(Default::default());
        store.set_player_poster(Default::default());
        store.set_player_logo(Default::default());
        #[cfg(not(target_os = "ios"))]
        {
            let weak = self.ui.clone();
            let backdrop_url = if !request.artwork.backdrop.is_empty() {
                request.artwork.backdrop.as_str()
            } else {
                request.artwork.poster.as_str()
            };
            if !backdrop_url.is_empty() {
                let weak = weak.clone();
                let size = if cfg!(target_os = "android") {
                    ImageSize::Backdrop
                } else {
                    ImageSize::Blur
                };
                images::with(backdrop_url, size, move |image| {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Store>().set_player_backdrop(image);
                    }
                });
            }
            if !request.artwork.poster.is_empty() {
                let weak = weak.clone();
                let size = if request.live { ImageSize::Logo } else { ImageSize::Poster };
                images::with(&request.artwork.poster, size, move |image| {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Store>().set_player_poster(image);
                    }
                });
            }
            if !request.artwork.logo.is_empty() {
                images::with(&request.artwork.logo, ImageSize::Title, move |image| {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Store>().set_player_logo(image);
                    }
                });
            }
        }
        store.set_player_subtitle("".into());
        store.set_player_live(request.live);
        store.set_player_position(0.0);
        store.set_player_duration(0.0);
        store.set_player_position_text("".into());
        store.set_player_duration_text("".into());
        store.set_player_has_next(request.items.len() > 1 && !request.multiview);
        if !request.multiview {
            store.set_player_multiview_names(Default::default());
        }
        store.set_player_has_previous(false);
        if let Some(id) = request.current_item(request.start as i64).and_then(|i| i.watch_id) {
            self.db.save_watched(id);
        }
        let title = request.title.clone();
        match self.player.play(&ui, request, self.use_external.get()) {
            Ok(Started::Embedded) => {
                if !matches!(*self.route.borrow(), Route::Player) {
                    self.push(Route::Player);
                }
            }
            Ok(Started::External) => self.toast(format!("Playing \"{title}\" in mpv"), false),
            #[cfg(target_os = "ios")]
            Ok(Started::Native) => {
                let _ = title;
            }
            Err(err) => self.toast(err, true),
        }
    }

    /// Plays a channel with the rest of its category queued, so next/previous zap channels.
    pub fn play_live(self: &Rc<Self>, stream: &LiveStream) {
        let api = self.api.borrow().clone();
        let category = stream.category_id.clone().unwrap_or_default();
        let channels = self.db.get_live_streams(&category);
        let start = channels.iter().position(|c| c.stream_id == stream.stream_id);
        let request = match start {
            Some(start) => PlayRequest {
                title: stream.name.clone(),
                items: channels
                    .iter()
                    .map(|c| PlayItem {
                        url: api.live_url(c),
                        title: c.name.clone(),
                        watch_id: None,
                        resume: 0.0,
                        thumbnail: String::new(),
                        headers: Vec::new(),
                    })
                    .collect(),
                start,
                live: true,
                multiview: false,
                artwork: Default::default(),
            },
            None => PlayRequest::single(&stream.name, api.live_url(stream), None, true),
        };
        let mut request = request;
        let logo = stream.logo().map(str::to_owned).unwrap_or_default();
        request.artwork.logo = logo.clone();
        request.artwork.poster = logo;
        self.play(request);
    }

    pub fn play_movie(self: &Rc<Self>, movie: &Movie) {
        self.db.save_recently_watched_movie(&movie.category_id, movie.stream_id);
        let url = self
            .db
            .get_download_path(movie.stream_id)
            .unwrap_or_else(|| self.api.borrow().movie_url(movie));
        let mut request = PlayRequest::single(&movie.name, url, Some(movie.stream_id), false);
        request.artwork.poster = movie.poster().map(str::to_owned).unwrap_or_default();
        self.play(request);
    }

    /// Plays a season from `start`, so next/previous move between episodes.
    pub fn play_episodes(
        self: &Rc<Self>,
        series: &SeriesInfo,
        episodes: &[Episode],
        thumbs: &[Option<String>],
        start: usize,
    ) {
        self.db
            .save_recently_watched_serie(series.category_id.as_deref().unwrap_or_default(), series.series_id);
        let api = self.api.borrow().clone();
        let items = episodes
            .iter()
            .enumerate()
            .map(|(i, episode)| PlayItem {
                url: self
                    .db
                    .get_download_path(episode.numeric_id())
                    .unwrap_or_else(|| api.episode_url(&episode.id, &episode.container_extension)),
                title: episode_title(&series.name, episode),
                watch_id: Some(episode.numeric_id()),
                resume: 0.0,
                thumbnail: thumbs
                    .get(i)
                    .and_then(|t| t.clone())
                    .or_else(|| episode.info.thumbnail().map(str::to_owned))
                    .unwrap_or_default(),
                headers: Vec::new(),
            })
            .collect();
        self.play(PlayRequest {
            title: series.name.clone(),
            items,
            start,
            live: false,
            multiview: false,
            artwork: crate::player::Artwork {
                poster: series.poster().map(str::to_owned).unwrap_or_default(),
                ..Default::default()
            },
        });
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    /// Position reports from the iOS player (on episode start, every few seconds, and on close).
    pub fn player_progress(self: &Rc<Self>, index: usize, position: f64, duration: f64, closed: bool) {
        if let Some(request) = self.player.current_request().filter(|r| !r.live) {
            if let Some(id) = request.items.get(index).and_then(|i| i.watch_id) {
                if duration > 0.0 {
                    self.db.save_resume(id, position, duration);
                }
                self.db.save_watched(id);
            }
        }
        if closed {
            self.db.flush();
            if matches!(*self.route.borrow(), Route::Details(_)) {
                self.render_header();
                self.render_episodes();
            }
            self.sync_soon();
        }
    }

    pub fn toggle_fullscreen(&self) {
        let ui = self.ui();
        let fullscreen = !ui.window().is_fullscreen();
        ui.window().set_fullscreen(fullscreen);
        ui.global::<Store>().set_fullscreen(fullscreen);
    }

    pub fn set_external_player(&self, external: bool) {
        self.use_external.set(external);
        self.db.save("use_external_player", &external);
        self.ui().global::<Store>().set_external_player(external);
    }
}

pub fn episode_title(series_name: &str, episode: &Episode) -> String {
    let title = episode.title.trim();
    let code = format!("S{:02}E{:02}", episode.season, episode.episode_num);
    if title.is_empty() {
        format!("{} {code}", series_name.trim())
    } else if title.contains(&code) {
        title.to_string()
    } else {
        format!("{code} · {title}")
    }
}

/// Opens a link or folder with the platform's default handler.
pub fn open_external(target: &str) {
    // Never hand magnet/torrent/P2P/loopback URLs to the OS or another installed app.
    if target.contains("://") || target.to_ascii_lowercase().starts_with("magnet:") {
        if !crate::player::is_safe_http_url(target) {
            log::warn!("[SECURITY] Blocked external URL: non-HTTP(S) or P2P target");
            return;
        }
    }
    #[cfg(target_os = "ios")]
    {
        // Folders can't be opened on iOS; links go to Safari or the app that handles them.
        crate::player::native::open_url(target);
    }
    #[cfg(target_os = "android")]
    {
        // Android has no file manager hook here: only links open (in the browser or the app that handles them).
        if target.starts_with("http://") || target.starts_with("https://") {
            crate::player::native::open_url(target);
        } else {
            log::warn!("Folders can't be opened on Android: {target}");
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("open").arg(target).spawn();
        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("cmd").args(["/C", "start", "", target]).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let result = std::process::Command::new("xdg-open").arg(target).spawn();
        if let Err(err) = result {
            log::warn!("Could not open {target}: {err}");
        }
    }
}

/// Text from the system clipboard. Only iOS can read it here; the desktop fields paste with Cmd+V.
pub(super) fn system_clipboard_text() -> Option<String> {
    #[cfg(target_os = "ios")]
    {
        crate::ios::clipboard_text()
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
    }
}
