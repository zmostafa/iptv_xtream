//! TV guide for one channel (Pro): what's on, the schedule by day, and catch-up playback of
//! archived programmes.

use super::app::{App, Route};
use super::images::{self, ImageSize};
use super::runtime;
use super::{GuideRow, Store};
use crate::models::epg::Programme;
use crate::models::LiveStream;
use crate::player::PlayRequest;
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

pub struct GuideState {
    pub stream: LiveStream,
    programmes: Vec<Programme>,
    days: Vec<NaiveDate>,
    day: usize,
    /// Indexes into `programmes` for the rows on screen.
    shown: Vec<usize>,
}

impl GuideState {
    pub fn live_programme(&self) -> Option<&Programme> {
        let now = now();
        self.programmes.iter().find(|p| p.is_live(now))
    }
}

fn local(ts: i64) -> Option<DateTime<Local>> {
    Local.timestamp_opt(ts, 0).single()
}

fn now() -> i64 {
    Local::now().timestamp()
}

pub fn clock(ts: i64) -> String {
    local(ts).map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (day - today).num_days() {
        0 => "Today".into(),
        -1 => "Yesterday".into(),
        1 => "Tomorrow".into(),
        _ => day.format("%a %-d %b").to_string(),
    }
}

impl App {
    pub fn open_guide(self: &Rc<Self>, stream: &LiveStream) {
        self.push(Route::Guide(stream.clone()));
    }

    pub fn show_guide(self: &Rc<Self>, stream: LiveStream) {
        let same = self
            .guide
            .borrow()
            .as_ref()
            .is_some_and(|g| g.stream.stream_id == stream.stream_id && !g.programmes.is_empty());
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_guide_title(stream.name.clone().into());
        store.set_guide_record_open(false);
        store.set_guide_favorite(self.db.is_favorite(crate::db::FavoriteKind::Live, stream.stream_id as i64));
        store.set_guide_logo(Default::default());
        if let Some(url) = stream.logo() {
            let weak = self.ui.clone();
            images::with(url, ImageSize::Logo, move |image| {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<Store>().set_guide_logo(image);
                }
            });
        }
        if same {
            self.render_guide();
            return;
        }
        store.set_guide_now("".into());
        store.set_guide_days(ModelRc::default());
        store.set_guide_rows(ModelRc::default());
        store.set_guide_note("".into());
        store.set_guide_loading(true);
        *self.guide.borrow_mut() = Some(GuideState {
            stream: stream.clone(),
            programmes: Vec::new(),
            days: Vec::new(),
            day: 0,
            shown: Vec::new(),
        });
        let api = self.api.borrow().clone();
        let app = self.clone();
        let id = stream.stream_id;
        runtime::spawn(async move { api.epg(id).await }, move |result| {
            let ui = app.ui();
            let store = ui.global::<Store>();
            store.set_guide_loading(false);
            let mut guide = app.guide.borrow_mut();
            let Some(state) = guide.as_mut().filter(|g| g.stream.stream_id == id) else {
                return;
            };
            match result {
                Ok(programmes) if programmes.is_empty() => {
                    store.set_guide_note("Your provider has no guide for this channel.".into());
                }
                Ok(programmes) => {
                    let mut days: Vec<NaiveDate> =
                        programmes.iter().filter_map(|p| local(p.start)).map(|t| t.date_naive()).collect();
                    days.dedup();
                    let today = Local::now().date_naive();
                    state.day = days.iter().position(|d| *d == today).unwrap_or(days.len().saturating_sub(1));
                    state.days = days;
                    state.programmes = programmes;
                    drop(guide);
                    app.render_guide();
                }
                Err(err) => store.set_guide_note(format!("Could not load the guide: {err}").into()),
            }
        });
    }

    fn render_guide(&self) {
        let guide = self.guide.borrow();
        let Some(state) = guide.as_ref() else {
            return;
        };
        let now = now();
        let today = Local::now().date_naive();
        let day = state.days.get(state.day).copied();
        let shown: Vec<usize> = state
            .programmes
            .iter()
            .enumerate()
            .filter(|(_, p)| local(p.start).map(|t| t.date_naive()) == day)
            .map(|(i, _)| i)
            .collect();
        let rows: Vec<GuideRow> = shown
            .iter()
            .map(|&i| {
                let p = &state.programmes[i];
                let live = p.is_live(now);
                let finished = p.end <= now;
                GuideRow {
                    time: format!("{} – {}", clock(p.start), clock(p.end)).into(),
                    title: SharedString::from(if p.title.is_empty() { "No title" } else { p.title.as_str() }),
                    description: p.description.replace('\n', " ").into(),
                    state: if live { 1 } else if finished { 0 } else { 2 },
                    can_play: live || (finished && p.has_archive),
                    progress: if live { (now - p.start) as f32 / (p.end - p.start).max(1) as f32 } else { 0.0 },
                }
            })
            .collect();
        let scroll = shown
            .iter()
            .position(|&i| state.programmes[i].end > now)
            .unwrap_or(0) as i32;
        let now_text = state
            .programmes
            .iter()
            .position(|p| p.is_live(now))
            .map(|i| {
                let current = &state.programmes[i];
                let mut text = format!("Now: {} (until {})", current.title, clock(current.end));
                if let Some(next) = state.programmes.get(i + 1) {
                    text.push_str(&format!("  ·  Next: {}", next.title));
                }
                text
            })
            .unwrap_or_default();
        let days: Vec<SharedString> = state.days.iter().map(|d| day_label(*d, today).into()).collect();
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_guide_now(now_text.into());
        store.set_guide_days(ModelRc::new(VecModel::from(days)));
        store.set_guide_day_index(state.day as i32);
        store.set_guide_rows(ModelRc::new(VecModel::from(rows)));
        store.set_guide_scroll_index(-1);
        // After the new rows are laid out; scrolling earlier is clamped to the old content height.
        let weak = self.ui.clone();
        slint::Timer::single_shot(std::time::Duration::from_millis(120), move || {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Store>().set_guide_scroll_index(scroll);
            }
        });
        drop(guide);
        if let Some(state) = self.guide.borrow_mut().as_mut() {
            state.shown = shown;
        }
    }

    pub fn guide_select_day(&self, index: usize) {
        if let Some(state) = self.guide.borrow_mut().as_mut() {
            if index < state.days.len() {
                state.day = index;
            }
        }
        self.render_guide();
    }

    pub fn guide_toggle_favorite(&self) {
        let stream = self.guide.borrow().as_ref().map(|g| g.stream.clone());
        if let Some(stream) = stream {
            let category = stream.category_id.clone().unwrap_or_default();
            let favorite = self
                .db
                .toggle_favorite(crate::db::FavoriteKind::Live, &category, stream.stream_id as i64);
            self.ui().global::<Store>().set_guide_favorite(favorite);
        }
    }

    pub fn guide_multiview(self: &Rc<Self>) {
        let stream = self.guide.borrow().as_ref().map(|g| g.stream.clone());
        self.play_multiview(stream);
    }

    pub fn guide_watch_live(self: &Rc<Self>) {
        let stream = self.guide.borrow().as_ref().map(|g| g.stream.clone());
        if let Some(stream) = stream {
            self.play_live(&stream);
        }
    }

    pub fn guide_play(self: &Rc<Self>, index: usize) {
        let (stream, programme) = {
            let guide = self.guide.borrow();
            let Some(state) = guide.as_ref() else {
                return;
            };
            let Some(programme) = state.shown.get(index).and_then(|&i| state.programmes.get(i)) else {
                return;
            };
            (state.stream.clone(), programme.clone())
        };
        if programme.is_live(now()) {
            self.play_live(&stream);
            return;
        }
        match self.api.borrow().catchup_url(stream.stream_id, &programme) {
            Some(url) => {
                let title = format!("{} · {}", stream.name, programme.title);
                self.play(PlayRequest::single(title, url, None, false));
            }
            None => self.toast("This programme can't be replayed.", true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_labels() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(today.pred_opt().unwrap(), today), "Yesterday");
        assert_eq!(day_label(today.succ_opt().unwrap(), today), "Tomorrow");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), today), "Tue 1 Dec");
    }
}
