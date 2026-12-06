#[cfg(feature = "embedded-player")]
pub mod embedded;
mod external;
#[cfg(target_os = "ios")]
pub mod native;

pub use external::ExternalPlayer;

#[derive(Clone, Debug)]
pub struct PlayItem {
    pub url: String,
    pub title: String,
    /// Stream/episode id marked as watched once this item starts playing.
    pub watch_id: Option<u32>,
    /// Seconds to resume from (0 = start), filled in from saved positions before playing.
    pub resume: f64,
}

#[derive(Clone, Debug)]
pub struct PlayRequest {
    pub title: String,
    pub items: Vec<PlayItem>,
    pub start: usize,
    /// Live streams have no duration, seeking or resume position.
    pub live: bool,
}

impl PlayRequest {
    pub fn single(title: impl Into<String>, url: impl Into<String>, watch_id: Option<u32>, live: bool) -> Self {
        let title = title.into();
        PlayRequest {
            items: vec![PlayItem {
                url: url.into(),
                title: title.clone(),
                watch_id,
                resume: 0.0,
            }],
            title,
            start: 0,
            live,
        }
    }

    pub fn current_item(&self, playlist_pos: i64) -> Option<&PlayItem> {
        usize::try_from(playlist_pos).ok().and_then(|i| self.items.get(i))
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlaybackStatus {
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub buffering: bool,
    pub volume: f64,
    pub muted: bool,
    pub playlist_pos: i64,
    pub playlist_count: i64,
    pub has_video: bool,
    /// The last item played to its end.
    pub finished: bool,
}

pub fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}
