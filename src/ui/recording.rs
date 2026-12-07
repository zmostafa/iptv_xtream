//! Recording live channels (Pro) from the TV guide into Downloads. A recording is a plain
//! download of the live stream that stops after a set time, so it uses one of the account's
//! connections while it runs.

use super::app::App;
use super::guide::clock;
use super::Store;
use crate::pro::Feature;
use chrono::Local;
use slint::ComponentHandle;
use std::rc::Rc;
use std::time::Duration;

/// Extra time after a programme's listed end, since channels rarely run on schedule.
const END_PADDING_SECS: i64 = 5 * 60;

/// Download ids for recordings: the top bit keeps them apart from stream and episode ids, the
/// rest is the start minute, so every recording gets its own file.
fn recording_id(now_secs: i64) -> u32 {
    0x8000_0000 | ((now_secs / 60) as u32 & 0x7FFF_FFFF)
}

/// How long to record for: `minutes`, or with `-1` until `programme_end` (plus padding).
fn recording_length(minutes: i32, now_secs: i64, programme_end: Option<i64>) -> Option<Duration> {
    let secs = match minutes {
        -1 => programme_end? + END_PADDING_SECS - now_secs,
        m => m as i64 * 60,
    };
    (secs > 0).then(|| Duration::from_secs(secs as u64))
}

impl App {
    pub fn guide_record_toggle(&self) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        if store.get_guide_record_open() {
            store.set_guide_record_open(false);
            return;
        }
        if !self.pro.borrow().allows(Feature::Recording) {
            self.toast(format!("{} is part of Xtream Pro (Settings › Xtream Pro).", Feature::Recording.name()), true);
            return;
        }
        let until = self
            .guide
            .borrow()
            .as_ref()
            .and_then(|g| g.live_programme())
            .map(|p| format!("Until {} ends ({})", p.title, clock(p.end)))
            .unwrap_or_default();
        store.set_guide_record_until(until.into());
        store.set_guide_record_open(true);
    }

    /// Starts recording the guide's channel for `minutes`, or `-1` for until the live programme ends.
    pub fn guide_record(self: &Rc<Self>, minutes: i32) {
        if !self.pro.borrow().allows(Feature::Recording) {
            self.toast(format!("{} is part of Xtream Pro (Settings › Xtream Pro).", Feature::Recording.name()), true);
            return;
        }
        let Some((stream, programme)) = self
            .guide
            .borrow()
            .as_ref()
            .map(|g| (g.stream.clone(), g.live_programme().cloned()))
        else {
            return;
        };
        let now = Local::now();
        let Some(length) = recording_length(minutes, now.timestamp(), programme.as_ref().map(|p| p.end)) else {
            self.toast("That programme has already ended.", true);
            return;
        };
        let what = match &programme {
            Some(p) if minutes == -1 && !p.title.is_empty() => format!(" · {}", p.title),
            _ => String::new(),
        };
        let title = format!("{}{what} · {}", stream.name, now.format("%-d %b %H.%M"));
        let url = self.api.borrow().live_url(&stream);
        self.downloads.record(recording_id(now.timestamp()), url, &title, length);
        self.ui().global::<Store>().set_guide_record_open(false);

        let single_connection = self.db.account_info().is_some_and(|a| a.max_connections == 1);
        let minutes = length.as_secs().div_ceil(60);
        self.toast(
            if single_connection {
                format!(
                    "Recording for {minutes} min. It uses your provider's only connection, so watching may not work until it ends."
                )
            } else {
                format!("Recording for {minutes} min. Find it in Downloads.")
            },
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_ids_are_apart_from_stream_ids() {
        let id = recording_id(1_796_000_000);
        assert!(id & 0x8000_0000 != 0);
        assert_ne!(recording_id(1_796_000_000), recording_id(1_796_000_060));
    }

    #[test]
    fn lengths() {
        assert_eq!(recording_length(30, 0, None), Some(Duration::from_secs(1800)));
        assert_eq!(recording_length(-1, 1000, None), None);
        assert_eq!(recording_length(-1, 1000, Some(1600)), Some(Duration::from_secs(600 + 300)));
        assert_eq!(recording_length(-1, 10_000, Some(1600)), None);
    }
}
