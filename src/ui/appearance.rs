//! Settings → Appearance (Pro): accent colours and poster size. Shared by all profiles.

use super::app::App;
use super::{AccentChoice, Store, Theme};
use crate::pro::Feature;
use slint::{Color, ComponentHandle, ModelRc, VecModel};

const ACCENT_KEY: &str = "theme_accent";
const POSTER_KEY: &str = "theme_poster";

/// Name and the two colours of the accent gradient.
const ACCENTS: &[(&str, u32, u32)] = &[
    ("Violet", 0x8b5cf6, 0x3b82f6),
    ("Ocean", 0x3b82f6, 0x06b6d4),
    ("Emerald", 0x10b981, 0x84cc16),
    ("Sunset", 0xf97316, 0xec4899),
    ("Rose", 0xf43f5e, 0xa855f7),
    ("Gold", 0xeab308, 0xf97316),
];

/// Poster size names and scale.
const POSTERS: &[(&str, f32)] = &[("Small", 0.82), ("Medium", 1.0), ("Large", 1.25)];
const DEFAULT_POSTER: usize = 1;

fn rgb(value: u32) -> Color {
    Color::from_rgb_u8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

impl App {
    /// Applies the saved look (or the default one without Pro).
    pub fn apply_appearance(&self) {
        let pro = self.pro.borrow().allows(Feature::Themes);
        let accent = self.db.get::<usize>(ACCENT_KEY).filter(|i| pro && *i < ACCENTS.len()).unwrap_or(0);
        let poster = self
            .db
            .get::<usize>(POSTER_KEY)
            .filter(|i| pro && *i < POSTERS.len())
            .unwrap_or(DEFAULT_POSTER);
        let ui = self.ui();
        let theme = ui.global::<Theme>();
        let (_, a, b) = ACCENTS[accent];
        theme.set_accent(rgb(a));
        theme.set_accent_2(rgb(b));
        theme.set_poster_scale(POSTERS[poster].1);

        let store = ui.global::<Store>();
        let choices: Vec<AccentChoice> = ACCENTS
            .iter()
            .map(|(name, a, b)| AccentChoice {
                name: (*name).into(),
                a: rgb(*a),
                b: rgb(*b),
            })
            .collect();
        store.set_appearance_accents(ModelRc::new(VecModel::from(choices)));
        store.set_appearance_posters(ModelRc::new(VecModel::from(
            POSTERS.iter().map(|(name, _)| (*name).into()).collect::<Vec<slint::SharedString>>(),
        )));
        store.set_appearance_accent(accent as i32);
        store.set_appearance_poster(poster as i32);
    }

    fn appearance_allowed(&self) -> bool {
        let allowed = self.pro.borrow().allows(Feature::Themes);
        if !allowed {
            self.toast(format!("{} are part of Xtream Pro (Settings › Xtream Pro).", Feature::Themes.name()), true);
        }
        allowed
    }

    pub fn set_accent(&self, index: usize) {
        if index < ACCENTS.len() && self.appearance_allowed() {
            self.db.save(ACCENT_KEY, &index);
            self.db.flush();
            self.apply_appearance();
        }
    }

    pub fn set_poster_size(&self, index: usize) {
        if index < POSTERS.len() && self.appearance_allowed() {
            self.db.save(POSTER_KEY, &index);
            self.db.flush();
            self.apply_appearance();
        }
    }
}
