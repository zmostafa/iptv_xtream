//! Multi-view (Pro): two to four favourite live channels at once. Tapping a tile gives it the
//! sound. Each channel is its own stream, so it uses one of the account's connections.

use super::app::App;
use super::Store;
use crate::models::live::LiveStream;
use crate::player::{PlayItem, PlayRequest, MULTIVIEW_MAX};
use crate::pro::Feature;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

/// `first`, then the favourite channels, without repeats.
fn pick_channels(first: Option<LiveStream>, favorites: Vec<LiveStream>, limit: usize) -> Vec<LiveStream> {
    let mut channels: Vec<LiveStream> = Vec::new();
    for channel in first.into_iter().chain(favorites) {
        if channels.len() < limit && !channels.iter().any(|c| c.stream_id == channel.stream_id) {
            channels.push(channel);
        }
    }
    channels
}

impl App {
    pub fn play_multiview(self: &Rc<Self>, first: Option<LiveStream>) {
        if !self.pro.borrow().allows(Feature::MultiView) {
            self.toast(format!("{} is part of Xtream Pro (Settings › Xtream Pro).", Feature::MultiView.name()), true);
            return;
        }
        let connections = self
            .db
            .account_info()
            .map(|a| a.max_connections as usize)
            .filter(|n| *n > 0)
            .unwrap_or(MULTIVIEW_MAX);
        if connections < 2 {
            self.toast(
                "Your provider allows one connection at a time, and multi-view needs one per channel.",
                true,
            );
            return;
        }
        let channels = pick_channels(first, self.db.favorite_live_streams(), connections.min(MULTIVIEW_MAX));
        if channels.len() < 2 {
            self.toast(
                "Add two or more channels to My list (the heart in a channel's TV guide) to watch them side by side.",
                true,
            );
            return;
        }
        let api = self.api.borrow().clone();
        let items = channels
            .iter()
            .map(|c| PlayItem {
                url: api.live_url(c),
                title: c.name.trim().to_string(),
                watch_id: None,
                resume: 0.0,
                thumbnail: String::new(),
                headers: Vec::new(),
            })
            .collect();
        let names: Vec<SharedString> = channels.iter().map(|c| c.name.trim().into()).collect();
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_player_multiview_names(ModelRc::new(VecModel::from(names)));
        store.set_player_multiview_audio(0);
        self.play(PlayRequest {
            title: format!("Multi-view · {} channels", channels.len()),
            items,
            start: 0,
            live: true,
            multiview: true,
            artwork: Default::default(),
        });
    }

    pub fn multiview_select(&self, index: usize) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let tiles = slint::Model::row_count(&store.get_player_multiview_names());
        if index < tiles {
            store.set_player_multiview_audio(index as i32);
            self.player.set_multiview_audio(tiles, index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(id: u32) -> LiveStream {
        LiveStream {
            stream_id: id,
            ..Default::default()
        }
    }

    #[test]
    fn the_current_channel_comes_first_without_repeats() {
        let picked = pick_channels(Some(channel(3)), vec![channel(1), channel(3), channel(2), channel(4)], 3);
        let ids: Vec<u32> = picked.iter().map(|c| c.stream_id).collect();
        assert_eq!(ids, [3, 1, 2]);
    }
}
