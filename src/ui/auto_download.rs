//! Settings → Automatic downloads (Pro), and the check after login.

use super::app::{episode_title, App};
use super::pro::now_secs;
use super::runtime;
use super::Store;
use crate::auto_download::{self as autodl, Settings};
use crate::models::series::{Series, SeriesInfo};
use crate::pro::Feature;
use slint::ComponentHandle;
use std::cell::Cell;
use std::rc::Rc;

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

impl App {
    fn auto_download_settings(&self) -> Settings {
        self.db.get(autodl::SETTINGS_KEY).unwrap_or_default()
    }

    pub fn show_auto_download(&self) {
        let settings = self.auto_download_settings();
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_autodl_enabled(settings.enabled);
        store.set_autodl_ahead(settings.ahead as i32);
        if store.get_autodl_status().is_empty() {
            store.set_autodl_status(
                "Keeps the next episodes of the series in My list downloaded, so they're ready offline. Checks \
                 after you open the app, at most every few hours."
                    .into(),
            );
        }
    }

    fn save_auto_download(&self, settings: Settings) -> bool {
        if !self.pro.borrow().allows(Feature::AutoDownload) {
            self.toast(format!("{} are part of Xtream Pro (Settings › Xtream Pro).", Feature::AutoDownload.name()), true);
            self.show_auto_download();
            return false;
        }
        self.db.save(autodl::SETTINGS_KEY, &settings);
        self.db.flush();
        self.show_auto_download();
        true
    }

    pub fn auto_download_toggle(self: &Rc<Self>, enabled: bool) {
        let settings = Settings {
            enabled,
            ..self.auto_download_settings()
        };
        if self.save_auto_download(settings) && enabled {
            self.auto_download_check(true);
        }
    }

    pub fn auto_download_set_ahead(&self, ahead: usize) {
        let settings = Settings {
            ahead: ahead.clamp(1, 5),
            ..self.auto_download_settings()
        };
        self.save_auto_download(settings);
    }

    /// Starts the downloads that are due. `manual` checks even if one ran recently.
    pub fn auto_download_check(self: &Rc<Self>, manual: bool) {
        let settings = self.auto_download_settings();
        if !settings.enabled || !self.pro.borrow().allows(Feature::AutoDownload) || RUNNING.get() {
            return;
        }
        let now = now_secs();
        if !manual && !autodl::due(self.db.get(autodl::CHECKED_KEY), now) {
            return;
        }
        let ui = self.ui();
        let store = ui.global::<Store>();
        let favorites = self.db.favorite_series();
        if favorites.is_empty() {
            store.set_autodl_status("Add series to My list (the heart on a series) and their next episodes download here.".into());
            return;
        }
        self.db.save(autodl::CHECKED_KEY, &now);
        RUNNING.set(true);
        store.set_autodl_busy(true);
        store.set_autodl_status(format!("Checking {} series…", favorites.len()).into());

        let api = self.api.borrow().clone();
        let profile = crate::profiles::active(&self.db);
        let app = self.clone();
        runtime::spawn(
            async move {
                let mut found: Vec<(SeriesInfo, Series)> = Vec::new();
                for info in favorites {
                    // One at a time: the client spaces requests out to stay under panel limits.
                    if let Ok(series) = api.series_info(info.series_id).await {
                        found.push((info, series));
                    }
                }
                found
            },
            move |found: Vec<(SeriesInfo, Series)>| {
                RUNNING.set(false);
                let ui = app.ui();
                let store = ui.global::<Store>();
                store.set_autodl_busy(false);
                if crate::profiles::active(&app.db) != profile {
                    return;
                }
                let started = app.start_next_episodes(&found, settings.ahead);
                let status = match started.as_slice() {
                    [] => "Checked just now: the next episodes are already downloaded.".to_string(),
                    [one] => format!("Downloading {one}."),
                    many => format!("Downloading {} episodes: {}.", many.len(), many.join(", ")),
                };
                store.set_autodl_status(status.into());
            },
        );
    }

    /// Returns the titles of the downloads it started.
    fn start_next_episodes(&self, found: &[(SeriesInfo, Series)], ahead: usize) -> Vec<String> {
        let api = self.api.borrow().clone();
        let mut started = Vec::new();
        for (info, series) in found {
            let next = autodl::next_episodes(
                series,
                ahead,
                |id| self.db.is_watched(id),
                |id| self.downloads.get(id).is_some() || self.db.get_download_path(id).is_some(),
            );
            for episode in next {
                if started.len() >= autodl::MAX_PER_CHECK {
                    return started;
                }
                let url = api.episode_url(&episode.id, &episode.container_extension);
                let title = format!("{} {}", info.name.trim(), episode_title("", episode).trim());
                self.downloads
                    .start(episode.numeric_id(), url, &title, &episode.container_extension);
                started.push(format!("{} S{:02}E{:02}", info.name.trim(), episode.season, episode.episode_num));
            }
        }
        started
    }
}
