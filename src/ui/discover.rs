//! Discover (home), My list and the Stremio catalog page: rows of cards ("shelves").

use super::app::App;
use super::cards::{CardItem, CardsModel};
use super::images::{self, ImageSize};
use super::runtime;
use super::{Shelf, Store};
use crate::models::{Movie, SeriesInfo};
use crate::stremio::{Addon, Catalog, MetaPreview};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

const SHELF_SIZE: usize = 24;

#[derive(Clone)]
pub struct ShelfData {
    pub title: String,
    pub landscape: bool,
    pub removable: bool,
    pub items: Vec<CardItem>,
}

#[derive(Default)]
pub struct DiscoverCache {
    version: u64,
    loading: bool,
    hero: Option<SeriesInfo>,
    stremio_heroes: Vec<MetaPreview>,
    hero_index: usize,
    hero_rotated_at: Option<std::time::Instant>,
    shelves: Vec<ShelfData>,
    stremio: Option<Vec<ShelfData>>,
    stremio_loading: bool,
    stremio_page: Option<Vec<ShelfData>>,
    stremio_page_loading: bool,
}

const HERO_ROTATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(45);

pub fn shelves_model(shelves: &[ShelfData]) -> ModelRc<Shelf> {
    let rows: Vec<Shelf> = shelves
        .iter()
        .filter(|s| !s.items.is_empty())
        .map(|s| Shelf {
            title: s.title.clone().into(),
            landscape: s.landscape,
            removable: s.removable,
            cards: CardsModel::rc(s.items.clone()),
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

struct Computed {
    hero: Option<SeriesInfo>,
    shelves: Vec<ShelfData>,
}

fn compute(db: &crate::db::Database) -> Computed {
    let mut movies: Vec<Movie> = db.get_all_movies().into_iter().filter(|m| m.is_adult == 0).collect();
    let mut series: Vec<SeriesInfo> = db.get_all_series();

    movies.sort_by(|a, b| b.added.cmp(&a.added));
    let recent_movies: Vec<CardItem> = movies
        .iter()
        .filter(|m| m.poster().is_some())
        .take(SHELF_SIZE)
        .map(|m| CardItem::movie(m, Some(db)))
        .collect();

    let this_year = 1970 + (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        / 31_556_952) as u16;
    let mut top: Vec<&Movie> = movies
        .iter()
        .filter(|m| m.poster().is_some() && m.rating().is_some_and(|r| r >= 7.0))
        .filter(|m| m.year().is_some_and(|y| y + 3 >= this_year))
        .collect();
    top.sort_by(|a, b| b.rating().unwrap_or(0.0).total_cmp(&a.rating().unwrap_or(0.0)));
    let top_movies: Vec<CardItem> = top.iter().take(SHELF_SIZE).map(|m| CardItem::movie(m, Some(db))).collect();

    series.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
    let recent_series: Vec<CardItem> = series
        .iter()
        .filter(|s| s.poster().is_some())
        .take(SHELF_SIZE)
        .map(CardItem::series)
        .collect();

    // A different spotlight each day among recently updated series with artwork.
    let candidates: Vec<&SeriesInfo> = series
        .iter()
        .filter(|s| s.backdrop().is_some() && s.poster().is_some() && s.plot().is_some())
        .take(12)
        .collect();
    let day = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0) as usize;
    let hero = (!candidates.is_empty()).then(|| candidates[day % candidates.len()].clone());

    Computed {
        hero,
        shelves: vec![
            ShelfData {
                title: "Recently added movies".into(),
                landscape: false,
                removable: false,
                items: recent_movies,
            },
            ShelfData {
                title: "New episodes".into(),
                landscape: false,
                removable: false,
                items: recent_series,
            },
            ShelfData {
                title: "Top rated".into(),
                landscape: false,
                removable: false,
                items: top_movies,
            },
        ],
    }
}

impl App {
    fn continue_watching(&self) -> ShelfData {
        let mut items: Vec<CardItem> = self
            .db
            .get_recently_watched_movies()
            .iter()
            .map(|m| CardItem::movie(m, Some(&self.db)))
            .collect();
        items.extend(self.db.get_recently_watched_series().iter().map(CardItem::series));
        items.truncate(SHELF_SIZE);
        ShelfData {
            title: "Continue watching".into(),
            landscape: false,
            removable: true,
            items,
        }
    }

    pub fn remove_continue_watching(self: &Rc<Self>, card: &super::Card) {
        let Some((category_id, raw_id)) = card.key.split_once(':') else {
            return;
        };
        match card.kind {
            super::cards::KIND_MOVIE => {
                if let Ok(id) = raw_id.parse::<u32>() {
                    self.db.remove_recently_watched_movie(category_id, id);
                }
            }
            super::cards::KIND_SERIES => {
                if let Ok(id) = raw_id.parse::<i64>() {
                    self.db.remove_recently_watched_serie(category_id, id);
                }
            }
            _ => return,
        }
        self.sync_soon();
        match *self.route.borrow() {
            super::app::Route::Page(super::Page::Discover) => self.render_discover(),
            super::app::Route::Page(super::Page::Library) => self.show_library(),
            _ => {}
        }
    }

    fn favorite_shelves(&self) -> Vec<ShelfData> {
        vec![
            ShelfData {
                title: "Favorite channels".into(),
                landscape: true,
                removable: false,
                items: self.db.favorite_live_streams().iter().map(CardItem::live).collect(),
            },
            ShelfData {
                title: "Favorite movies".into(),
                landscape: false,
                removable: false,
                items: self
                    .db
                    .favorite_movies()
                    .iter()
                    .map(|m| CardItem::movie(m, Some(&self.db)))
                    .collect(),
            },
            ShelfData {
                title: "Favorite series".into(),
                landscape: false,
                removable: false,
                items: self.db.favorite_series().iter().map(CardItem::series).collect(),
            },
        ]
    }

    pub fn show_discover(self: &Rc<Self>) {
        let version = self.content_version.get();
        let stale = {
            let cache = self.discover.borrow();
            cache.version != version && !cache.loading
        };
        if stale {
            self.discover.borrow_mut().loading = true;
            let db = self.db.clone();
            let app = self.clone();
            runtime::spawn_blocking(
                move || compute(&db),
                move |computed| {
                    {
                        let mut cache = app.discover.borrow_mut();
                        cache.loading = false;
                        cache.version = version;
                        cache.hero = computed.hero;
                        cache.shelves = computed.shelves;
                    }
                    app.render_discover();
                },
            );
        }
        self.load_discover_stremio();
        self.render_discover();
    }

    pub fn render_discover(self: &Rc<Self>) {
        if !matches!(*self.route.borrow(), super::app::Route::Page(super::Page::Discover)) {
            return;
        }
        let cache = self.discover.borrow();
        let mut shelves = vec![self.continue_watching()];
        shelves.extend(cache.shelves.iter().cloned());
        shelves.push(ShelfData {
            title: "Favorite channels".into(),
            landscape: true,
            removable: false,
            items: self.db.favorite_live_streams().iter().map(CardItem::live).collect(),
        });
        if let Some(stremio) = &cache.stremio {
            shelves.extend(stremio.iter().cloned());
        }
        let hero = cache.hero.clone();
        let stremio_hero = cache.stremio_heroes.get(cache.hero_index).cloned();
        let empty = cache.version != 0 && shelves.iter().all(|s| s.items.is_empty());
        drop(cache);

        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_discover_shelves(shelves_model(&shelves));
        store.set_discover_empty(empty && !self.has_content());
        if let Some(preview) = stremio_hero {
            self.apply_stremio_hero(&preview);
            #[cfg(target_os = "android")]
            if matches!(*self.route.borrow(), super::app::Route::Page(super::Page::Discover)) {
                let weak = self.ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        super::spatial_focus::focus_content_if_sidebar(ui.window());
                    }
                });
            }
        } else {
            match hero {
            Some(series) => {
                let card = CardItem::series(&series);
                store.set_hero(super::Card {
                    kind: card.kind,
                    key: card.key.clone(),
                    title: card.title.clone(),
                    subtitle: card.subtitle.clone(),
                    badge: card.badge.clone(),
                    poster: Default::default(),
                    tint: card.tint,
                    watched: false,
                });
                store.set_hero_plot(series.plot().unwrap_or_default().into());
                store.set_hero_backdrop(Default::default());
                store.set_hero_logo(Default::default());
                if let Some(url) = series.backdrop().or_else(|| series.poster()) {
                    let weak = self.ui.clone();
                    images::with(url, ImageSize::Backdrop, move |image| {
                        if let Some(ui) = weak.upgrade() {
                            ui.global::<Store>().set_hero_backdrop(image);
                        }
                    });
                }
                // Load the title's transparent logo from cached/remote metadata for the AIOStreams hero.
                let cache_key = series.series_id.to_string();
                let cached_logo = self
                    .metadata
                    .cached(crate::metadata::Kind::Series, &cache_key)
                    .flatten()
                    .and_then(|m| {
                        if !m.logo.is_empty() {
                            Some(m.logo)
                        } else if m.imdb_id.starts_with("tt") {
                            Some(crate::metadata::metahub_logo(&m.imdb_id))
                        } else if m.id.starts_with("tt") {
                            Some(crate::metadata::metahub_logo(&m.id))
                        } else {
                            None
                        }
                    });
                if let Some(logo_url) = cached_logo {
                    let weak = self.ui.clone();
                    images::with(&logo_url, ImageSize::Title, move |image| {
                        if let Some(ui) = weak.upgrade() {
                            ui.global::<Store>().set_hero_logo(image);
                        }
                    });
                } else {
                    let metadata = self.metadata.clone();
                    let name = series.name.clone();
                    let year = series.year();
                    let weak = self.ui.clone();
                    let hero_key = card.key.clone();
                    runtime::spawn(
                        async move { metadata.lookup(crate::metadata::Kind::Series, &cache_key, &name, year, None).await },
                        move |meta| {
                            let Some(meta) = meta else { return };
                            let logo_url = if !meta.logo.is_empty() {
                                Some(meta.logo)
                            } else if meta.imdb_id.starts_with("tt") {
                                Some(crate::metadata::metahub_logo(&meta.imdb_id))
                            } else if meta.id.starts_with("tt") {
                                Some(crate::metadata::metahub_logo(&meta.id))
                            } else {
                                None
                            };
                            if let Some(url) = logo_url {
                                let weak2 = weak.clone();
                                images::with(&url, ImageSize::Title, move |image| {
                                    if let Some(ui) = weak2.upgrade() {
                                        let store = ui.global::<Store>();
                                        if store.get_hero().key == hero_key {
                                            store.set_hero_logo(image);
                                        }
                                    }
                                });
                            }
                        },
                    );
                }
                store.set_has_hero(true);
                #[cfg(target_os = "android")]
                if matches!(*self.route.borrow(), super::app::Route::Page(super::Page::Discover)) {
                    let weak = self.ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            super::spatial_focus::focus_content_if_sidebar(ui.window());
                        }
                    });
                }
            }
            None => store.set_has_hero(false),
            }
        }
    }

    /// Cinemeta's popular movies and series on the home page.
    fn load_discover_stremio(self: &Rc<Self>) {
        {
            let cache = self.discover.borrow();
            if cache.stremio.is_some() || cache.stremio_loading {
                return;
            }
        }
        let Some(cinemeta) = self.addons.borrow().iter().find(|a| a.manifest.id == "com.linvo.cinemeta").cloned() else {
            return;
        };
        let catalogs: Vec<Catalog> = ["movie", "series"]
            .iter()
            .filter_map(|kind| {
                cinemeta
                    .manifest
                    .catalogs
                    .iter()
                    .find(|c| c.kind == *kind && c.is_browsable())
                    .cloned()
            })
            .collect();
        self.discover.borrow_mut().stremio_loading = true;
        let app = self.clone();
        self.fetch_catalogs(vec![(cinemeta, catalogs)], move |shelves| {
            let shelves: Vec<ShelfData> = shelves
                .into_iter()
                .map(|mut s| {
                    s.title = format!("Popular on Stremio · {}", s.title);
                    s
                })
                .collect();
            let featured = {
                let previews = app.stremio_previews.borrow();
                // Inspect the top featured items across Stremio Movies and Series and pick the
                // latest featured release that has a backdrop/poster.
                let mut candidates: Vec<MetaPreview> = shelves
                    .iter()
                    .flat_map(|s| s.items.iter().take(6))
                    .filter_map(|c| previews.get(c.key.as_str()).cloned())
                    .filter(|m| !m.background.trim().is_empty() || !m.poster.trim().is_empty())
                    .collect();
                let parse_year = |m: &MetaPreview| -> u32 {
                    m.release_info
                        .get(..4)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0)
                };
                candidates.sort_by(|a, b| {
                    let has_bg_b = !b.background.trim().is_empty();
                    let has_bg_a = !a.background.trim().is_empty();
                    has_bg_b
                        .cmp(&has_bg_a)
                        .then_with(|| parse_year(b).cmp(&parse_year(a)))
                });
                // Interleave movies and series so the Discover hero rotates through both.
                let mut movies: Vec<MetaPreview> = Vec::new();
                let mut series: Vec<MetaPreview> = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for item in candidates {
                    if !seen.insert(item.id.clone()) {
                        continue;
                    }
                    if item.kind == "series" {
                        series.push(item);
                    } else {
                        movies.push(item);
                    }
                }
                let mut pool = Vec::with_capacity(10);
                let (mut mi, mut si) = (0, 0);
                while pool.len() < 10 && (mi < movies.len() || si < series.len()) {
                    if mi < movies.len() {
                        pool.push(movies[mi].clone());
                        mi += 1;
                    }
                    if pool.len() < 10 && si < series.len() {
                        pool.push(series[si].clone());
                        si += 1;
                    }
                }
                pool
            };
            {
                let mut cache = app.discover.borrow_mut();
                cache.stremio_loading = false;
                if !shelves.is_empty() {
                    cache.stremio = Some(shelves);
                }
                if !featured.is_empty() {
                    cache.stremio_heroes = featured;
                    cache.hero_index = 0;
                    cache.hero_rotated_at = Some(std::time::Instant::now());
                }
            }
            app.render_discover();
        });
    }

    fn apply_stremio_hero(&self, preview: &MetaPreview) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let card = CardItem::stremio(preview);
        let hero_key = card.key.clone();
        store.set_hero(super::Card {
            kind: card.kind,
            key: card.key.clone(),
            title: card.title.clone(),
            subtitle: card.subtitle.clone(),
            badge: card.badge.clone(),
            poster: Default::default(),
            tint: card.tint,
            watched: false,
        });
        store.set_hero_plot(preview.description.clone().into());
        store.set_hero_backdrop(Default::default());
        store.set_hero_logo(Default::default());
        let cover_url = if !preview.background.trim().is_empty() {
            Some(preview.background.as_str())
        } else if !preview.poster.trim().is_empty() {
            Some(preview.poster.as_str())
        } else {
            None
        };
        if let Some(url) = cover_url {
            let weak = self.ui.clone();
            let key_check = hero_key.clone();
            images::with(url, ImageSize::Backdrop, move |image| {
                if let Some(ui) = weak.upgrade() {
                    let store = ui.global::<Store>();
                    if store.get_hero().key == key_check {
                        store.set_hero_backdrop(image);
                    }
                }
            });
        }
        let logo_url = if !preview.logo.trim().is_empty() {
            Some(preview.logo.clone())
        } else if preview.id.starts_with("tt") {
            Some(crate::metadata::metahub_logo(&preview.id))
        } else {
            None
        };
        if let Some(url) = logo_url {
            let weak = self.ui.clone();
            let key_check = hero_key.clone();
            images::with(&url, ImageSize::Title, move |image| {
                if let Some(ui) = weak.upgrade() {
                    let store = ui.global::<Store>();
                    if store.get_hero().key == key_check {
                        store.set_hero_logo(image);
                    }
                }
            });
        }
        let (count, index) = {
            let cache = self.discover.borrow();
            (cache.stremio_heroes.len(), cache.hero_index)
        };
        store.set_hero_count(count as i32);
        store.set_hero_index(index as i32);
        store.set_has_hero(true);
    }

    pub fn hero_step(&self, delta: isize) {
        let next = {
            let mut cache = self.discover.borrow_mut();
            let len = cache.stremio_heroes.len();
            if len < 2 {
                return;
            }
            let next_idx = (cache.hero_index as isize + delta).rem_euclid(len as isize) as usize;
            cache.hero_index = next_idx;
            cache.hero_rotated_at = Some(std::time::Instant::now());
            cache.stremio_heroes[next_idx].clone()
        };
        self.apply_stremio_hero(&next);
    }

    pub fn hero_select(&self, index: usize) {
        let next = {
            let mut cache = self.discover.borrow_mut();
            if index >= cache.stremio_heroes.len() {
                return;
            }
            cache.hero_rotated_at = Some(std::time::Instant::now());
            if index == cache.hero_index {
                return;
            }
            cache.hero_index = index;
            cache.stremio_heroes[index].clone()
        };
        self.apply_stremio_hero(&next);
    }

    /// Rotates the Discover featured hero to a new movie/series recommendation every 2 minutes.
    pub fn maybe_rotate_discover_hero(&self) {
        if !matches!(*self.route.borrow(), super::app::Route::Page(super::Page::Discover)) {
            return;
        }
        let next = {
            let mut cache = self.discover.borrow_mut();
            if cache.stremio_heroes.len() < 2 {
                return;
            }
            let due = cache
                .hero_rotated_at
                .is_none_or(|at| at.elapsed() >= HERO_ROTATE_INTERVAL);
            if !due {
                return;
            }
            cache.hero_index = (cache.hero_index + 1) % cache.stremio_heroes.len();
            cache.hero_rotated_at = Some(std::time::Instant::now());
            cache.stremio_heroes[cache.hero_index].clone()
        };
        self.apply_stremio_hero(&next);
    }

    /// Loads catalogs in the background and returns one shelf per catalog with items.
    pub fn fetch_catalogs(self: &Rc<Self>, wanted: Vec<(Addon, Vec<Catalog>)>, done: impl FnOnce(Vec<ShelfData>) + 'static) {
        let stremio = self.stremio.clone();
        let app = self.clone();
        runtime::spawn(
            async move {
                let mut results = Vec::new();
                for (addon, catalogs) in wanted {
                    for catalog in catalogs {
                        match stremio.catalog(&addon, &catalog, None, 0).await {
                            Ok(metas) => results.push((addon.manifest.name.clone(), catalog, metas)),
                            Err(err) => log::warn!("[STREMIO] {} catalog {}: {err}", addon.manifest.name, catalog.id),
                        }
                    }
                }
                results
            },
            move |results: Vec<(String, Catalog, Vec<MetaPreview>)>| {
                let shelves = results
                    .into_iter()
                    .map(|(addon, catalog, metas)| {
                        let kind = if catalog.kind == "series" { "Series" } else { "Movies" };
                        let title = if addon == "Cinemeta" {
                            format!("{} {kind}", catalog.name)
                        } else {
                            format!("{addon} · {} {kind}", catalog.name)
                        };
                        ShelfData {
                            title,
                            landscape: false,
                            removable: false,
                            items: app.stremio_cards(&metas),
                        }
                    })
                    .collect();
                done(shelves);
            },
        );
    }

    /// Cards for Stremio items; remembers the previews so a click can open them.
    pub fn stremio_cards(&self, metas: &[MetaPreview]) -> Vec<CardItem> {
        let mut previews = self.stremio_previews.borrow_mut();
        metas
            .iter()
            .filter(|m| matches!(m.kind.as_str(), "movie" | "series"))
            .map(|m| {
                let card = CardItem::stremio(m);
                previews.insert(card.key.to_string(), m.clone());
                card
            })
            .collect()
    }

    pub fn show_library(self: &Rc<Self>) {
        let mut shelves = vec![self.continue_watching()];
        shelves.extend(self.favorite_shelves());
        self.ui().global::<Store>().set_library_shelves(shelves_model(&shelves));
    }

    pub fn show_stremio(self: &Rc<Self>) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let addons = self.addons.borrow().clone();
        let streamers: Vec<String> = addons
            .iter()
            .filter(|a| a.provides("stream", "movie", "tt0000001") || a.provides("stream", "series", "tt0000001"))
            .map(|a| a.manifest.name.clone())
            .collect();
        let note = if streamers.is_empty() {
            "Browse catalogs here. To stream them, add a stream addon such as Torrentio with your debrid key in Settings."
                .to_string()
        } else {
            format!("Streams from {}", streamers.join(", "))
        };
        store.set_stremio_note(SharedString::from(note));

        let (cached, loading) = {
            let cache = self.discover.borrow();
            (cache.stremio_page.clone(), cache.stremio_page_loading)
        };
        if let Some(shelves) = cached {
            store.set_stremio_shelves(shelves_model(&shelves));
            store.set_stremio_loading(false);
            return;
        }
        if loading {
            return;
        }
        store.set_stremio_loading(true);
        self.discover.borrow_mut().stremio_page_loading = true;
        let wanted: Vec<(Addon, Vec<Catalog>)> = addons
            .into_iter()
            .map(|a| {
                let catalogs: Vec<Catalog> = a
                    .manifest
                    .catalogs
                    .iter()
                    .filter(|c| c.is_browsable() && matches!(c.kind.as_str(), "movie" | "series"))
                    .take(6)
                    .cloned()
                    .collect();
                (a, catalogs)
            })
            .filter(|(_, c)| !c.is_empty())
            .collect();
        let app = self.clone();
        self.fetch_catalogs(wanted, move |shelves| {
            {
                let mut cache = app.discover.borrow_mut();
                cache.stremio_page_loading = false;
                cache.stremio_page = Some(shelves.clone());
            }
            let ui = app.ui();
            let store = ui.global::<Store>();
            store.set_stremio_loading(false);
            if shelves.is_empty() {
                store.set_stremio_note("Could not load catalogs. Check your internet connection.".into());
            }
            store.set_stremio_shelves(shelves_model(&shelves));
        });
    }

    /// Forget fetched Stremio catalogs (after the addon list changed).
    pub fn reset_stremio_catalogs(&self) {
        let mut cache = self.discover.borrow_mut();
        cache.stremio_page = None;
        cache.stremio = None;
    }
}
