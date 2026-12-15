//! Live TV, Movies and Series pages: a category list and a virtualized poster grid.

use super::app::App;
use super::cards::CardItem;
use super::runtime;
use super::{CategoryItem, Store};
use crate::models::Category;
use crate::search::normalize;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Live,
    Movies,
    Series,
}

impl Section {
    fn key_prefix(self) -> &'static str {
        match self {
            Section::Live => "live_stream_",
            Section::Movies => "movie_",
            Section::Series => "serie_",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Section::Live => "Live TV",
            Section::Movies => "Movies",
            Section::Series => "Series",
        }
    }
}

#[derive(Default)]
pub struct BrowseState {
    section: Option<Section>,
    categories: Vec<Category>,
    counts: HashMap<Section, HashMap<String, usize>>,
    /// Indices into `categories` shown in the (filtered) list.
    visible: Vec<usize>,
    selected: HashMap<Section, String>,
    items: Vec<CardItem>,
    /// Bumped on every load so late results for another category are dropped.
    load: u64,
}

impl BrowseState {
    pub fn reset(&mut self) {
        self.counts.clear();
        self.items.clear();
        self.section = None;
    }
}

fn count_by_category(db: &crate::db::Database, prefix: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for key in db.keys_with_prefix(prefix) {
        // "<prefix><category>_<id>"
        if let Some((category, _)) = key[prefix.len()..].rsplit_once('_') {
            *counts.entry(category.to_string()).or_insert(0) += 1;
        }
    }
    counts
}

impl App {
    pub fn show_browse(self: &Rc<Self>, section: Section) {
        let categories = match section {
            Section::Live => self.db.get_live_categories(),
            Section::Movies => self.db.get_movies_categories(),
            Section::Series => self.db.get_series_categories(),
        };
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_grid_landscape(section == Section::Live);
        store.set_category_filter("".into());
        store.set_grid_filter("".into());
        {
            let mut state = self.browse.borrow_mut();
            state.section = Some(section);
            state.visible = (0..categories.len()).collect();
            state.categories = categories;
        }
        self.render_categories();

        let selected = {
            let state = self.browse.borrow();
            state
                .selected
                .get(&section)
                .and_then(|id| state.categories.iter().position(|c| &c.category_id == id))
                .unwrap_or(0)
        };
        self.select_category_index(selected);

        if !self.browse.borrow().counts.contains_key(&section) {
            let db = self.db.clone();
            let app = self.clone();
            runtime::spawn_blocking(
                move || count_by_category(&db, section.key_prefix()),
                move |counts| {
                    app.browse.borrow_mut().counts.insert(section, counts);
                    if app.browse.borrow().section == Some(section) {
                        app.render_categories();
                    }
                },
            );
        }
    }

    fn render_categories(&self) {
        let state = self.browse.borrow();
        let Some(section) = state.section else {
            return;
        };
        let counts = state.counts.get(&section);
        let rows: Vec<CategoryItem> = state
            .visible
            .iter()
            .map(|&i| {
                let category = &state.categories[i];
                CategoryItem {
                    name: category.category_name.trim().into(),
                    count: counts
                        .and_then(|c| c.get(&category.category_id))
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                        .into(),
                }
            })
            .collect();
        let selected_id = state.selected.get(&section).cloned();
        let index = selected_id
            .and_then(|id| state.visible.iter().position(|&i| state.categories[i].category_id == id))
            .map_or(-1, |i| i as i32);
        drop(state);
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_categories(ModelRc::new(VecModel::from(rows)));
        store.set_category_index(index);
    }

    pub fn filter_categories(&self, text: &str) {
        {
            let mut state = self.browse.borrow_mut();
            let query = normalize(text.trim());
            state.visible = state
                .categories
                .iter()
                .enumerate()
                .filter(|(_, c)| query.is_empty() || normalize(&c.category_name).contains(&query))
                .map(|(i, _)| i)
                .collect();
        }
        self.render_categories();
    }

    /// `index` is a row of the visible (filtered) category list.
    pub fn select_category(self: &Rc<Self>, index: usize) {
        let real = self.browse.borrow().visible.get(index).copied();
        if let Some(real) = real {
            self.select_category_index(real);
        }
    }

    fn select_category_index(self: &Rc<Self>, real: usize) {
        let (section, category, load, visible_index) = {
            let mut state = self.browse.borrow_mut();
            let Some(section) = state.section else {
                return;
            };
            let Some(category) = state.categories.get(real).cloned() else {
                drop(state);
                self.set_grid(Vec::new(), section.title());
                return;
            };
            state.selected.insert(section, category.category_id.clone());
            state.load += 1;
            let visible_index = state
                .visible
                .iter()
                .position(|&i| i == real)
                .map_or(-1, |i| i as i32);
            (section, category, state.load, visible_index)
        };
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_category_index(visible_index);
        store.set_grid_filter("".into());

        let db = self.db.clone();
        let app = self.clone();
        let id = category.category_id.clone();
        runtime::spawn_blocking(
            move || match section {
                Section::Live => db.get_live_streams(&id).iter().map(CardItem::live).collect::<Vec<_>>(),
                Section::Movies => db
                    .get_movies_streams(&id)
                    .iter()
                    .map(|m| CardItem::movie(m, Some(&db)))
                    .collect(),
                Section::Series => db.get_series_list(&id).iter().map(CardItem::series).collect(),
            },
            move |items| {
                if app.browse.borrow().load != load {
                    return;
                }
                app.browse.borrow_mut().items = items.clone();
                app.set_grid(items, category.category_name.trim());
            },
        );
    }

    fn set_grid(&self, items: Vec<CardItem>, title: &str) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_browse_title(SharedString::from(title));
        store.set_grid_count(items.len() as i32);
        self.grid.set_items(items);
    }

    pub fn filter_grid(&self, text: &str) {
        let query = normalize(text.trim());
        let items: Vec<CardItem> = self
            .browse
            .borrow()
            .items
            .iter()
            .filter(|item| query.is_empty() || normalize(&item.title).contains(&query))
            .cloned()
            .collect();
        let ui = self.ui();
        ui.global::<Store>().set_grid_count(items.len() as i32);
        self.grid.set_items(items);
    }
}
