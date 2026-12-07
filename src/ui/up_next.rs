//! Settings → Next episode: how long before the end of an episode the next one's card shows.

use super::app::App;
use super::Store;
use crate::player::{self, UP_NEXT_KEY};
use slint::ComponentHandle;

impl App {
    pub fn show_up_next(&self) {
        let ui = self.ui();
        ui.global::<Store>().set_up_next_seconds(player::up_next_seconds() as i32);
    }

    pub fn up_next_set(&self, seconds: u32) {
        let seconds = seconds.min(player::UP_NEXT_MAX);
        player::set_up_next_seconds(seconds);
        self.db.save(UP_NEXT_KEY, &seconds);
        self.db.flush();
        self.show_up_next();
    }
}
