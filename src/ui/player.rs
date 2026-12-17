//! Playback: libmpv inside the window when available, an external `mpv` process otherwise.
//!
//! The embedded player renders each frame into an OpenGL texture from Slint's rendering
//! notifier (FemtoVG renderer, GL context current) and the texture is shown as an `Image`
//! under the Slint controls. Android uses the same path. iOS hands the video to VLCKit.

use super::AppWindow;
use crate::db::Database;
use crate::player::{ExternalPlayer, PlayRequest};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::Instant;

#[cfg(feature = "embedded-player")]
use super::Store;
#[cfg(feature = "embedded-player")]
use crate::player::embedded::EmbeddedPlayer;
#[cfg(feature = "embedded-player")]
use crate::player::format_time;
#[cfg(feature = "embedded-player")]
use slint::ComponentHandle;
#[cfg(feature = "embedded-player")]
use std::rc::Rc;
#[cfg(feature = "embedded-player")]
use std::sync::Arc;
#[cfg(feature = "embedded-player")]
use std::time::Duration;

/// Player controls forwarded to the embedded player; no-ops without it.
macro_rules! controls {
    ($($name:ident($($arg:ident: $ty:ty),*)),* $(,)?) => {
        $(
            pub fn $name(&self $(, $arg: $ty)*) {
                #[cfg(feature = "embedded-player")]
                self.with_embedded(|p| p.$name($($arg),*));
                #[cfg(not(feature = "embedded-player"))]
                let _ = ($($arg,)*);
            }
        )*
    };
}

pub enum Started {
    #[cfg_attr(any(not(feature = "embedded-player"), target_os = "ios"), allow(dead_code))]
    Embedded,
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    External,
    /// The platform's own player (VLCKit on iOS) shows the video; there is no Slint page for it.
    #[cfg(target_os = "ios")]
    Native,
}

/// Live streams that stop are reopened, waiting longer each time; the panel counts every
/// attempt as a request.
#[cfg(feature = "embedded-player")]
const MAX_RELOADS: u32 = 4;

#[cfg(feature = "embedded-player")]
struct Embedded {
    player: Arc<EmbeddedPlayer>,
    pending: RefCell<Option<PlayRequest>>,
    gl: RefCell<Option<glow::Context>>,
    texture: Cell<Option<(u32, i32, i32)>>,
    active: Cell<bool>,
    error: RefCell<Option<String>>,
}

// The reload and position fields only drive desktop playback; iOS and Android hand off to their own player.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub struct Player {
    external: RefCell<ExternalPlayer>,
    #[cfg(feature = "embedded-player")]
    embedded: Option<Rc<Embedded>>,
    request: RefCell<Option<PlayRequest>>,
    watched_pos: Cell<i64>,
    /// Synced position to seek to once the item starts (mpv resumes local ones by itself).
    pending_seek: Cell<Option<f64>>,
    saved_at: Cell<Option<Instant>>,
    reloads: Cell<u32>,
    reload_at: Cell<Option<Instant>>,
    night_mode: Cell<bool>,
    dialogue_boost: Cell<bool>,
    skip_target: Cell<Option<f64>>,
}

impl Player {
    pub fn new(ui: &AppWindow, data_dir: &Path) -> Self {
        let _ = (std::fs::create_dir_all(data_dir), ui);
        Player {
            external: RefCell::new(ExternalPlayer::new(data_dir)),
            #[cfg(feature = "embedded-player")]
            embedded: Self::create_embedded(ui, data_dir),
            request: RefCell::new(None),
            watched_pos: Cell::new(-1),
            pending_seek: Cell::new(None),
            saved_at: Cell::new(None),
            reloads: Cell::new(0),
            reload_at: Cell::new(None),
            night_mode: Cell::new(false),
            dialogue_boost: Cell::new(false),
            skip_target: Cell::new(None),
        }
    }

    #[cfg(feature = "embedded-player")]
    fn create_embedded(ui: &AppWindow, data_dir: &Path) -> Option<Rc<Embedded>> {
        use slint::{BorrowedOpenGLTextureBuilder, BorrowedOpenGLTextureOrigin, GraphicsAPI, RenderingState};
        use std::sync::atomic::{AtomicBool, Ordering};

        let weak = ui.as_weak();
        let scheduled = Arc::new(AtomicBool::new(false));
        let repaint = move || {
            if scheduled.swap(true, Ordering::AcqRel) {
                return;
            }
            let weak = weak.clone();
            let scheduled = scheduled.clone();
            let _ = slint::invoke_from_event_loop(move || {
                scheduled.store(false, Ordering::Release);
                if let Some(ui) = weak.upgrade() {
                    ui.window().request_redraw();
                }
            });
        };
        let player = match EmbeddedPlayer::new(&data_dir.join("watch_later"), repaint) {
            Ok(player) => {
                let player = Arc::new(player);
                // libmpv is loaded now, so FFmpeg's hardware decoder can get the JavaVM, and the
                // native Android HDR SurfaceView can attach directly to libmpv.
                #[cfg(target_os = "android")]
                {
                    crate::android::register_ffmpeg_java_vm();
                    let p = player.clone();
                    crate::android::set_surface_callback(Arc::new(move |ev| match ev {
                        crate::android::SurfaceEvent::Created(wid) => p.attach_android_surface(wid),
                        crate::android::SurfaceEvent::Changed(w, h) => p.resize_android_surface(w, h),
                        crate::android::SurfaceEvent::Destroyed => p.detach_android_surface(),
                    }));
                }
                player
            }
            Err(err) => {
                log::error!("[PLAYER] {err}");
                return None;
            }
        };
        let embedded = Rc::new(Embedded {
            player,
            pending: RefCell::new(None),
            gl: RefCell::new(None),
            texture: Cell::new(None),
            active: Cell::new(false),
            error: RefCell::new(None),
        });

        let state = embedded.clone();
        let weak = ui.as_weak();
        let result = ui.window().set_rendering_notifier(move |rendering, api| match rendering {
            RenderingState::RenderingSetup => {
                #[cfg(not(target_os = "android"))]
                if let GraphicsAPI::NativeOpenGL { get_proc_address } = api {
                    let gl = unsafe { glow::Context::from_loader_function_cstr(|name| get_proc_address(name)) };
                    if let Err(err) = unsafe { state.player.init_gl(*get_proc_address) } {
                        log::error!("[PLAYER] {err}");
                        *state.error.borrow_mut() = Some(err);
                    }
                    unsafe {
                        use glow::HasContext;
                        for _ in 0..16 {
                            if gl.get_error() == glow::NO_ERROR {
                                break;
                            }
                        }
                    }
                    *state.gl.borrow_mut() = Some(gl);
                }
                #[cfg(target_os = "android")]
                let _ = api;
            }
            RenderingState::BeforeRendering => {
                #[cfg(not(target_os = "android"))]
                {
                    if !state.active.get() {
                        return;
                    }
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    let gl = state.gl.borrow();
                    let Some(gl) = gl.as_ref() else {
                        return;
                    };
                    if let Some(request) = state.pending.borrow_mut().take() {
                        state.player.play(&request);
                    }
                    let size = ui.window().size();
                    let surface = unsafe { state.player.render(gl, size.width as i32, size.height as i32) };
                    if let Some(surface) = surface {
                        let current = (surface.texture.0.get(), surface.width, surface.height);
                        if state.texture.get() != Some(current) {
                            state.texture.set(Some(current));
                            let image = unsafe {
                                BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(
                                    surface.texture.0,
                                    (surface.width as u32, surface.height as u32).into(),
                                )
                            }
                            .origin(BorrowedOpenGLTextureOrigin::BottomLeft)
                            .build();
                            ui.global::<Store>().set_video_frame(image);
                        }
                    }
                }
            }
            RenderingState::RenderingTeardown => {
                #[cfg(target_os = "android")]
                if state.active.replace(false) {
                    state.pending.borrow_mut().take();
                    state.player.stop();
                    let _ = crate::android::set_video_surface_visible(false);
                    let _ = crate::android::set_screen_awake(false);
                    let weak_ui = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_ui.upgrade() {
                            let store = ui.global::<Store>();
                            if store.get_page() == super::Page::Player {
                                store.invoke_back();
                            }
                        }
                    });
                }
                if let Some(gl) = state.gl.borrow_mut().take() {
                    unsafe { state.player.destroy_gl(&gl) };
                }
                state.texture.set(None);
            }
            _ => {}
        });
        if let Err(err) = result {
            log::error!("[PLAYER] The renderer has no OpenGL access ({err:?}); using the external player");
            return None;
        }
        Some(embedded)
    }

    /// Saves where the embedded player is, before it stops.
    pub fn save_position(&self, db: &Database) {
        #[cfg(feature = "embedded-player")]
        if let Some(embedded) = &self.embedded {
            if !embedded.active.get() {
                return;
            }
            let status = embedded.player.status();
            let request = self.request.borrow();
            if let Some(request) = request.as_ref().filter(|r| !r.live && status.duration > 0.0) {
                if let Some(id) = request.current_item(status.playlist_pos).and_then(|i| i.watch_id) {
                    db.save_resume(id, status.position, status.duration);
                }
            }
        }
        let _ = db;
    }

    pub fn set_multiview_audio(&self, tiles: usize, audio: usize) {
        #[cfg(feature = "embedded-player")]
        if let Some(embedded) = &self.embedded {
            embedded.player.set_multiview_audio(tiles, audio);
        }
        let _ = (tiles, audio);
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub fn current_request(&self) -> Option<PlayRequest> {
        self.request.borrow().clone()
    }

    pub fn has_embedded(&self) -> bool {
        #[cfg(feature = "embedded-player")]
        {
            self.embedded.as_ref().is_some_and(|e| e.error.borrow().is_none())
        }
        #[cfg(not(feature = "embedded-player"))]
        false
    }

    pub fn play(&self, ui: &AppWindow, request: PlayRequest, prefer_external: bool) -> Result<Started, String> {
        if request.items.iter().any(|item| !crate::player::is_safe_playback_target(&item.url)) {
            log::warn!("[PLAYER] Blocked unsafe or P2P/torrent playback URL");
            return Err("Blocked unsafe or P2P/torrent stream URL.".into());
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (ui, prefer_external);
            crate::player::native::play(&request)?;
            *self.request.borrow_mut() = Some(request);
            Ok(Started::Native)
        }
        #[cfg(not(target_os = "ios"))]
        self.play_local(ui, request, prefer_external)
    }

    /// Desktop and Android: the embedded libmpv player, or an external `mpv` on desktop.
    #[cfg(not(target_os = "ios"))]
    fn play_local(&self, ui: &AppWindow, request: PlayRequest, prefer_external: bool) -> Result<Started, String> {
        self.watched_pos.set(-1);
        self.pending_seek.set(request.items.get(request.start).map(|i| i.resume).filter(|r| *r > 0.0));
        self.reloads.set(0);
        self.reload_at.set(None);
        // Android has no external mpv, so it always plays in the window.
        #[cfg(feature = "embedded-player")]
        if (!prefer_external || cfg!(target_os = "android")) && self.has_embedded() {
            if let Some(embedded) = &self.embedded {
                self.external.borrow_mut().stop();
                embedded.active.set(true);
                #[cfg(target_os = "android")]
                {
                    crate::android::set_player_active(true);
                    if let Err(err) = crate::android::set_screen_awake(true) {
                        log::warn!("[PLAYER] could not keep the screen on: {err}");
                    }
                    let _ = crate::android::set_video_surface_visible(true);
                    embedded.player.play_on_android_surface(&request);
                }
                #[cfg(not(target_os = "android"))]
                {
                    *embedded.pending.borrow_mut() = Some(request.clone());
                }
                *self.request.borrow_mut() = Some(request);
                let store = ui.global::<Store>();
                store.set_player_error("".into());
                store.set_player_sub_text("".into());
                store.set_player_skip_label("".into());
                store.set_player_sub_delay_text("0.00s".into());
                let plot = store.get_details().plot;
                store.set_player_plot(plot);
                store.set_player_buffering(true);
                self.skip_target.set(None);
                ui.window().request_redraw();
                return Ok(Started::Embedded);
            }
        }
        if request.multiview {
            return Err("Multi-view needs the built-in player.".into());
        }
        let _ = (ui, prefer_external);
        self.external.borrow_mut().play(&request)?;
        *self.request.borrow_mut() = Some(request);
        Ok(Started::External)
    }

    pub fn stop(&self) {
        #[cfg(target_os = "ios")]
        if self.request.borrow().is_some() {
            crate::player::native::stop();
        }
        #[cfg(feature = "embedded-player")]
        if let Some(embedded) = &self.embedded {
            if embedded.active.replace(false) {
                embedded.pending.borrow_mut().take();
                embedded.player.stop();
                #[cfg(target_os = "android")]
                {
                    crate::android::set_player_active(false);
                    let _ = crate::android::set_video_surface_visible(false);
                    if let Err(err) = crate::android::set_screen_awake(false) {
                        log::warn!("[PLAYER] could not let the screen sleep: {err}");
                    }
                }
            }
        }
        self.reload_at.set(None);
    }

    pub fn stop_external(&self) {
        self.external.borrow_mut().stop();
    }

    pub fn shutdown(&self) {
        self.stop();
        self.stop_external();
    }

    /// Refreshes the controls, marks items watched and reopens dropped live streams.
    /// Called a few times a second while the player page is shown.
    pub fn poll(&self, ui: &AppWindow, db: &Database) {
        #[cfg(feature = "embedded-player")]
        if let Some(embedded) = &self.embedded {
            if !embedded.active.get() {
                return;
            }
            let status = embedded.player.status();
            let request = self.request.borrow();
            let store = ui.global::<Store>();
            store.set_player_paused(status.paused);
            if let Some(err) = status.error {
                store.set_player_error(err.into());
                store.set_player_buffering(false);
            } else {
                store.set_player_buffering(status.buffering || !status.has_video && !status.finished);
            }
            if status.has_video {
                store.set_player_loaded(true);
            }
            store.set_player_muted(status.muted);
            store.set_player_volume(status.volume as f32);
            store.set_player_position(status.position as f32);
            store.set_player_duration(status.duration as f32);
            store.set_player_position_text(format_time(status.position).into());
            store.set_player_duration_text(format_time(status.duration).into());
            store.set_player_has_next(status.playlist_pos + 1 < status.playlist_count);
            store.set_player_has_previous(status.playlist_pos > 0);
            let sub_text = embedded.player.subtitle_text();
            if store.get_player_sub_text().as_str() != sub_text {
                store.set_player_sub_text(sub_text.into());
            }
            // Chapter-based Skip Intro / Recap / Credits offer (deferred while Up Next is visible).
            let skip_offer = request
                .as_ref()
                .filter(|r| !r.live && !r.multiview && status.has_video && status.duration > 0.0 && store.get_player_up_next().is_empty())
                .and_then(|_| {
                    embedded
                        .player
                        .skip_segments(status.duration)
                        .into_iter()
                        .find(|(_, start, end)| status.position >= *start && status.position < *end - 2.0)
                });
            match skip_offer {
                Some((label, _, end)) => {
                    self.skip_target.set(Some(end));
                    if store.get_player_skip_label().as_str() != label {
                        store.set_player_skip_label(label.into());
                    }
                }
                None => {
                    self.skip_target.set(None);
                    if !store.get_player_skip_label().is_empty() {
                        store.set_player_skip_label("".into());
                    }
                }
            }

            // "Up next": the card counts down the last seconds of an episode; mpv starts the next
            // one when this one ends.
            let up_next = request.as_ref().filter(|r| !r.live && !r.multiview).and_then(|r| {
                if status.playlist_pos + 1 >= status.playlist_count {
                    return None;
                }
                let remaining = crate::player::up_next_remaining(status.position, status.duration, crate::player::up_next_seconds())?;
                let next_pos = status.playlist_pos + 1;
                let thumb = r.current_item(next_pos).map(|i| i.thumbnail.clone()).unwrap_or_default();
                Some((remaining, r.up_next_label(next_pos), thumb))
            });
            match up_next {
                Some((remaining, label, thumb)) => {
                    let changed = store.get_player_up_next().as_str() != label;
                    store.set_player_up_next(label.into());
                    store.set_player_up_next_seconds(remaining.ceil() as i32);
                    if changed {
                        store.set_player_up_next_thumb(Default::default());
                        if !thumb.is_empty() {
                            let weak = ui.as_weak();
                            super::images::with(&thumb, super::images::ImageSize::Thumb, move |image| {
                                if let Some(ui) = weak.upgrade() {
                                    ui.global::<Store>().set_player_up_next_thumb(image);
                                }
                            });
                        }
                    }
                }
                None if !store.get_player_up_next().is_empty() => {
                    store.set_player_up_next("".into());
                    store.set_player_up_next_thumb(Default::default());
                }
                None => {}
            }

            if let Some(request) = request.as_ref() {
                if status.playlist_pos != self.watched_pos.get() && status.playlist_pos >= 0 {
                    self.watched_pos.set(status.playlist_pos);
                    if let Some(item) = request.current_item(status.playlist_pos) {
                        if let Some(id) = item.watch_id {
                            db.save_watched(id);
                        }
                        let subtitle = if request.items.len() > 1 { item.title.clone() } else { String::new() };
                        store.set_player_subtitle(subtitle.into());
                        store.set_player_episode(request.episode_label(status.playlist_pos).into());
                    }
                }
                if !request.live && status.has_video && status.duration > 0.0 {
                    if let Some(position) = self.pending_seek.take() {
                        if (position - status.position).abs() > 30.0 {
                            embedded.player.seek_to(position);
                        }
                    }
                    let due = self.saved_at.get().is_none_or(|at| at.elapsed() >= Duration::from_secs(10));
                    if due || status.finished {
                        self.saved_at.set(Some(Instant::now()));
                        if let Some(id) = request.current_item(status.playlist_pos).and_then(|i| i.watch_id) {
                            let position = if status.finished { status.duration } else { status.position };
                            db.save_resume(id, position, status.duration);
                        }
                    }
                }
                if request.live && status.finished {
                    self.handle_live_drop(ui, &embedded.player);
                } else if request.live && status.has_video {
                    self.reloads.set(0);
                }
            }
        }
        let _ = (ui, db);
    }

    #[cfg(feature = "embedded-player")]
    fn handle_live_drop(&self, ui: &AppWindow, player: &EmbeddedPlayer) {
        let now = Instant::now();
        match self.reload_at.get() {
            None => {
                let attempt = self.reloads.get();
                if attempt >= MAX_RELOADS {
                    ui.global::<Store>()
                        .set_player_error("The channel stopped and could not be reopened. Try again later.".into());
                    return;
                }
                let delay = Duration::from_secs(3 << attempt);
                log::info!("[PLAYER] Live stream ended, reopening in {}s", delay.as_secs());
                self.reload_at.set(Some(now + delay));
            }
            Some(at) if now >= at => {
                self.reload_at.set(None);
                self.reloads.set(self.reloads.get() + 1);
                player.reload();
            }
            Some(_) => {}
        }
    }

    pub fn tracks(&self, kind: &str) -> Vec<(i64, String, bool)> {
        #[cfg(feature = "embedded-player")]
        if let Some(embedded) = &self.embedded {
            if embedded.active.get() {
                return embedded.player.tracks(kind);
            }
        }
        let _ = kind;
        Vec::new()
    }

    pub fn select_track(&self, kind: &str, id: i64) {
        #[cfg(feature = "embedded-player")]
        self.with_embedded(|p| p.select_track(kind, id));
        #[cfg(not(feature = "embedded-player"))]
        let _ = (kind, id);
    }

    pub fn toggle_night_mode(&self, ui: &AppWindow) {
        let next = !self.night_mode.get();
        self.night_mode.set(next);
        ui.global::<Store>().set_player_night_mode(next);
        #[cfg(feature = "embedded-player")]
        self.with_embedded(|p| p.set_audio_filters(next, self.dialogue_boost.get()));
    }

    pub fn toggle_dialogue_boost(&self, ui: &AppWindow) {
        let next = !self.dialogue_boost.get();
        self.dialogue_boost.set(next);
        ui.global::<Store>().set_player_dialogue_boost(next);
        #[cfg(feature = "embedded-player")]
        self.with_embedded(|p| p.set_audio_filters(self.night_mode.get(), next));
    }

    pub fn adjust_sub_delay(&self, ui: &AppWindow, delta: f64) {
        #[cfg(feature = "embedded-player")]
        self.with_embedded(|p| {
            let val = if delta == 0.0 {
                p.reset_sub_delay();
                0.0
            } else {
                p.adjust_sub_delay(delta)
            };
            let text = if val > 0.005 {
                format!("+{val:.2}s")
            } else if val < -0.005 {
                format!("{val:.2}s")
            } else {
                "0.00s".to_string()
            };
            ui.global::<Store>().set_player_sub_delay_text(text.into());
        });
        #[cfg(not(feature = "embedded-player"))]
        let _ = (ui, delta);
    }

    pub fn skip_segment(&self, ui: &AppWindow) {
        if let Some(end) = self.skip_target.take() {
            self.seek_to(end);
            ui.global::<Store>().set_player_skip_label("".into());
        }
    }

    controls! {
        toggle_pause(),
        seek_to(seconds: f64),
        seek_relative(seconds: f64),
        set_volume(volume: f64),
        toggle_mute(),
        next(),
        previous(),
        cycle_audio(),
        cycle_subtitles(),
    }

    #[cfg(feature = "embedded-player")]
    fn with_embedded(&self, f: impl FnOnce(&EmbeddedPlayer)) {
        if let Some(embedded) = &self.embedded {
            if embedded.active.get() {
                f(&embedded.player);
            }
        }
    }
}
