//! Cards (poster tiles) and the Slint models that show them.

use super::images::{self, ImageSize};
use super::{Card, CardRow};
use crate::db::Database;
use crate::models::{LiveStream, Movie, SeriesInfo};
use crate::stremio::MetaPreview;
use slint::{Color, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub const KIND_LIVE: i32 = 0;
pub const KIND_MOVIE: i32 = 1;
pub const KIND_SERIES: i32 = 2;
pub const KIND_STREMIO_MOVIE: i32 = 3;
pub const KIND_STREMIO_SERIES: i32 = 4;

#[derive(Clone, Debug)]
pub struct CardItem {
    pub kind: i32,
    pub key: SharedString,
    pub title: SharedString,
    pub subtitle: SharedString,
    pub badge: SharedString,
    pub poster: Option<String>,
    pub tint: Color,
    pub watched: bool,
}

impl CardItem {
    fn to_card(&self, poster: Option<slint::Image>) -> Card {
        Card {
            kind: self.kind,
            key: self.key.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            badge: self.badge.clone(),
            poster: poster.unwrap_or_default(),
            tint: self.tint,
            watched: self.watched,
        }
    }

    pub fn image_size(&self) -> ImageSize {
        if self.kind == KIND_LIVE {
            ImageSize::Logo
        } else {
            ImageSize::Poster
        }
    }

    pub fn live(stream: &LiveStream) -> Self {
        CardItem {
            kind: KIND_LIVE,
            key: format!("{}:{}", stream.category_id.as_deref().unwrap_or_default(), stream.stream_id).into(),
            title: stream.name.trim().into(),
            subtitle: if stream.tv_archive > 0 { "Catch-up".into() } else { SharedString::new() },
            badge: SharedString::new(),
            poster: stream.logo().map(str::to_owned),
            tint: tint_for(&stream.name),
            watched: false,
        }
    }

    pub fn movie(movie: &Movie, db: Option<&Database>) -> Self {
        CardItem {
            kind: KIND_MOVIE,
            key: format!("{}:{}", movie.category_id, movie.stream_id).into(),
            title: movie.name.trim().into(),
            subtitle: movie.year().map(|y| y.to_string()).unwrap_or_default().into(),
            badge: movie.rating().map(|r| format!("{r:.1}")).unwrap_or_default().into(),
            poster: movie.poster().map(str::to_owned),
            tint: tint_for(&movie.name),
            watched: db.is_some_and(|db| db.is_watched(movie.stream_id)),
        }
    }

    pub fn series(series: &SeriesInfo) -> Self {
        let subtitle = match (series.year(), series.genre()) {
            (Some(y), Some(g)) => format!("{y} · {}", g.split([',', '/']).next().unwrap_or(g).trim()),
            (Some(y), None) => y.to_string(),
            (None, Some(g)) => g.split([',', '/']).next().unwrap_or(g).trim().to_string(),
            (None, None) => String::new(),
        };
        CardItem {
            kind: KIND_SERIES,
            key: format!("{}:{}", series.category_id.as_deref().unwrap_or_default(), series.series_id).into(),
            title: series.name.trim().into(),
            subtitle: subtitle.into(),
            badge: series.rating().map(|r| format!("{r:.1}")).unwrap_or_default().into(),
            poster: series.poster().map(str::to_owned),
            tint: tint_for(&series.name),
            watched: false,
        }
    }

    pub fn stremio(meta: &MetaPreview) -> Self {
        let kind = if meta.kind == "series" { KIND_STREMIO_SERIES } else { KIND_STREMIO_MOVIE };
        let rating = crate::models::display::present(&meta.imdb_rating).unwrap_or_default();
        CardItem {
            kind,
            key: format!("{}|{}", meta.kind, meta.id).into(),
            title: meta.name.trim().into(),
            subtitle: crate::models::display::present(&meta.release_info).unwrap_or_default().into(),
            badge: rating.into(),
            poster: crate::models::display::image_url(&meta.poster).map(str::to_owned),
            tint: tint_for(&meta.name),
            watched: false,
        }
    }
}

const PALETTE: [(u8, u8, u8); 10] = [
    (0x7c, 0x3a, 0xed),
    (0x25, 0x63, 0xeb),
    (0x08, 0x91, 0xb2),
    (0x0d, 0x94, 0x88),
    (0x16, 0xa3, 0x4a),
    (0xd9, 0x77, 0x06),
    (0xea, 0x58, 0x0c),
    (0xe1, 0x1d, 0x48),
    (0xdb, 0x27, 0x77),
    (0x4f, 0x46, 0xe5),
];

/// A stable color per title for placeholders and banners.
pub fn tint_for(text: &str) -> Color {
    let hash = text
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let (r, g, b) = PALETTE[(hash % PALETTE.len() as u64) as usize];
    Color::from_rgb_u8(r, g, b)
}

pub fn chip_color(index: usize) -> Color {
    const CHIPS: [(u8, u8, u8); 6] = [
        (0xec, 0x48, 0x99),
        (0xf5, 0x9e, 0x0b),
        (0x22, 0xc5, 0x5e),
        (0x06, 0xb6, 0xd4),
        (0x8b, 0x5c, 0xf6),
        (0x3b, 0x82, 0xf6),
    ];
    let (r, g, b) = CHIPS[index % CHIPS.len()];
    Color::from_rgb_u8(r, g, b)
}

/// A row of cards whose posters load when the row is first shown.
pub struct CardsModel {
    items: Vec<CardItem>,
    notify: ModelNotify,
    this: Weak<CardsModel>,
}

impl CardsModel {
    pub fn new(items: Vec<CardItem>) -> Rc<Self> {
        Rc::new_cyclic(|this| CardsModel {
            items,
            notify: Default::default(),
            this: this.clone(),
        })
    }

    pub fn rc(items: Vec<CardItem>) -> ModelRc<Card> {
        ModelRc::from(Self::new(items) as Rc<dyn Model<Data = Card>>)
    }
}

impl Model for CardsModel {
    type Data = Card;

    fn row_count(&self) -> usize {
        self.items.len()
    }

    fn row_data(&self, row: usize) -> Option<Card> {
        let item = self.items.get(row)?;
        let poster = item.poster.as_deref().and_then(|url| {
            let this = self.this.clone();
            images::get(url, item.image_size(), move || {
                if let Some(model) = this.upgrade() {
                    model.notify.row_changed(row);
                }
            })
        });
        Some(item.to_card(poster))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// The poster grid: a virtualized list of rows, `columns` cards each.
pub struct GridModel {
    items: RefCell<Rc<Vec<CardItem>>>,
    columns: Cell<usize>,
    generation: Cell<u64>,
    notify: ModelNotify,
    this: Weak<GridModel>,
}

impl GridModel {
    pub fn new() -> Rc<Self> {
        Rc::new_cyclic(|this| GridModel {
            items: RefCell::new(Rc::new(Vec::new())),
            columns: Cell::new(4),
            generation: Cell::new(0),
            notify: Default::default(),
            this: this.clone(),
        })
    }

    pub fn set_items(&self, items: Vec<CardItem>) {
        *self.items.borrow_mut() = Rc::new(items);
        self.generation.set(self.generation.get() + 1);
        self.notify.reset();
    }

    pub fn set_columns(&self, columns: usize) {
        let columns = columns.max(1);
        if columns != self.columns.get() {
            self.columns.set(columns);
            self.generation.set(self.generation.get() + 1);
            self.notify.reset();
        }
    }
}

impl Model for GridModel {
    type Data = CardRow;

    fn row_count(&self) -> usize {
        self.items.borrow().len().div_ceil(self.columns.get())
    }

    fn row_data(&self, row: usize) -> Option<CardRow> {
        let items = self.items.borrow().clone();
        let columns = self.columns.get();
        let start = row * columns;
        if start >= items.len() {
            return None;
        }
        let generation = self.generation.get();
        let cards: Vec<Card> = items[start..(start + columns).min(items.len())]
            .iter()
            .map(|item| {
                let poster = item.poster.as_deref().and_then(|url| {
                    let this = self.this.clone();
                    images::get(url, item.image_size(), move || {
                        if let Some(model) = this.upgrade() {
                            if model.generation.get() == generation {
                                model.notify.row_changed(row);
                            }
                        }
                    })
                });
                item.to_card(poster)
            })
            .collect();
        Some(CardRow {
            cards: ModelRc::new(VecModel::from(cards)),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
