//! Search across the provider catalogue (local index) and Stremio catalogs that support it.

use super::app::App;
use super::cards::CardItem;
use super::discover::{shelves_model, ShelfData};
use super::runtime;
use super::Store;
use crate::models::{LiveStream, Movie, SeriesInfo};
use crate::search::SearchIndex;
use crate::stremio::{Addon, Catalog, MetaPreview};
use slint::ComponentHandle;
use std::rc::Rc;
use std::time::Duration;

const LIMIT: usize = 60;

pub struct Indexes {
    movies: SearchIndex<Movie>,
    series: SearchIndex<SeriesInfo>,
    live: SearchIndex<LiveStream>,
}

#[derive(Default)]
pub struct SearchState {
    indexes: Option<Rc<Indexes>>,
    indexing: bool,
    generation: u64,
    local: Vec<ShelfData>,
    remote: Vec<ShelfData>,
    timer: slint::Timer,
}

impl App {
    pub fn show_search(self: &Rc<Self>) {
        let needs_index = {
            let search = self.search.borrow();
            search.indexes.is_none() && !search.indexing
        };
        if needs_index {
            self.search.borrow_mut().indexing = true;
            let db = self.db.clone();
            let app = self.clone();
            self.ui().global::<Store>().set_search_note("Preparing search…".into());
            runtime::spawn_blocking(
                move || {
                    let live: Vec<LiveStream> = db
                        .get_live_categories()
                        .iter()
                        .flat_map(|c| db.get_live_streams(&c.category_id))
                        .collect();
                    Indexes {
                        movies: SearchIndex::new(db.get_all_movies(), |m| &m.name),
                        series: SearchIndex::new(db.get_all_series(), |s| &s.name),
                        live: SearchIndex::new(live, |l| &l.name),
                    }
                },
                move |indexes| {
                    {
                        let mut search = app.search.borrow_mut();
                        search.indexing = false;
                        search.indexes = Some(Rc::new(indexes));
                    }
                    app.ui().global::<Store>().set_search_note("".into());
                    app.run_search();
                },
            );
        }
        self.render_search();
    }

    pub fn search_edited(self: &Rc<Self>, _text: &str) {
        let app = Rc::downgrade(self);
        self.search
            .borrow()
            .timer
            .start(slint::TimerMode::SingleShot, Duration::from_millis(250), move || {
                if let Some(app) = app.upgrade() {
                    app.run_search();
                }
            });
    }

    fn run_search(self: &Rc<Self>) {
        let query = self.ui().global::<Store>().get_search_text().trim().to_string();
        let (generation, indexes) = {
            let mut search = self.search.borrow_mut();
            search.generation += 1;
            search.remote.clear();
            (search.generation, search.indexes.clone())
        };
        let local = match (&indexes, query.chars().count() >= 2) {
            (Some(indexes), true) => {
                let movies = indexes.movies.search(&query, LIMIT);
                let series = indexes.series.search(&query, LIMIT);
                let live = indexes.live.search(&query, LIMIT);
                vec![
                    ShelfData {
                        title: format!("Movies ({}{})", movies.len(), if movies.len() == LIMIT { "+" } else { "" }),
                        landscape: false,
                        removable: false,
                        items: movies.iter().map(|m| CardItem::movie(m, Some(&self.db))).collect(),
                    },
                    ShelfData {
                        title: format!("Series ({}{})", series.len(), if series.len() == LIMIT { "+" } else { "" }),
                        landscape: false,
                        removable: false,
                        items: series.iter().map(CardItem::series).collect(),
                    },
                    ShelfData {
                        title: format!("Channels ({}{})", live.len(), if live.len() == LIMIT { "+" } else { "" }),
                        landscape: true,
                        removable: false,
                        items: live.iter().map(CardItem::live).collect(),
                    },
                ]
            }
            _ => Vec::new(),
        };
        self.search.borrow_mut().local = local;
        self.render_search();
        if query.chars().count() >= 2 {
            self.search_stremio(query, generation);
        }
    }

    fn search_stremio(self: &Rc<Self>, query: String, generation: u64) {
        let wanted: Vec<(Addon, Catalog)> = self
            .addons
            .borrow()
            .iter()
            .flat_map(|addon| {
                addon
                    .manifest
                    .catalogs
                    .iter()
                    .filter(|c| c.supports("search") && matches!(c.kind.as_str(), "movie" | "series"))
                    .map(|c| (addon.clone(), c.clone()))
                    .collect::<Vec<_>>()
            })
            .take(4)
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.ui().global::<Store>().set_search_busy(true);
        let stremio = self.stremio.clone();
        let app = self.clone();
        runtime::spawn(
            async move {
                let mut results = Vec::new();
                for (addon, catalog) in wanted {
                    if let Ok(metas) = stremio.catalog(&addon, &catalog, Some(&query), 0).await {
                        results.push((addon.manifest.name.clone(), catalog.kind.clone(), metas));
                    }
                }
                results
            },
            move |results: Vec<(String, String, Vec<MetaPreview>)>| {
                if app.search.borrow().generation != generation {
                    return;
                }
                app.ui().global::<Store>().set_search_busy(false);
                let shelves: Vec<ShelfData> = results
                    .into_iter()
                    .map(|(addon, kind, metas)| ShelfData {
                        title: format!("{addon} · {}", if kind == "series" { "Series" } else { "Movies" }),
                        landscape: false,
                        removable: false,
                        items: app.stremio_cards(&metas),
                    })
                    .collect();
                app.search.borrow_mut().remote = shelves;
                app.render_search();
            },
        );
    }

    fn render_search(&self) {
        let search = self.search.borrow();
        let shelves: Vec<ShelfData> = search.local.iter().chain(search.remote.iter()).cloned().collect();
        drop(search);
        self.ui().global::<Store>().set_search_shelves(shelves_model(&shelves));
    }
}
