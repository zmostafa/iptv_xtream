#[cfg(feature = "embedded-player")]
pub mod embedded;
mod external;
/// The platform's own player (iOS and Android); see the module for what each one does.
#[cfg(any(target_os = "ios", target_os = "android"))]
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
    /// Episode thumbnail URL shown on the "up next" card (empty when unknown).
    pub thumbnail: String,
    /// Optional HTTP request headers (e.g. Stremio `behaviorHints.proxyHeaders.request`).
    pub headers: Vec<(String, String)>,
}

/// What the player shows while a video opens or buffers: the title's backdrop, dimmed, with its
/// cover and logo/title in the middle. URLs; empty when unknown.
#[derive(Clone, Debug, Default)]
pub struct Artwork {
    pub backdrop: String,
    pub poster: String,
    pub logo: String,
}

#[derive(Clone, Debug)]
pub struct PlayRequest {
    pub title: String,
    pub items: Vec<PlayItem>,
    pub start: usize,
    /// Live streams have no duration, seeking or resume position.
    pub live: bool,
    /// Live channels shown side by side (2 to 4 items) instead of one after another.
    pub multiview: bool,
    pub artwork: Artwork,
}

/// Most channels shown at once in multi-view.
pub const MULTIVIEW_MAX: usize = 4;

/// Strict FFmpeg/libavformat protocol allowlist: only direct HTTP(S)/HLS and local offline files.
/// Blocks UDP, RTP, RTMP, FTP, magnet, BitTorrent, and any P2P/exotic transport even inside
/// remote M3U8 playlists or HTTP redirects.
pub const FFMPEG_PROTOCOL_WHITELIST: &str = "file,http,https,tcp,tls,crypto,data,hls,applehttp,subfile";

/// Returns `true` only for direct public/LAN `http://` or `https://` URLs with no P2P/torrent
/// scheme, no `.torrent` payload, and no loopback host (which could trigger a local torrent
/// streaming daemon such as Stremio's `127.0.0.1:11470` or TorrServer).
pub fn is_safe_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://").or_else(|| trimmed.strip_prefix("HTTPS://")) {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://").or_else(|| trimmed.strip_prefix("HTTP://")) {
        r
    } else {
        // Case-insensitive fallback for mixed-case schemes like "Https://".
        let Some((scheme, r)) = trimmed.split_once("://") else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return false;
        }
        r
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(ipv6) = host_port.strip_prefix('[') {
        ipv6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();

    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host == "0.0.0.0"
        || host == "::1"
        || host == "::"
        || host.starts_with("127.")
    {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("magnet:") || lower.contains("xt=urn:btih") || lower.contains("xt=urn:btmh") {
        return false;
    }

    let path = rest.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if path.ends_with(".torrent") {
        return false;
    }

    true
}

/// Returns `true` for safe HTTP(S) stream URLs or local downloaded media file paths (never P2P,
/// magnet, `.torrent`, or loopback torrent proxies).
pub fn is_safe_playback_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    if is_safe_http_url(trimmed) {
        return true;
    }
    // Local offline download: must be an absolute filesystem path, never a URI scheme or `.torrent`.
    !trimmed.contains("://")
        && !trimmed.to_ascii_lowercase().starts_with("magnet:")
        && !trimmed.to_ascii_lowercase().ends_with(".torrent")
        && std::path::Path::new(trimmed).is_absolute()
}

/// The mpv filter graph that tiles `tiles` videos (the file plus external files) into one
/// picture, with the sound of tile `audio`. Two tiles sit side by side, three or four in a 2×2
/// grid. Each step is its own labelled chain: mpv's option parser doesn't accept commas here.
pub fn multiview_graph(tiles: usize, audio: usize) -> String {
    let tiles = tiles.clamp(2, MULTIVIEW_MAX);
    let mut graph = String::new();
    for i in 1..=tiles {
        graph += &format!(
            "[vid{i}]scale=960:540:force_original_aspect_ratio=decrease[s{i}];\
             [s{i}]pad=960:540:-1:-1[p{i}];[p{i}]setsar=1[v{i}];"
        );
    }
    let layout = ["0_0", "960_0", "0_540", "960_540"][..tiles].join("|");
    let inputs: String = (1..=tiles).map(|i| format!("[v{i}]")).collect();
    graph += &format!("{inputs}xstack=inputs={tiles}:layout={layout}:fill=black[vo];");
    graph += &format!("[aid{}]anull[ao]", audio.min(tiles - 1) + 1);
    graph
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
                thumbnail: String::new(),
                headers: Vec::new(),
            }],
            title,
            start: 0,
            live,
            multiview: false,
            artwork: Artwork::default(),
        }
    }

    pub fn current_item(&self, playlist_pos: i64) -> Option<&PlayItem> {
        usize::try_from(playlist_pos).ok().and_then(|i| self.items.get(i))
    }

    /// The name of the item at `playlist_pos` in the "up next" card.
    pub fn up_next_label(&self, playlist_pos: i64) -> String {
        let label = self.episode_label(playlist_pos);
        if !label.is_empty() {
            return label;
        }
        self.current_item(playlist_pos)
            .map(|item| item.title.trim().to_string())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Next episode".to_string())
    }

    /// The line shown under the title on the loading screen: the episode ("S01E04 · Title").
    /// Empty for movies and channels, whose item is named like the request.
    pub fn episode_label(&self, playlist_pos: i64) -> String {
        match self.current_item(playlist_pos) {
            Some(item) if !self.live && !self.multiview && item.title.trim() != self.title.trim() => {
                item.title.trim().to_string()
            }
            _ => String::new(),
        }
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
    /// Playback error reported by the player when a stream fails to open or decode.
    pub error: Option<String>,
}

/// Settings key of the "up next" lead time (seconds before the end; 0 turns the card off).
pub const UP_NEXT_KEY: &str = "up_next_seconds";
pub const UP_NEXT_DEFAULT: u32 = 10;
pub const UP_NEXT_MAX: u32 = 60;
static UP_NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(UP_NEXT_DEFAULT);

/// Seconds before the end of an episode when the "up next" card appears (0: never).
pub fn up_next_seconds() -> u32 {
    UP_NEXT.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_up_next_seconds(seconds: u32) {
    UP_NEXT.store(seconds.min(UP_NEXT_MAX), std::sync::atomic::Ordering::Relaxed);
}

/// The seconds left when the "up next" card should show, if it should: within `lead` seconds of
/// the end. Items shorter than twice the lead never show it.
pub fn up_next_remaining(position: f64, duration: f64, lead: u32) -> Option<f64> {
    let lead = lead as f64;
    if lead <= 0.0 || duration <= lead * 2.0 {
        return None;
    }
    let remaining = duration - position;
    (remaining > 0.0 && remaining <= lead).then_some(remaining)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_next_card_timing() {
        // 10 s lead on a 25 min episode: the card shows for the last 10 seconds only.
        assert_eq!(up_next_remaining(1000.0, 1500.0, 10), None);
        assert_eq!(up_next_remaining(1489.0, 1500.0, 10), None);
        assert_eq!(up_next_remaining(1490.0, 1500.0, 10), Some(10.0));
        assert_eq!(up_next_remaining(1495.0, 1500.0, 10), Some(5.0));
        assert_eq!(up_next_remaining(1500.0, 1500.0, 10), None);
        // Off, and clips too short for a card.
        assert_eq!(up_next_remaining(1495.0, 1500.0, 0), None);
        assert_eq!(up_next_remaining(15.0, 20.0, 10), None);
        // The setting is capped.
        set_up_next_seconds(500);
        assert_eq!(up_next_seconds(), UP_NEXT_MAX);
        set_up_next_seconds(UP_NEXT_DEFAULT);
    }

    #[test]
    fn episode_labels() {
        let movie = PlayRequest::single("Heat", "http://x/1.mkv", Some(1), false);
        assert_eq!(movie.episode_label(0), "");
        let mut series = PlayRequest::single("Friends", "http://x/1.mkv", Some(1), false);
        series.items[0].title = "S01E04 · The One with George Stephanopoulos".into();
        series.items.push(PlayItem {
            url: "http://x/2.mkv".into(),
            title: "S01E05 · The One with the East German Laundry Detergent".into(),
            watch_id: Some(2),
            resume: 0.0,
            thumbnail: String::new(),
            headers: Vec::new(),
        });
        assert_eq!(series.episode_label(0), "S01E04 · The One with George Stephanopoulos");
        assert_eq!(series.episode_label(1), "S01E05 · The One with the East German Laundry Detergent");
        assert_eq!(series.episode_label(9), "");
        series.live = true;
        assert_eq!(series.episode_label(0), "");
    }

    #[test]
    fn multiview_graphs() {
        let two = multiview_graph(2, 1);
        assert!(two.contains("[v1][v2]xstack=inputs=2:layout=0_0|960_0:fill=black[vo]"));
        assert!(two.ends_with("[aid2]anull[ao]"));
        assert!(!two.contains(','));
        let four = multiview_graph(9, 7);
        assert!(four.contains("inputs=4:layout=0_0|960_0|0_540|960_540"));
        assert!(four.ends_with("[aid4]anull[ao]"));
    }

    #[test]
    fn blocks_p2p_and_torrent_urls() {
        // Safe direct HTTP(S) streams (including debrid resolvers whose domain mentions torrentio)
        assert!(is_safe_http_url("https://torrentio.strem.fun/resolve/realdebrid/KEY/abc/0/movie.mkv"));
        assert!(is_safe_http_url("http://provider.example:8080/live/u/p/123.ts"));
        assert!(is_safe_http_url("https://cdn.example.com/stream.m3u8?token=xyz"));

        // Blocked P2P / torrent / non-HTTP(S) / local torrent daemon URLs
        assert!(!is_safe_http_url("magnet:?xt=urn:btih:0123456789abcdef"));
        assert!(!is_safe_http_url("bittorrent://example.com/file"));
        assert!(!is_safe_http_url("acestream://1234567890"));
        assert!(!is_safe_http_url("udp://tracker.opentrackr.org:1337/announce"));
        assert!(!is_safe_http_url("ws://tracker.example.com"));
        assert!(!is_safe_http_url("https://example.com/movie.torrent"));
        assert!(!is_safe_http_url("https://example.com/movie.torrent?dl=1"));
        assert!(!is_safe_http_url("https://example.com/play?xt=urn:btih:deadbeef"));
        assert!(!is_safe_http_url("http://127.0.0.1:11470/abcdef/0"));
        assert!(!is_safe_http_url("http://localhost:8090/stream/movie.mkv"));
        assert!(!is_safe_http_url("http://[::1]:11470/abcdef/0"));
        assert!(!is_safe_http_url("http://0.0.0.0:11470/abcdef/0"));

        // Playback targets allow local offline downloads, but still block .torrent and magnet
        assert!(is_safe_playback_target("/data/user/0/com.ziadmostafa.xtream/files/movie.mkv"));
        assert!(!is_safe_playback_target("/tmp/movie.torrent"));
        assert!(!is_safe_playback_target("magnet:?xt=urn:btih:0123456789abcdef"));
        assert!(!is_safe_playback_target("http://127.0.0.1:11470/abcdef/0"));
    }
}
