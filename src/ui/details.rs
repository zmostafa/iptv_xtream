//! Movie and series pages: provider info merged with free metadata, seasons and episodes,
//! downloads, and the stream sources sheet (provider + Stremio addons).

use super::app::{open_external, App, Route, Target};
use super::cards::{chip_color, tint_for};
use super::images::{self, ImageSize};
use super::runtime;
use super::{CastMember, Chip, Details, EpisodeRow, StreamRow, Store};
use crate::db::FavoriteKind;
use crate::downloads::DownloadState;
use crate::metadata::{metahub_background, metahub_logo, Kind};
use crate::models::{display, Episode, Movie, MovieDetails, Series, SeriesInfo};
use crate::player::PlayRequest;
use crate::search::normalize;
use crate::stremio::{Meta, Person, Stream};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::rc::{Rc, Weak};

pub struct EpisodeEntry {
    season: u32,
    number: u32,
    title: String,
    plot: Option<String>,
    thumb: Option<String>,
    meta: String,
    provider: Option<Episode>,
    stremio_id: Option<String>,
}

pub struct DetailsState {
    target: Target,
    meta: Option<Meta>,
    meta_loading: bool,
    movie: Option<MovieDetails>,
    series: Option<Series>,
    provider_loading: bool,
    seasons: Vec<u32>,
    season_index: usize,
    episodes: Vec<EpisodeEntry>,
    episodes_model: Option<Rc<VecModel<EpisodeRow>>>,
}

/// The provider's descriptions of the title (panels may fill several fields, in different languages).
fn provider_plots(state: &DetailsState) -> Vec<String> {
    let mut plots: Vec<String> = Vec::new();
    match &state.target {
        Target::Movie(_) => {
            if let Some(details) = &state.movie {
                plots.extend(details.info.plots().map(str::to_owned));
            }
        }
        Target::Series(series) => {
            plots.extend(series.plot().map(str::to_owned));
            plots.extend(state.series.as_ref().and_then(|s| s.info.plot()).map(str::to_owned));
        }
        Target::Stremio(_) => {}
    }
    plots
}

pub enum SourceEntry {
    Provider,
    ProviderEpisode(usize),
    Url { title: String, url: String, headers: Vec<(String, String)> },
    Unplayable,
}

fn target_key(target: &Target) -> String {
    match target {
        Target::Movie(m) => format!("movie:{}", m.stream_id),
        Target::Series(s) => format!("series:{}", s.series_id),
        Target::Stremio(p) => format!("stremio:{}:{}", p.kind, p.id),
    }
}

fn split_list(text: &str) -> Vec<String> {
    text.split([',', '،', '/', '|'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn imdb_id(meta: &Meta) -> Option<String> {
    [meta.imdb_id.as_str(), meta.id.as_str()]
        .into_iter()
        .find(|id| id.starts_with("tt"))
        .map(str::to_owned)
}

/// Most cast shown on the details page.
const CAST_LIMIT: usize = 15;

/// The cast list as shown (provider or Cinemeta names, in billing order) with the photos found
/// for them; without a name list, the people with photos.
fn cast_with_photos<'a>(names: &[String], people: &'a [Person]) -> Vec<(String, Option<&'a Person>)> {
    if names.is_empty() {
        return people.iter().take(CAST_LIMIT).map(|p| (p.name.clone(), Some(p))).collect();
    }
    names
        .iter()
        .take(CAST_LIMIT)
        .map(|name| {
            let wanted = normalize(name);
            let person = people
                .iter()
                .find(|p| std::iter::once(&p.name).chain(&p.other_names).any(|n| normalize(n) == wanted));
            (name.clone(), person)
        })
        .collect()
}

/// "Bryan Cranston" → "BC".
fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// The first backdrop that is really a backdrop: not one of the posters, and landscape once
/// loaded (providers often send the poster as the backdrop), with its URL. While one is loading,
/// no image and that URL.
fn pick_backdrop(
    candidates: &[String],
    posters: &[String],
    mut ready: impl FnMut() -> Box<dyn FnOnce()>,
) -> (slint::Image, Option<String>) {
    let mut seen: Vec<&str> = Vec::new();
    for url in candidates {
        if url.is_empty() || seen.contains(&url.as_str()) || posters.contains(url) {
            continue;
        }
        seen.push(url);
        match images::get(url, ImageSize::Backdrop, ready()) {
            Some(image) => {
                let size = image.size();
                if size.width as f32 >= size.height as f32 * 1.2 {
                    return (image, Some(url.clone()));
                }
            }
            None if images::failed(url, ImageSize::Backdrop) => {}
            None => return (slint::Image::default(), Some(url.clone())),
        }
    }
    (slint::Image::default(), None)
}

fn season_label(season: u32) -> String {
    if season == 0 {
        "Specials".into()
    } else {
        format!("Season {season}")
    }
}

impl App {
    fn details_is(&self, key: &str) -> bool {
        self.details
            .borrow()
            .as_ref()
            .is_some_and(|d| target_key(&d.target) == key)
    }

    pub fn show_details(self: &Rc<Self>, target: Target) {
        let key = target_key(&target);
        let same = self.details_is(&key);
        if !same {
            *self.details.borrow_mut() = Some(DetailsState {
                target: target.clone(),
                meta: None,
                meta_loading: false,
                movie: None,
                series: None,
                provider_loading: false,
                seasons: Vec::new(),
                season_index: 0,
                episodes: Vec::new(),
                episodes_model: None,
            });
        }
        match &target {
            Target::Movie(movie) => self.load_movie(movie),
            Target::Series(series) => self.load_series(series),
            Target::Stremio(_) => self.load_stremio_meta(),
        }
        self.render_header();
        self.render_episodes();
    }

    fn load_movie(self: &Rc<Self>, movie: &Movie) {
        let id = movie.stream_id;
        let key = target_key(&Target::Movie(movie.clone()));
        if let Some(cached) = self.db.get_movie_details(id) {
            if let Some(state) = self.details.borrow_mut().as_mut() {
                state.movie = Some(cached);
            }
            self.load_metadata();
            return;
        }
        if !self.fetched.borrow_mut().insert(format!("movie_{id}")) {
            self.load_metadata();
            return;
        }
        if let Some(state) = self.details.borrow_mut().as_mut() {
            state.provider_loading = true;
        }
        let api = self.api.borrow().clone();
        let app = self.clone();
        runtime::spawn(async move { api.vod_info(id).await }, move |result| {
            match result {
                Ok(details) => app.db.save_movie_details(id, &details),
                Err(err) => log::warn!("[DETAILS] vod_info {id}: {err}"),
            }
            if !app.details_is(&key) {
                return;
            }
            if let Some(state) = app.details.borrow_mut().as_mut() {
                state.provider_loading = false;
                state.movie = app.db.get_movie_details(id);
            }
            app.render_header();
            app.load_metadata();
        });
    }

    fn load_series(self: &Rc<Self>, series: &SeriesInfo) {
        let id = series.series_id;
        let key = target_key(&Target::Series(series.clone()));
        if let Some(cached) = self.db.get_series_details(id) {
            if let Some(state) = self.details.borrow_mut().as_mut() {
                state.series = Some(cached);
            }
        }
        self.load_metadata();
        // Cached episodes show right away; a fresh list is fetched once per session.
        if !self.fetched.borrow_mut().insert(format!("series_{id}")) {
            return;
        }
        if let Some(state) = self.details.borrow_mut().as_mut() {
            state.provider_loading = true;
        }
        let api = self.api.borrow().clone();
        let app = self.clone();
        runtime::spawn(async move { api.series_info(id).await }, move |result: Result<Series, _>| {
            let fresh = match result {
                Ok(series) => {
                    app.db.save_series_details(id, &series);
                    Some(series)
                }
                Err(err) => {
                    log::warn!("[DETAILS] series_info {id}: {err}");
                    if matches!(err, crate::api::ApiError::RateLimited) {
                        app.toast(err.to_string(), true);
                    }
                    None
                }
            };
            if !app.details_is(&key) {
                return;
            }
            if let Some(state) = app.details.borrow_mut().as_mut() {
                state.provider_loading = false;
                if fresh.is_some() {
                    state.series = fresh;
                }
            }
            app.render_header();
            app.render_episodes();
        });
    }

    /// Free metadata for provider items (Cinemeta/TVmaze), keyed by the provider id.
    fn load_metadata(self: &Rc<Self>) {
        let (kind, cache_key, name, year, tmdb, key) = {
            let details = self.details.borrow();
            let Some(state) = details.as_ref() else {
                return;
            };
            let key = target_key(&state.target);
            match &state.target {
                Target::Movie(m) => (
                    Kind::Movie,
                    m.stream_id.to_string(),
                    m.name.clone(),
                    state
                        .movie
                        .as_ref()
                        .and_then(|d| display::year(d.info.release_date().unwrap_or_default(), ""))
                        .or(m.year()),
                    state.movie.as_ref().map(|d| d.info.tmdb_id.clone()),
                    key,
                ),
                Target::Series(s) => (Kind::Series, s.series_id.to_string(), s.name.clone(), s.year(), None, key),
                Target::Stremio(_) => return,
            }
        };
        if let Some(cached) = self.metadata.cached(kind, &cache_key) {
            if let Some(state) = self.details.borrow_mut().as_mut() {
                state.meta = cached;
            }
            self.load_people();
            self.render_header();
            self.render_episodes();
            return;
        }
        if let Some(state) = self.details.borrow_mut().as_mut() {
            state.meta_loading = true;
        }
        let metadata = self.metadata.clone();
        let app = self.clone();
        runtime::spawn(
            async move { metadata.lookup(kind, &cache_key, &name, year, tmdb.as_deref()).await },
            move |meta| {
                if !app.details_is(&key) {
                    return;
                }
                if let Some(state) = app.details.borrow_mut().as_mut() {
                    state.meta_loading = false;
                    state.meta = meta;
                }
                app.load_people();
                app.render_header();
                app.render_episodes();
            },
        );
    }

    fn load_stremio_meta(self: &Rc<Self>) {
        let (kind, id, key) = {
            let details = self.details.borrow();
            let Some(DetailsState {
                target: Target::Stremio(preview),
                meta,
                ..
            }) = details.as_ref()
            else {
                return;
            };
            if meta.is_some() {
                return;
            }
            (preview.kind.clone(), preview.id.clone(), target_key(&Target::Stremio(preview.clone())))
        };
        let addon = self
            .addons
            .borrow()
            .iter()
            .find(|a| a.provides("meta", &kind, &id))
            .cloned();
        let Some(addon) = addon else {
            return;
        };
        if let Some(state) = self.details.borrow_mut().as_mut() {
            state.meta_loading = true;
        }
        let stremio = self.stremio.clone();
        let app = self.clone();
        runtime::spawn(async move { stremio.meta(&addon, &kind, &id).await }, move |result| {
            if !app.details_is(&key) {
                return;
            }
            if let Some(state) = app.details.borrow_mut().as_mut() {
                state.meta_loading = false;
                match result {
                    Ok(meta) => state.meta = meta,
                    Err(err) => log::warn!("[STREMIO] meta: {err}"),
                }
            }
            app.load_people();
            app.render_header();
            app.render_episodes();
        });
    }

    /// Cast photos for the title's IMDb id, when its metadata has none of its own (TVmaze's).
    fn load_people(self: &Rc<Self>) {
        let (imdb, key) = {
            let details = self.details.borrow();
            let Some(state) = details.as_ref() else {
                return;
            };
            let Some(meta) = state.meta.as_ref().filter(|m| m.people.is_empty()) else {
                return;
            };
            let Some(imdb) = imdb_id(meta) else {
                return;
            };
            (imdb, target_key(&state.target))
        };
        let set = |app: &App, people: Vec<Person>| {
            if let Some(meta) = app.details.borrow_mut().as_mut().and_then(|s| s.meta.as_mut()) {
                meta.people = people;
            }
        };
        if let Some(people) = self.metadata.cached_people(&imdb) {
            set(self, people);
            return;
        }
        let metadata = self.metadata.clone();
        let app = self.clone();
        runtime::spawn(async move { metadata.people(&imdb).await }, move |people| {
            if app.details_is(&key) && !people.is_empty() {
                set(&app, people);
                app.render_header();
            }
        });
    }

    // Rendering ---------------------------------------------------------------------

    pub fn render_header(self: &Rc<Self>) {
        let details = self.details.borrow();
        let Some(state) = details.as_ref() else {
            return;
        };
        let meta = state.meta.as_ref();
        let present = |s: &str| display::present(s).map(str::to_owned);
        let meta_str = |f: fn(&Meta) -> &str| meta.and_then(|m| present(f(m)));

        let (title, poster, backdrop, plot, cast, director, genre, rating, year, duration, trailer, provider, kind_label) =
            match &state.target {
                Target::Movie(movie) => {
                    let info = state.movie.as_ref().map(|d| &d.info);
                    (
                        movie.name.trim().to_string(),
                        info.and_then(|i| i.poster())
                            .or(movie.poster())
                            .map(str::to_owned)
                            .or_else(|| meta_str(|m| &m.poster)),
                        info.and_then(|i| i.backdrop()).map(str::to_owned).or_else(|| meta_str(|m| &m.background)),
                        info.and_then(|i| i.plot()).map(str::to_owned).or_else(|| meta_str(|m| &m.description)),
                        info.and_then(|i| i.cast()).map(str::to_owned).or_else(|| meta.map(|m| m.cast.join(", "))),
                        info.and_then(|i| i.director())
                            .map(str::to_owned)
                            .or_else(|| meta.map(|m| m.director.join(", "))),
                        info.and_then(|i| i.genre())
                            .map(split_list)
                            .or_else(|| meta.map(|m| m.genres.clone())),
                        movie.rating().or(info.and_then(|i| i.rating())).map(|r| format!("{r:.1}")).or_else(|| meta_str(|m| &m.imdb_rating)),
                        info.and_then(|i| display::year(i.release_date().unwrap_or_default(), ""))
                            .or(movie.year())
                            .map(|y| y.to_string())
                            .or_else(|| meta_str(|m| &m.year)),
                        info.and_then(|i| i.duration()).or_else(|| meta_str(|m| &m.runtime)),
                        info.and_then(|i| i.trailer())
                            .map(str::to_owned)
                            .or_else(|| meta.and_then(|m| m.trailers.first().map(|t| t.source.clone()))),
                        "YOUR PROVIDER",
                        None::<String>,
                    )
                }
                Target::Series(series) => {
                    let info = state.series.as_ref().map(|s| &s.info);
                    let seasons = state.series.as_ref().map(|s| s.episodes.len()).unwrap_or(0);
                    (
                        series.name.trim().to_string(),
                        series.poster().or(info.and_then(|i| i.poster())).map(str::to_owned).or_else(|| meta_str(|m| &m.poster)),
                        series
                            .backdrop()
                            .or(info.and_then(|i| i.backdrop()))
                            .map(str::to_owned)
                            .or_else(|| meta_str(|m| &m.background)),
                        series.plot().or(info.and_then(|i| i.plot())).map(str::to_owned).or_else(|| meta_str(|m| &m.description)),
                        series.cast().or(info.and_then(|i| i.cast())).map(str::to_owned).or_else(|| meta.map(|m| m.cast.join(", "))),
                        series
                            .director()
                            .or(info.and_then(|i| i.director()))
                            .map(str::to_owned)
                            .or_else(|| meta.map(|m| m.director.join(", "))),
                        series
                            .genre()
                            .or(info.and_then(|i| i.genre()))
                            .map(split_list)
                            .or_else(|| meta.map(|m| m.genres.clone())),
                        series.rating().map(|r| format!("{r:.1}")).or_else(|| meta_str(|m| &m.imdb_rating)),
                        series.year().map(|y| y.to_string()).or_else(|| meta_str(|m| &m.year)),
                        (seasons > 0).then(|| format!("{seasons} season{}", if seasons == 1 { "" } else { "s" })),
                        series.trailer().map(str::to_owned).or_else(|| meta.and_then(|m| m.trailers.first().map(|t| t.source.clone()))),
                        "YOUR PROVIDER",
                        None,
                    )
                }
                Target::Stremio(preview) => (
                    meta.map(|m| m.name.clone()).unwrap_or_else(|| preview.name.clone()),
                    meta_str(|m| &m.poster).or_else(|| present(&preview.poster)),
                    meta_str(|m| &m.background).or_else(|| present(&preview.background)),
                    meta_str(|m| &m.description).or_else(|| present(&preview.description)),
                    meta.map(|m| m.cast.join(", ")),
                    meta.map(|m| m.director.join(", ")),
                    meta.map(|m| m.genres.clone()).or_else(|| Some(preview.genres.clone())),
                    meta_str(|m| &m.imdb_rating).or_else(|| present(&preview.imdb_rating)),
                    meta_str(|m| &m.release_info).or_else(|| present(&preview.release_info)),
                    meta_str(|m| &m.runtime),
                    meta.and_then(|m| m.trailers.first().map(|t| t.source.clone())),
                    "STREMIO",
                    Some(preview.kind.clone()),
                ),
            };

        // The provider's Arabic description first, then whatever there is.
        let plot = provider_plots(state).into_iter().find(|p| display::is_arabic(p)).or(plot);

        let year_text = year.clone().unwrap_or_default();
        let runtime_text = duration.clone().unwrap_or_default();
        let meta_line = [year, duration]
            .into_iter()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        let genres: Vec<Chip> = genre
            .unwrap_or_default()
            .iter()
            .take(4)
            .enumerate()
            .map(|(i, g)| Chip {
                text: g.clone().into(),
                color: chip_color(i),
            })
            .collect();

        let key = target_key(&state.target);
        let rerender = |app: &Rc<App>| {
            let app = Rc::downgrade(app);
            let key = key.clone();
            move || {
                if let Some(app) = app.upgrade() {
                    if app.details_is(&key) {
                        app.render_header();
                    }
                }
            }
        };
        let poster_image = poster
            .as_deref()
            .and_then(|url| images::get(url, ImageSize::Poster, rerender(self)))
            .unwrap_or_default();
        let imdb = meta.and_then(imdb_id).or_else(|| match &state.target {
            Target::Stremio(p) if p.id.starts_with("tt") => Some(p.id.clone()),
            _ => None,
        });

        let mut posters: Vec<String> = poster.iter().cloned().collect();
        posters.extend(meta_str(|m| &m.poster));
        match &state.target {
            Target::Movie(movie) => {
                posters.extend(movie.poster().map(str::to_owned));
                posters.extend(state.movie.as_ref().and_then(|d| d.info.poster()).map(str::to_owned));
            }
            Target::Series(series) => {
                posters.extend(series.poster().map(str::to_owned));
                posters.extend(state.series.as_ref().and_then(|s| s.info.poster()).map(str::to_owned));
            }
            Target::Stremio(preview) => posters.extend(present(&preview.poster)),
        }
        let mut backdrops: Vec<String> = backdrop.into_iter().collect();
        backdrops.extend(meta_str(|m| &m.background));
        backdrops.extend(imdb.as_deref().map(metahub_background));
        let (backdrop_image, backdrop_url) = pick_backdrop(&backdrops, &posters, || Box::new(rerender(self)));
        let logo = meta_str(|m| &m.logo).or_else(|| imdb.as_deref().map(metahub_logo)).unwrap_or_default();
        let logo_image = if !logo.is_empty() {
            images::get(&logo, ImageSize::Title, rerender(self)).unwrap_or_default()
        } else {
            slint::Image::default()
        };
        let poster_url = posters.iter().find(|p| !p.is_empty()).cloned();
        let backdrop_wash = if backdrop_image.size().width == 0 {
            poster_url
                .as_deref()
                .and_then(|url| images::get(url, ImageSize::Blur, rerender(self)))
                .unwrap_or_default()
        } else {
            slint::Image::default()
        };
        // The player's cover (as in Stremio / AIOStreams): landscape backdrop, poster cover, and logo.
        let cover = backdrop_url.or_else(|| poster_url.clone());
        let cover_str = cover.unwrap_or_default();
        let poster_str = poster_url.unwrap_or_default();
        *self.details_artwork.borrow_mut() = crate::player::Artwork {
            backdrop: cover_str.clone(),
            poster: poster_str,
            logo: logo.clone(),
        };
        // If playback already started before metadata finished, upgrade the buffering overlay
        // live with the newly resolved transparent logo art and full-res backdrop.
        #[cfg(not(target_os = "ios"))]
        if matches!(*self.route.borrow(), super::app::Route::Player) {
            let ui = self.ui();
            let store = ui.global::<Store>();
            if !logo.is_empty() && store.get_player_logo().size().width == 0 {
                let weak = self.ui.clone();
                images::with(&logo, ImageSize::Title, move |image| {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Store>().set_player_logo(image);
                    }
                });
            }
            if !cover_str.is_empty() {
                let weak = self.ui.clone();
                let size = if cfg!(target_os = "android") {
                    ImageSize::Backdrop
                } else {
                    ImageSize::Blur
                };
                images::with(&cover_str, size, move |image| {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Store>().set_player_backdrop(image);
                    }
                });
            }
        }

        let names: Vec<String> = cast.as_deref().map(split_list).unwrap_or_default();
        let people = meta.map(|m| m.people.as_slice()).unwrap_or_default();
        let cast_list = cast_with_photos(&names, people);
        let has_photos = cast_list.iter().any(|(_, p)| p.is_some_and(|p| !p.photo.is_empty()));
        let cast_members: Vec<CastMember> = cast_list
            .into_iter()
            .map(|(name, person)| CastMember {
                initials: initials(&name).into(),
                name: name.into(),
                character: person.map(|p| p.character.clone()).unwrap_or_default().into(),
                photo: person
                    .filter(|p| has_photos && !p.photo.is_empty())
                    .and_then(|p| images::get(&p.photo, ImageSize::Face, rerender(self)))
                    .unwrap_or_default(),
            })
            .collect();
        let has_stream_addons = |kind: &str| {
            imdb.as_deref()
                .is_some_and(|id| self.addons.borrow().iter().any(|a| a.provides("stream", kind, id)))
        };

        let (favorite, can_favorite, can_play, play_label, can_download, can_sources) = match &state.target {
            Target::Movie(movie) => (
                self.db.is_favorite(FavoriteKind::Movie, movie.stream_id as i64),
                true,
                true,
                match self.db.resume(movie.stream_id) {
                    Some(resume) => format!("Resume from {}", crate::player::format_time(resume.position)),
                    None if self.db.get_download_path(movie.stream_id).is_some() => "Play offline".to_string(),
                    None => "Play".to_string(),
                },
                true,
                has_stream_addons("movie"),
            ),
            Target::Series(series) => {
                let next = self.next_episode_label();
                (
                    self.db.is_favorite(FavoriteKind::Series, series.series_id),
                    true,
                    next.is_some(),
                    next.unwrap_or_default(),
                    false,
                    false,
                )
            }
            Target::Stremio(_) => {
                let movie = kind_label.as_deref() == Some("movie");
                (false, false, movie, "Watch".to_string(), false, false)
            }
        };
        let (download_state, download_progress) = self.movie_download_state(&state.target);

        let kind_num = match &state.target {
            Target::Movie(_) => 1,
            Target::Series(_) => 2,
            Target::Stremio(p) if p.kind == "series" => 4,
            Target::Stremio(_) => 3,
        };
        let kind_text = if kind_num == 2 || kind_num == 4 { "Series" } else { "Movie" };
        let view = Details {
            kind: kind_num,
            title: SharedString::from(title.as_str()),
            meta_line: meta_line.into(),
            year: year_text.into(),
            runtime: runtime_text.into(),
            kind_label: kind_text.into(),
            rating: rating.unwrap_or_default().into(),
            genres: ModelRc::new(VecModel::from(genres)),
            plot: plot.unwrap_or_default().into(),
            cast: cast.unwrap_or_default().into(),
            people: if has_photos { ModelRc::new(VecModel::from(cast_members)) } else { ModelRc::default() },
            director: director.unwrap_or_default().into(),
            poster: poster_image,
            backdrop: backdrop_image,
            backdrop_wash,
            logo: logo_image,
            tint: tint_for(&title),
            favorite,
            can_favorite,
            can_play,
            play_label: play_label.into(),
            can_download,
            download_state,
            download_progress,
            can_sources,
            trailer: trailer.unwrap_or_default().into(),
            provider: provider.into(),
            loading: state.provider_loading || state.meta_loading,
        };
        drop(details);
        self.ui().global::<Store>().set_details(view);
    }

    fn movie_download_state(&self, target: &Target) -> (i32, f32) {
        let Target::Movie(movie) = target else {
            return (0, 0.0);
        };
        self.download_state(movie.stream_id)
    }

    /// 0 none, 1 queued, 2 downloading, 3 downloaded, 4 failed.
    fn download_state(&self, id: u32) -> (i32, f32) {
        if let Some(download) = self.downloads.get(id) {
            match download.state() {
                DownloadState::Queued => return (1, 0.0),
                DownloadState::Running => return (2, download.progress()),
                DownloadState::Failed => return (4, 0.0),
                _ => {}
            }
        }
        if self.db.get_download_path(id).is_some() {
            (3, 1.0)
        } else {
            (0, 0.0)
        }
    }

    /// "Play S01E03" for the first unwatched episode of the selected season.
    fn next_episode_label(&self) -> Option<String> {
        let details = self.details.borrow();
        let state = details.as_ref()?;
        let next = state
            .episodes
            .iter()
            .filter(|e| e.provider.is_some())
            .find(|e| !e.provider.as_ref().is_some_and(|p| self.db.is_watched(p.numeric_id())))
            .or_else(|| state.episodes.iter().find(|e| e.provider.is_some()))?;
        Some(format!("Play S{:02}E{:02}", next.season, next.number))
    }

    pub fn render_episodes(self: &Rc<Self>) {
        let mut details = self.details.borrow_mut();
        let Some(state) = details.as_mut() else {
            return;
        };
        let meta_videos: &[crate::stremio::Video] = state.meta.as_ref().map(|m| m.videos.as_slice()).unwrap_or(&[]);

        let mut seasons: Vec<u32> = match (&state.target, &state.series) {
            (Target::Series(_), Some(series)) if !series.episodes.is_empty() => series
                .episodes
                .iter()
                .filter_map(|(key, list)| key.parse::<u32>().ok().or_else(|| list.first().map(|e| e.season)))
                .collect(),
            (Target::Series(_) | Target::Stremio(_), _) => meta_videos.iter().map(|v| v.season).collect(),
            _ => Vec::new(),
        };
        if matches!(state.target, Target::Movie(_)) || matches!(&state.target, Target::Stremio(p) if p.kind != "series") {
            seasons.clear();
        }
        seasons.sort_by_key(|&s| (s == 0, s));
        seasons.dedup();
        if seasons != state.seasons {
            // Start on the first season with something unwatched.
            state.season_index = 0;
            state.seasons = seasons;
        }
        let season = state.seasons.get(state.season_index).copied();

        let mut entries: Vec<EpisodeEntry> = Vec::new();
        if let Some(season) = season {
            let provider: Vec<&Episode> = state
                .series
                .as_ref()
                .map(|s| {
                    let mut list: Vec<&Episode> = s
                        .episodes
                        .iter()
                        .filter(|(key, list)| {
                            key.parse::<u32>().ok() == Some(season) || list.first().is_some_and(|e| e.season == season)
                        })
                        .flat_map(|(_, list)| list.iter())
                        .collect();
                    list.sort_by_key(|e| e.episode_num);
                    list
                })
                .unwrap_or_default();
            let video_for = |number: u32| meta_videos.iter().find(|v| v.season == season && v.episode == number);
            let imdb = state.meta.as_ref().and_then(imdb_id);
            if !provider.is_empty() {
                for (i, episode) in provider.iter().enumerate() {
                    let number = if episode.episode_num > 0 { episode.episode_num } else { i as u32 + 1 };
                    let video = video_for(number);
                    let provider_title = display::present(&episode.title)
                        .filter(|t| !t.eq_ignore_ascii_case(&format!("Episode {number}")))
                        .map(str::to_owned);
                    let title = video
                        .map(|v| v.title().to_string())
                        .filter(|t| !t.is_empty())
                        .or(provider_title)
                        .unwrap_or_else(|| format!("Episode {number}"));
                    let meta = [
                        episode.info.duration(),
                        display::present(&episode.info.releasedate)
                            .map(|d| d.chars().take(10).collect())
                            .or_else(|| video.and_then(|v| display::present(&v.released)).map(|d| d.chars().take(10).collect())),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("  ·  ");
                    entries.push(EpisodeEntry {
                        season,
                        number,
                        title,
                        plot: episode
                            .info
                            .plot()
                            .map(str::to_owned)
                            .or_else(|| video.and_then(|v| v.overview()).map(str::to_owned)),
                        thumb: episode
                            .info
                            .thumbnail()
                            .map(str::to_owned)
                            .or_else(|| video.and_then(|v| display::image_url(&v.thumbnail)).map(str::to_owned)),
                        meta,
                        provider: Some((*episode).clone()),
                        stremio_id: imdb.as_ref().map(|id| format!("{id}:{season}:{number}")),
                    });
                }
            } else {
                let mut videos: Vec<&crate::stremio::Video> = meta_videos.iter().filter(|v| v.season == season).collect();
                videos.sort_by_key(|v| v.episode);
                for video in videos {
                    let id = if video.id.is_empty() {
                        imdb.as_ref().map(|id| format!("{id}:{season}:{}", video.episode))
                    } else {
                        Some(video.id.clone())
                    };
                    entries.push(EpisodeEntry {
                        season,
                        number: video.episode,
                        title: Some(video.title().to_string())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| format!("Episode {}", video.episode)),
                        plot: video.overview().map(str::to_owned),
                        thumb: display::image_url(&video.thumbnail).map(str::to_owned),
                        meta: display::present(&video.released)
                            .map(|d| d.chars().take(10).collect())
                            .unwrap_or_default(),
                        provider: None,
                        stremio_id: id,
                    });
                }
            }
        }

        // Thumbnails arriving later update their row in this model.
        let model = Rc::new(VecModel::<EpisodeRow>::default());
        for (i, entry) in entries.iter().enumerate() {
            model.push(self.episode_row(entry, i, Rc::downgrade(&model)));
        }
        state.episodes = entries;
        state.episodes_model = Some(model.clone());
        let season_labels: Vec<SharedString> = state.seasons.iter().map(|&s| season_label(s).into()).collect();
        let season_index = state.season_index;
        drop(details);

        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_seasons(ModelRc::new(VecModel::from(season_labels)));
        store.set_season_index(season_index as i32);
        store.set_episodes(ModelRc::from(model as Rc<dyn Model<Data = EpisodeRow>>));
        // The play button label depends on the episode list.
        if matches!(self.details.borrow().as_ref().map(|d| &d.target), Some(Target::Series(_))) {
            self.render_header();
        }
    }

    fn episode_row(&self, entry: &EpisodeEntry, index: usize, model: Weak<VecModel<EpisodeRow>>) -> EpisodeRow {
        let thumb = entry.thumb.as_deref().and_then(|url| {
            let owned = url.to_string();
            images::get(url, ImageSize::Thumb, move || {
                if let (Some(model), Some(image)) = (model.upgrade(), images::peek(&owned, ImageSize::Thumb)) {
                    if let Some(mut row) = model.row_data(index) {
                        row.thumb = image;
                        model.set_row_data(index, row);
                    }
                }
            })
        });
        let id = entry.provider.as_ref().map(|p| p.numeric_id());
        let (download_state, download_progress) = id.map(|id| self.download_state(id)).unwrap_or((0, 0.0));
        EpisodeRow {
            number: format!("E{:02}", entry.number).into(),
            title: entry.title.clone().into(),
            plot: entry.plot.clone().unwrap_or_default().into(),
            meta: entry.meta.clone().into(),
            thumb: thumb.unwrap_or_default(),
            watched: id.is_some_and(|id| self.db.is_watched(id)),
            available: entry.provider.is_some(),
            download_state,
            download_progress,
        }
    }

    /// Updates download badges on the details page without rebuilding it.
    pub fn refresh_details_downloads(self: &Rc<Self>) {
        if !matches!(*self.route.borrow(), Route::Details(_)) {
            return;
        }
        let ui = self.ui();
        let store = ui.global::<Store>();
        let details = self.details.borrow();
        let Some(state) = details.as_ref() else {
            return;
        };
        let (download_state, progress) = self.movie_download_state(&state.target);
        let mut header = store.get_details();
        if header.download_state != download_state || (header.download_progress - progress).abs() > 0.004 {
            header.download_state = download_state;
            header.download_progress = progress;
            store.set_details(header);
        }
        if let Some(model) = &state.episodes_model {
            for (i, entry) in state.episodes.iter().enumerate() {
                let Some(id) = entry.provider.as_ref().map(|p| p.numeric_id()) else {
                    continue;
                };
                let (s, p) = self.download_state(id);
                if let Some(mut row) = model.row_data(i) {
                    if row.download_state != s || (row.download_progress - p).abs() > 0.004 {
                        row.download_state = s;
                        row.download_progress = p;
                        model.set_row_data(i, row);
                    }
                }
            }
        }
    }

    pub fn select_season(self: &Rc<Self>, index: usize) {
        if let Some(state) = self.details.borrow_mut().as_mut() {
            state.season_index = index;
        }
        self.render_episodes();
    }

    // Actions -----------------------------------------------------------------------

    pub fn play_details(self: &Rc<Self>) {
        let target = self.details.borrow().as_ref().map(|d| d.target.clone());
        match target {
            Some(Target::Movie(movie)) => self.play_movie(&movie),
            Some(Target::Series(_)) => {
                let index = {
                    let details = self.details.borrow();
                    let Some(state) = details.as_ref() else {
                        return;
                    };
                    state
                        .episodes
                        .iter()
                        .position(|e| e.provider.as_ref().is_some_and(|p| !self.db.is_watched(p.numeric_id())))
                        .or_else(|| state.episodes.iter().position(|e| e.provider.is_some()))
                };
                if let Some(index) = index {
                    self.play_episode(index);
                }
            }
            Some(Target::Stremio(_)) => self.details_sources(),
            None => {}
        }
    }

    pub fn play_episode(self: &Rc<Self>, index: usize) {
        let (series, episodes, thumbs, start) = {
            let details = self.details.borrow();
            let Some(DetailsState {
                target: Target::Series(series),
                episodes,
                ..
            }) = details.as_ref()
            else {
                drop(details);
                self.episode_sources(index);
                return;
            };
            let available: Vec<(usize, Episode, Option<String>)> = episodes
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.provider.clone().map(|p| (i, p, e.thumb.clone())))
                .collect();
            let Some(start) = available.iter().position(|(i, _, _)| *i == index) else {
                drop(details);
                self.episode_sources(index);
                return;
            };
            let eps = available.iter().map(|(_, e, _)| e.clone()).collect::<Vec<_>>();
            let ths = available.into_iter().map(|(_, _, t)| t).collect::<Vec<_>>();
            (series.clone(), eps, ths, start)
        };
        self.play_episodes(&series, &episodes, &thumbs, start);
        if let Some(model) = self.details.borrow().as_ref().and_then(|d| d.episodes_model.clone()) {
            if let Some(mut row) = model.row_data(index) {
                row.watched = true;
                model.set_row_data(index, row);
            }
        }
    }

    pub fn toggle_favorite(self: &Rc<Self>) {
        let target = self.details.borrow().as_ref().map(|d| d.target.clone());
        match target {
            Some(Target::Movie(m)) => {
                self.db.toggle_favorite(FavoriteKind::Movie, &m.category_id, m.stream_id as i64);
            }
            Some(Target::Series(s)) => {
                self.db
                    .toggle_favorite(FavoriteKind::Series, s.category_id.as_deref().unwrap_or_default(), s.series_id);
            }
            _ => return,
        }
        self.render_header();
    }

    pub fn download_details(self: &Rc<Self>) {
        let target = self.details.borrow().as_ref().map(|d| d.target.clone());
        if let Some(Target::Movie(movie)) = target {
            let url = self.api.borrow().movie_url(&movie);
            self.downloads
                .start(movie.stream_id, url, &movie.name, &movie.container_extension);
            self.toast(format!("Downloading \"{}\"", movie.name.trim()), false);
        }
    }

    pub fn cancel_download_details(self: &Rc<Self>) {
        let target = self.details.borrow().as_ref().map(|d| d.target.clone());
        if let Some(Target::Movie(movie)) = target {
            self.downloads.cancel(movie.stream_id);
        }
    }

    pub fn download_episode(self: &Rc<Self>, index: usize) {
        let job = {
            let details = self.details.borrow();
            let Some(DetailsState {
                target: Target::Series(series),
                episodes,
                ..
            }) = details.as_ref()
            else {
                return;
            };
            episodes
                .get(index)
                .and_then(|e| e.provider.clone())
                .map(|episode| (series.clone(), episode))
        };
        if let Some((series, episode)) = job {
            if self.download_state(episode.numeric_id()).0 == 4 {
                self.downloads.retry(episode.numeric_id());
                return;
            }
            let url = self.api.borrow().episode_url(&episode.id, &episode.container_extension);
            let title = format!("{} {}", series.name.trim(), super::app::episode_title("", &episode).trim());
            self.downloads
                .start(episode.numeric_id(), url, &title, &episode.container_extension);
        }
    }

    pub fn open_trailer(&self) {
        let trailer = self.ui().global::<Store>().get_details().trailer.to_string();
        if trailer.is_empty() {
            return;
        }
        let url = if trailer.starts_with("http") {
            trailer
        } else {
            format!("https://www.youtube.com/watch?v={trailer}")
        };
        open_external(&url);
    }

    // Sources -----------------------------------------------------------------------

    pub fn details_sources(self: &Rc<Self>) {
        let request = {
            let details = self.details.borrow();
            let Some(state) = details.as_ref() else {
                return;
            };
            let imdb = state.meta.as_ref().and_then(imdb_id);
            match &state.target {
                Target::Movie(movie) => (movie.name.clone(), "movie", imdb, true, None),
                Target::Stremio(p) => (p.name.clone(), "movie", Some(p.id.clone()), false, None),
                Target::Series(_) => return,
            }
        };
        let (title, kind, id, provider, episode) = request;
        self.open_sources(title, kind, id, provider, episode);
    }

    pub fn episode_sources(self: &Rc<Self>, index: usize) {
        let request = {
            let details = self.details.borrow();
            let Some(state) = details.as_ref() else {
                return;
            };
            let Some(entry) = state.episodes.get(index) else {
                return;
            };
            let name = match &state.target {
                Target::Series(s) => s.name.clone(),
                Target::Stremio(p) => p.name.clone(),
                Target::Movie(m) => m.name.clone(),
            };
            (
                format!("{} · S{:02}E{:02}", name.trim(), entry.season, entry.number),
                entry.stremio_id.clone(),
                entry.provider.is_some(),
            )
        };
        let (title, id, provider) = request;
        self.open_sources(title, "series", id, provider, Some(index));
    }

    fn open_sources(self: &Rc<Self>, title: String, kind: &str, id: Option<String>, provider: bool, episode: Option<usize>) {
        let mut entries = Vec::new();
        let mut rows = Vec::new();
        if provider {
            entries.push(match episode {
                Some(i) => SourceEntry::ProviderEpisode(i),
                None => SourceEntry::Provider,
            });
            rows.push(StreamRow {
                source: "IPTV".into(),
                label: "Your provider".into(),
                details: "Stream from your IPTV subscription".into(),
                playable: true,
            });
        }
        let addons: Vec<_> = match &id {
            Some(id) => self
                .addons
                .borrow()
                .iter()
                .filter(|a| a.provides("stream", kind, id))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let note = if id.is_none() {
            "This title isn't matched to IMDb, so Stremio addons can't look it up.".to_string()
        } else if addons.is_empty() {
            "No stream addons installed. Add Torrentio configured with your debrid service in Settings.".to_string()
        } else {
            String::new()
        };
        *self.sources.borrow_mut() = entries;
        let rows_model = Rc::new(VecModel::from(rows));
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_sources_title(title.clone().into());
        store.set_sources_note(note.into());
        store.set_sources(ModelRc::from(rows_model.clone() as Rc<dyn Model<Data = StreamRow>>));
        store.set_sources_loading(!addons.is_empty());
        store.set_sources_visible(true);
        #[cfg(target_os = "android")]
        if rows_model.row_count() > 0 {
            let weak = self.ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    super::spatial_focus::ensure_focus(ui.window());
                }
            });
        }

        let Some(id) = id else {
            return;
        };
        let pending = Rc::new(std::cell::Cell::new(addons.len()));
        let generation = Rc::as_ptr(&rows_model) as usize;
        for addon in addons {
            let stremio = self.stremio.clone();
            let app = self.clone();
            let rows_model = rows_model.clone();
            let pending = pending.clone();
            let kind = kind.to_string();
            let id = id.clone();
            let title = title.clone();
            let name = addon.manifest.name.clone();
            runtime::spawn(async move { stremio.streams(&addon, &kind, &id).await }, move |result| {
                let ui = app.ui();
                let store = ui.global::<Store>();
                let current = store.get_sources();
                let still_open = store.get_sources_visible()
                    && current.as_any().downcast_ref::<VecModel<StreamRow>>().map(|m| m as *const _ as usize) == Some(generation);
                if !still_open {
                    return;
                }
                match result {
                    Ok(streams) => {
                        let had_rows = rows_model.row_count() > 0;
                        app.add_streams(&rows_model, &name, &title, streams);
                        #[cfg(target_os = "android")]
                        if !had_rows && rows_model.row_count() > 0 {
                            let weak = app.ui.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = weak.upgrade() {
                                    // Focus the first source row directly instead of stepping past it.
                                    super::spatial_focus::ensure_focus(ui.window());
                                }
                            });
                        }
                    }
                    Err(err) => log::warn!("[STREMIO] {name} streams: {err}"),
                }
                pending.set(pending.get() - 1);
                if pending.get() == 0 {
                    store.set_sources_loading(false);
                    if rows_model.row_count() == 0 {
                        store.set_sources_note(
                            "No direct HTTP/debrid sources found (P2P/torrent streams are blocked).".into(),
                        );
                    }
                }
            });
        }
    }

    fn add_streams(&self, rows: &VecModel<StreamRow>, addon: &str, title: &str, streams: Vec<Stream>) {
        let mut entries = self.sources.borrow_mut();
        for stream in streams {
            // Hard-drop any torrent/P2P/unplayable stream so it can never be selected or leaked.
            let Some(url) = stream.playable_url().map(str::to_owned) else {
                continue;
            };
            let details = stream.details();
            rows.push(StreamRow {
                source: addon.into(),
                label: if stream.label().is_empty() { addon.to_string() } else { stream.label() }.into(),
                details: details.trim().to_string().into(),
                playable: true,
            });
            entries.push(SourceEntry::Url {
                title: title.to_string(),
                url,
                headers: stream.request_headers(),
            });
        }
    }

    pub fn play_source(self: &Rc<Self>, index: usize) {
        let entry = match self.sources.borrow().get(index) {
            Some(SourceEntry::Provider) => Some(SourceEntry::Provider),
            Some(SourceEntry::ProviderEpisode(i)) => Some(SourceEntry::ProviderEpisode(*i)),
            Some(SourceEntry::Url { title, url, headers }) => Some(SourceEntry::Url {
                title: title.clone(),
                url: url.clone(),
                headers: headers.clone(),
            }),
            _ => None,
        };
        self.close_sources();
        match entry {
            Some(SourceEntry::Provider) => {
                if let Some(Target::Movie(movie)) = self.details.borrow().as_ref().map(|d| d.target.clone()) {
                    self.play_movie(&movie);
                }
            }
            Some(SourceEntry::ProviderEpisode(i)) => self.play_episode(i),
            Some(SourceEntry::Url { title, url, headers }) => {
                let mut req = PlayRequest::single(title, url, None, false);
                if let Some(item) = req.items.first_mut() {
                    item.headers = headers;
                }
                req.artwork = self.details_artwork.borrow().clone();
                self.play(req);
            }
            _ => {}
        }
    }

    pub fn close_sources(&self) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_sources_visible(false);
        store.set_sources(ModelRc::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cast_photos_follow_the_shown_names() {
        let people = vec![
            Person { name: "Aaron Paul".into(), photo: "a.jpg".into(), ..Default::default() },
            Person {
                name: "Bryan Cranston".into(),
                other_names: vec!["براين كرانستون".into()],
                photo: "b.jpg".into(),
                ..Default::default()
            },
        ];
        let names = split_list("براين كرانستون، Aaron Paul, Anna Gunn");
        let cast = cast_with_photos(&names, &people);
        assert_eq!(cast.len(), 3);
        assert_eq!(cast[0].1.map(|p| p.photo.as_str()), Some("b.jpg"));
        assert_eq!(cast[1].1.map(|p| p.photo.as_str()), Some("a.jpg"));
        assert!(cast[2].1.is_none());
        assert_eq!(cast_with_photos(&[], &people).len(), 2);
        assert_eq!(initials("Bryan Cranston"), "BC");
    }
}
