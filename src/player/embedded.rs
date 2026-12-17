//! In-app playback through libmpv's OpenGL render API.
//!
//! mpv renders each video frame into an offscreen framebuffer/texture owned by this module.
//! The GUI then either blits the framebuffer (egui) or shows the texture as an image (Slint),
//! and draws its own controls on top.

use super::{PlayRequest, PlaybackStatus};
use glow::HasContext;
use libmpv2::events::{mpv_event_id, Event};
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use libmpv2::Mpv;
use std::ffi::{c_void, CStr, CString};
use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 11; SHIELD Android TV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

pub type GetProcAddress<'a> = &'a dyn Fn(&CStr) -> *const c_void;

/// The GUI's `get_proc_address`. mpv resolves every GL entry point inside
/// `mpv_render_context_create` and never calls this afterwards, so the borrow only has to
/// outlive [`EmbeddedPlayer::init_gl`].
struct ProcAddress(*const (dyn Fn(&CStr) -> *const c_void + 'static));

fn resolve_gl(ctx: &ProcAddress, name: &str) -> *mut c_void {
    let Ok(name) = CString::new(name) else {
        return std::ptr::null_mut();
    };
    unsafe { (*ctx.0)(&name) as *mut c_void }
}

#[derive(Clone, Copy, Debug)]
pub struct Surface {
    pub fbo: glow::Framebuffer,
    pub texture: glow::Texture,
    pub width: i32,
    pub height: i32,
}

struct GlState {
    render: RenderContext<'static>,
    surface: Option<Surface>,
}

// Only used from the GUI's render thread while its GL context is current.
unsafe impl Send for GlState {}

pub struct EmbeddedPlayer {
    // Declared before `mpv`: the render context must be freed before the mpv core.
    gl: Mutex<Option<GlState>>,
    mpv: ManuallyDrop<Mpv>,
    frame_ready: Arc<AtomicBool>,
    repaint: Arc<dyn Fn() + Send + Sync>,
    live: AtomicBool,
    last_error: Mutex<Option<String>>,
    #[cfg(target_os = "android")]
    pending_android_play: Mutex<Option<PlayRequest>>,
}

impl EmbeddedPlayer {
    /// `repaint` is called from mpv's threads whenever a new video frame is ready.
    pub fn new(watch_later_dir: &Path, repaint: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(watch_later_dir);
        let watch_later_dir = watch_later_dir.to_string_lossy().to_string();
        let mpv = Mpv::with_initializer(|init| {
            #[cfg(target_os = "android")]
            {
                // Android renders directly to a native HDR SurfaceView behind Slint via
                // vo=mediacodec_embed (true zero-copy hardware HDR10 / HLG / Dolby Vision output
                // with native BT.2020 PQ dataspace to SurfaceFlinger), falling back to vo=gpu-next
                // for codecs MediaCodec cannot directly surface-render.
                init.set_option("vo", "null")?;
                let _ = init.set_option("gpu-context", "android");
                init.set_option("hwdec", "mediacodec,mediacodec-copy")?;
                let _ = init.set_option("target-colorspace-hint", "yes");
                let _ = init.set_option("hdr-compute-peak", "no");
                let _ = init.set_option("ao", "aaudio,audiotrack,opensles");
                let _ = init.set_option("audio-channels", "auto-safe");
                let _ = init.set_option("tls-verify", "no");
            }
            #[cfg(not(target_os = "android"))]
            {
                init.set_option("vo", "libmpv")?;
                init.set_option("hwdec", "auto-safe")?;
                let _ = init.set_option("deband", "yes");
                let _ = init.set_option("deband-iterations", "1");
                let _ = init.set_option("deband-threshold", "35");
                let _ = init.set_option("deband-range", "16");
                let _ = init.set_option("deband-grain", "0");
            }
            let _ = init.set_option("hwdec-codecs", "all");
            let _ = init.set_option("vd-lavc-dr", "yes");
            let _ = init.set_option("fbo-format", "rgba16f");
            let _ = init.set_option("scale", "spline36");
            let _ = init.set_option("dscale", "mitchell");
            let _ = init.set_option("cscale", "bilinear");
            let _ = init.set_option("correct-downscaling", "yes");
            let _ = init.set_option("linear-downscaling", "yes");
            let _ = init.set_option("dither-depth", "auto");
            let _ = init.set_option("tone-mapping", "bt.2390");
            let _ = init.set_option("gamut-mapping-mode", "perceptual");
            // Never block the GUI thread inside `render` waiting for the frame's display time.
            init.set_option("video-timing-offset", "0")?;
            init.set_option("keep-open", "yes")?;
            init.set_option("resume-playback", "yes")?;
            if init.set_option("watch-later-dir", watch_later_dir.as_str()).is_err() {
                init.set_option("watch-later-directory", watch_later_dir.as_str())?;
            }
            init.set_option("ytdl", "no")?;
            let _ = init.set_option("user-agent", DEFAULT_USER_AGENT);
            init.set_option("cache", "yes")?;
            init.set_option("demuxer-max-bytes", "200MiB")?;
            let _ = init.set_option("demuxer-max-back-bytes", "50MiB");
            let _ = init.set_option("demuxer-readahead-secs", "20");
            init.set_option("network-timeout", "45")?;
            let lavf_opts = format!(
                "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_delay_max=5,protocol_whitelist={}",
                super::FFMPEG_PROTOCOL_WHITELIST
            );
            let _ = init.set_option("stream-lavf-o", lavf_opts.as_str());
            init.set_option("input-default-bindings", "no")?;
            init.set_option("audio-client-name", "xtream")?;
            // Cinema-grade subtitle styling for libmpv/libass (Desktop + Android gpu-next fallback).
            let _ = init.set_option("sub-font", "Inter");
            let _ = init.set_option("sub-font-size", 44i64);
            let _ = init.set_option("sub-bold", "yes");
            let _ = init.set_option("sub-color", "#F2F2F2");
            let _ = init.set_option("sub-border-size", 2.2f64);
            let _ = init.set_option("sub-border-color", "#D8000000");
            let _ = init.set_option("sub-shadow-offset", 1.5f64);
            let _ = init.set_option("sub-shadow-color", "#90000000");
            let _ = init.set_option("sub-margin-y", 36i64);
            let _ = init.set_option("image-subs-hdr-peak", "sdr");
            Ok(())
        })
        .map_err(|e| format!("Failed to start libmpv: {e}"))?;
        let _ = mpv.disable_all_events();
        let _ = mpv.enable_event(mpv_event_id::EndFile);
        let _ = mpv.enable_event(mpv_event_id::FileLoaded);

        Ok(EmbeddedPlayer {
            gl: Mutex::new(None),
            mpv: ManuallyDrop::new(mpv),
            frame_ready: Arc::new(AtomicBool::new(true)),
            repaint: Arc::new(repaint),
            live: AtomicBool::new(false),
            last_error: Mutex::new(None),
            #[cfg(target_os = "android")]
            pending_android_play: Mutex::new(None),
        })
    }

    #[cfg(target_os = "android")]
    pub fn attach_android_surface(&self, wid: i64) {
        if let Err(err) = self.mpv.set_property("wid", wid) {
            log::error!("[PLAYER] Failed to set Android wid: {err}");
            return;
        }
        if let Err(err) = self.mpv.set_property("vo", "mediacodec_embed,gpu-next") {
            log::warn!("[PLAYER] vo=mediacodec_embed,gpu-next failed ({err}), falling back to vo=gpu");
            let _ = self.mpv.set_property("vo", "gpu");
        }
        if let Some(req) = self.pending_android_play.lock().unwrap().take() {
            self.play(&req);
        }
    }

    /// Returns the active subtitle text when `vo=mediacodec_embed` is in use (since hardware
    /// surface pass-through bypasses mpv's GL OSD/libass pass, Slint renders the caption on top).
    pub fn subtitle_text(&self) -> String {
        #[cfg(target_os = "android")]
        {
            let vo = self.mpv.get_property::<String>("current-vo").unwrap_or_default();
            if vo == "mediacodec_embed" {
                return self.mpv.get_property::<String>("sub-text").unwrap_or_default();
            }
        }
        String::new()
    }

    #[cfg(target_os = "android")]
    pub fn resize_android_surface(&self, width: i32, height: i32) {
        if width > 0 && height > 0 {
            let size = format!("{width}x{height}");
            let _ = self.mpv.set_property("android-surface-size", size.as_str());
        }
    }

    #[cfg(target_os = "android")]
    pub fn detach_android_surface(&self) {
        let _ = self.mpv.set_property("vo", "null");
        let _ = self.mpv.set_property("wid", 0i64);
    }

    #[cfg(target_os = "android")]
    pub fn play_on_android_surface(&self, request: &PlayRequest) {
        if crate::android::current_video_surface_wid() != 0 {
            self.play(request);
        } else {
            *self.pending_android_play.lock().unwrap() = Some(request.clone());
        }
    }

    pub fn gl_ready(&self) -> bool {
        self.gl.lock().unwrap().is_some()
    }

    /// Creates the mpv render context.
    ///
    /// # Safety
    /// The GUI's OpenGL context must be current on this thread.
    pub unsafe fn init_gl(&self, get_proc_address: GetProcAddress<'_>) -> Result<(), String> {
        let mut gl = self.gl.lock().unwrap();
        if gl.is_some() {
            return Ok(());
        }
        let get_proc_address: *const (dyn Fn(&CStr) -> *const c_void + '_) = get_proc_address;
        let ctx = ProcAddress(std::mem::transmute(get_proc_address));
        let render = self
            .mpv
            .create_render_context(vec![
                RenderParam::ApiType(RenderParamApiType::OpenGl),
                RenderParam::InitParams(OpenGLInitParams {
                    get_proc_address: resolve_gl,
                    ctx,
                }),
            ])
            .map_err(|e| format!("Failed to create the mpv render context: {e}"))?;
        // The render context only borrows `self.mpv`, which it never outlives (see field order and Drop).
        let mut render: RenderContext<'static> = std::mem::transmute(render);

        let frame_ready = self.frame_ready.clone();
        let repaint = self.repaint.clone();
        render.set_update_callback(move || {
            frame_ready.store(true, Ordering::Release);
            repaint();
        });

        *gl = Some(GlState {
            render,
            surface: None,
        });
        Ok(())
    }

    /// Renders the latest frame into the offscreen surface (resized to `width`×`height` pixels)
    /// and returns it. Only re-renders when mpv produced a new frame or the size changed.
    ///
    /// # Safety
    /// The same OpenGL context used for [`Self::init_gl`] must be current.
    pub unsafe fn render(&self, gl: &glow::Context, width: i32, height: i32) -> Option<Surface> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let mut guard = self.gl.lock().unwrap();
        let state = guard.as_mut()?;

        let mut dirty = self.frame_ready.swap(false, Ordering::AcqRel);
        let surface = match state.surface {
            Some(s) if s.width == width && s.height == height => s,
            Some(s) => {
                dirty = true;
                resize_surface(gl, s, width, height)
            }
            None => {
                dirty = true;
                match create_surface(gl, width, height) {
                    Ok(s) => s,
                    Err(err) => {
                        log::error!("[PLAYER] {err}");
                        return None;
                    }
                }
            }
        };
        state.surface = Some(surface);

        if dirty {
            let saved = SavedGlState::save(gl);
            if let Err(err) =
                state
                    .render
                    .render::<ProcAddress>(surface.fbo.0.get() as i32, width, height, true)
            {
                log::warn!("[PLAYER] Render failed: {err}");
            }
            saved.restore(gl);
        }
        Some(surface)
    }

    /// Frees the render context and the offscreen surface.
    ///
    /// # Safety
    /// The same OpenGL context used for [`Self::init_gl`] must be current.
    pub unsafe fn destroy_gl(&self, gl: &glow::Context) {
        let _ = self.mpv.command("stop", &[]);
        if let Some(state) = self.gl.lock().unwrap().take() {
            if let Some(surface) = state.surface {
                gl.delete_framebuffer(surface.fbo);
                gl.delete_texture(surface.texture);
            }
            drop(state.render);
        }
    }

    pub fn play(&self, request: &PlayRequest) {
        self.live.store(request.live, Ordering::Relaxed);
        *self.last_error.lock().unwrap() = None;
        if request.items.iter().any(|item| !super::is_safe_playback_target(&item.url)) {
            log::warn!("[PLAYER] Blocked unsafe or P2P/torrent playback URL");
            *self.last_error.lock().unwrap() = Some("Blocked unsafe or P2P/torrent stream URL.".into());
            return;
        }
        // Both options outlive the file they were set for, so every play sets them afresh.
        let _ = self.mpv.command("change-list", &["external-files", "clr", ""]);
        let _ = self.mpv.command("change-list", &["http-header-fields", "clr", ""]);
        let _ = self.mpv.set_property("user-agent", DEFAULT_USER_AGENT);
        let _ = self.mpv.set_property("referrer", "");
        if let Some(item) = request.items.get(request.start).or_else(|| request.items.first()) {
            for (k, v) in &item.headers {
                if k.eq_ignore_ascii_case("user-agent") {
                    let _ = self.mpv.set_property("user-agent", v.as_str());
                } else if k.eq_ignore_ascii_case("referer") || k.eq_ignore_ascii_case("referrer") {
                    let _ = self.mpv.set_property("referrer", v.as_str());
                } else {
                    let field = format!("{k}: {v}");
                    let _ = self.mpv.command("change-list", &["http-header-fields", "append", &field]);
                }
            }
            // Log scheme + host only (never path/query, which may embed debrid keys or tokens).
            if let Some((scheme, rest)) = item.url.split_once("://") {
                let host = rest.split('/').next().unwrap_or("");
                log::info!(
                    "[PLAYER] Opening {} ({scheme}://{host}, {} custom headers)",
                    item.title,
                    item.headers.len()
                );
            }
        }
        if request.multiview && request.items.len() > 1 {
            let tiles = request.items.len().min(super::MULTIVIEW_MAX);
            for item in &request.items[1..tiles] {
                let _ = self.mpv.command("change-list", &["external-files", "append", &item.url]);
            }
            let _ = self.mpv.set_property("lavfi-complex", super::multiview_graph(tiles, 0));
            if let Err(err) = self.mpv.command("loadfile", &[&request.items[0].url, "replace"]) {
                log::error!("[PLAYER] loadfile failed for multi-view: {err}");
            }
            let _ = self.mpv.set_property("pause", false);
            return;
        }
        let _ = self.mpv.set_property("lavfi-complex", "");
        for (i, item) in request.items.iter().enumerate() {
            let mode = if i == 0 { "replace" } else { "append" };
            if let Err(err) = self.mpv.command("loadfile", &[&item.url, mode]) {
                log::error!("[PLAYER] loadfile failed for {}: {err}", item.title);
            }
        }
        if request.start > 0 {
            let _ = self.mpv.set_property("playlist-pos", request.start as i64);
        }
        let _ = self.mpv.set_property("pause", false);
    }

    /// Reopens the current item, e.g. after a live stream dropped.
    pub fn reload(&self) {
        if let Ok(path) = self.mpv.get_property::<String>("path") {
            let _ = self.mpv.command("loadfile", &[&path, "replace"]);
        }
    }

    pub fn stop(&self) {
        if !self.live.load(Ordering::Relaxed) {
            let _ = self.mpv.command("write-watch-later-config", &[]);
        }
        let _ = self.mpv.command("stop", &[]);
        let _ = self.mpv.command("playlist-clear", &[]);
    }

    /// Multi-view: plays the sound of tile `audio`.
    pub fn set_multiview_audio(&self, tiles: usize, audio: usize) {
        let _ = self.mpv.set_property("lavfi-complex", super::multiview_graph(tiles, audio));
    }

    pub fn toggle_pause(&self) {
        let _ = self.mpv.command("cycle", &["pause"]);
    }

    pub fn seek_relative(&self, seconds: f64) {
        let _ = self.mpv.command("seek", &[&seconds.to_string(), "relative"]);
    }

    pub fn seek_to(&self, seconds: f64) {
        let _ = self.mpv.command("seek", &[&seconds.to_string(), "absolute"]);
    }

    pub fn set_volume(&self, volume: f64) {
        let _ = self.mpv.set_property("volume", volume.clamp(0.0, 130.0));
    }

    pub fn toggle_mute(&self) {
        let _ = self.mpv.command("cycle", &["mute"]);
    }

    pub fn next(&self) {
        let _ = self.mpv.command("playlist-next", &[]);
    }

    pub fn previous(&self) {
        let _ = self.mpv.command("playlist-prev", &[]);
    }

    pub fn cycle_audio(&self) {
        let _ = self.mpv.command("cycle", &["aid"]);
    }

    pub fn cycle_subtitles(&self) {
        let _ = self.mpv.command("cycle", &["sid"]);
    }

    /// Lists available `"audio"` or `"sub"` tracks from mpv's `track-list` (with an `"Off"` entry
    /// at id `0` for subtitles).
    pub fn tracks(&self, kind: &str) -> Vec<(i64, String, bool)> {
        let count = self.mpv.get_property::<i64>("track-list/count").unwrap_or(0).max(0);
        let mut out = Vec::new();
        let mut any_selected = false;
        for i in 0..count {
            let Ok(ty) = self.mpv.get_property::<String>(&format!("track-list/{i}/type")) else {
                continue;
            };
            if ty != kind {
                continue;
            }
            let id = self.mpv.get_property::<i64>(&format!("track-list/{i}/id")).unwrap_or(0);
            if id <= 0 {
                continue;
            }
            let title = self
                .mpv
                .get_property::<String>(&format!("track-list/{i}/title"))
                .unwrap_or_default();
            let lang = self
                .mpv
                .get_property::<String>(&format!("track-list/{i}/lang"))
                .unwrap_or_default();
            let codec = self
                .mpv
                .get_property::<String>(&format!("track-list/{i}/codec"))
                .unwrap_or_default();
            let selected = self
                .mpv
                .get_property::<bool>(&format!("track-list/{i}/selected"))
                .unwrap_or(false);
            if selected {
                any_selected = true;
            }
            let mut parts = Vec::new();
            if !title.trim().is_empty() {
                parts.push(title.trim().to_string());
            }
            if !lang.trim().is_empty() && !parts.iter().any(|p| p.eq_ignore_ascii_case(lang.trim())) {
                parts.push(lang.trim().to_uppercase());
            }
            if !codec.trim().is_empty() {
                parts.push(codec.trim().to_uppercase());
            }
            let label = if parts.is_empty() {
                format!("Track {id}")
            } else {
                parts.join(" · ")
            };
            out.push((id, label, selected));
        }
        if kind == "sub" {
            out.insert(0, (0, "Off".to_string(), !any_selected));
        }
        out
    }

    pub fn select_track(&self, kind: &str, id: i64) {
        let prop = if kind == "audio" { "aid" } else { "sid" };
        if id <= 0 {
            let _ = self.mpv.set_property(prop, "no");
        } else {
            let _ = self.mpv.set_property(prop, id);
        }
    }

    pub fn sub_delay(&self) -> f64 {
        self.mpv.get_property::<f64>("sub-delay").unwrap_or(0.0)
    }

    pub fn adjust_sub_delay(&self, delta: f64) -> f64 {
        let next = ((self.sub_delay() + delta) * 100.0).round() / 100.0;
        let _ = self.mpv.set_property("sub-delay", next);
        next
    }

    pub fn reset_sub_delay(&self) {
        let _ = self.mpv.set_property("sub-delay", 0.0f64);
    }

    /// Applies Night Mode (dynamic range compression) and Dialogue Boost (center-channel +4dB)
    /// as a labelled `lavfi` audio filter (`@xtream-sound`) with a safety limiter.
    pub fn set_audio_filters(&self, night_mode: bool, dialogue_boost: bool) {
        let _ = self.mpv.command("af", &["remove", "@xtream-sound"]);
        let mut parts: Vec<String> = Vec::new();
        if dialogue_boost {
            let count = self.mpv.get_property::<i64>("audio-params/channel-count").unwrap_or(0);
            if count >= 3 {
                // Raise center channel (c2) by +4 dB (~1.585x) while keeping all other channels at unity.
                let channels: Vec<String> = (0..count)
                    .map(|i| if i == 2 { "c2=1.585*c2".to_string() } else { format!("c{i}=c{i}") })
                    .collect();
                let layout = self
                    .mpv
                    .get_property::<String>("audio-params/channels")
                    .unwrap_or_else(|_| "5.1".to_string());
                parts.push(format!("pan={layout}|{}", channels.join("|")));
            }
        }
        if night_mode {
            parts.push("acompressor=threshold=0.063:ratio=6:attack=5:release=300:makeup=4".to_string());
        }
        if !parts.is_empty() {
            parts.push("alimiter=limit=0.891:level=disabled".to_string());
            let spec = format!("@xtream-sound:lavfi=[{}]", parts.join(","));
            let _ = self.mpv.command("af", &["pre", spec.as_str()]);
        }
    }

    /// Returns skippable chapter segments `(label, start_secs, end_secs)` from `chapter-list`
    /// matching Intro / Opening, Recap, or Credits / Outro.
    pub fn skip_segments(&self, duration: f64) -> Vec<(String, f64, f64)> {
        let count = self.mpv.get_property::<i64>("chapter-list/count").unwrap_or(0);
        if count <= 0 {
            return Vec::new();
        }
        let mut raw = Vec::with_capacity(count as usize);
        for i in 0..count {
            let title = self
                .mpv
                .get_property::<String>(&format!("chapter-list/{i}/title"))
                .unwrap_or_default();
            let time = self
                .mpv
                .get_property::<f64>(&format!("chapter-list/{i}/time"))
                .unwrap_or(-1.0);
            if time >= 0.0 {
                raw.push((title, time));
            }
        }
        let mut out = Vec::new();
        for idx in 0..raw.len() {
            let (ref title, start) = raw[idx];
            let end = raw.get(idx + 1).map(|(_, t)| *t).unwrap_or(duration);
            if end <= start + 3.0 {
                continue;
            }
            let lower = title.to_lowercase();
            let label = if lower.contains("recap") || lower.contains("previously") {
                Some("Skip Recap")
            } else if lower.contains("intro") || lower.contains("opening") || lower == "op" || lower.starts_with("op ") {
                Some("Skip Intro")
            } else if lower.contains("credit") || lower.contains("outro") || lower.contains("ending") || lower == "ed" {
                Some("Skip Credits")
            } else {
                None
            };
            if let Some(label) = label {
                out.push((label.to_string(), start, end));
            }
        }
        out
    }

    pub fn status(&self) -> PlaybackStatus {
        let mpv = &self.mpv;
        while let Some(ev) = mpv.wait_event(0.0) {
            match ev {
                Ok(Event::FileLoaded) => {
                    let hwdec = mpv.get_property::<String>("hwdec-current").unwrap_or_else(|_| "none".into());
                    let vcodec = mpv.get_property::<String>("video-codec").unwrap_or_default();
                    let w = mpv.get_property::<i64>("video-params/w").unwrap_or(0);
                    let h = mpv.get_property::<i64>("video-params/h").unwrap_or(0);
                    let pixfmt = mpv.get_property::<String>("video-params/pixelformat").unwrap_or_default();
                    let primaries = mpv.get_property::<String>("video-params/primaries").unwrap_or_default();
                    let gamma = mpv.get_property::<String>("video-params/gamma").unwrap_or_default();
                    let acodec = mpv.get_property::<String>("audio-codec-name").unwrap_or_default();
                    let ch = mpv.get_property::<i64>("audio-params/channel-count").unwrap_or(0);
                    let ao = mpv.get_property::<String>("current-ao").unwrap_or_default();
                    log::info!(
                        "[PLAYER] Loaded: hwdec={hwdec} video={vcodec} ({w}x{h} {pixfmt} {primaries}/{gamma}) audio={acodec} ({ch}ch via {ao})"
                    );
                }
                Err(err) => {
                    log::error!("[PLAYER] Stream failed: {err}");
                    *self.last_error.lock().unwrap() = Some(format!("Could not play stream: {err}"));
                }
                _ => {}
            }
        }
        let error = self.last_error.lock().unwrap().clone();
        let paused = mpv.get_property("pause").unwrap_or(false);
        let playlist_pos = mpv.get_property("playlist-pos").unwrap_or(-1);
        let playlist_count = mpv.get_property("playlist-count").unwrap_or(0);
        let core_idle = mpv.get_property("core-idle").unwrap_or(true);
        let eof = mpv.get_property("eof-reached").unwrap_or(false);
        let paused_for_cache = mpv.get_property("paused-for-cache").unwrap_or(false);
        let has_video = mpv.get_property("vo-configured").unwrap_or(false);
        let time_pos = mpv.get_property("time-pos").unwrap_or(0.0);
        let buffering = error.is_none() && !eof && (paused_for_cache || (core_idle && !paused));
        if buffering || !has_video {
            let cache_secs = mpv.get_property::<f64>("demuxer-cache-duration").unwrap_or(-1.0);
            let cache_speed = mpv.get_property::<i64>("cache-speed").unwrap_or(0);
            let ao = mpv.get_property::<String>("current-ao").unwrap_or_default();
            static LAST_LOG: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
            let mut guard = LAST_LOG.lock().unwrap();
            if guard.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(3)) {
                *guard = Some(std::time::Instant::now());
                log::info!(
                    "[PLAYER] State: pos={time_pos:.1}s pfc={paused_for_cache} idle={core_idle} vo={has_video} cache={cache_secs:.1}s speed={}KB/s ao={ao}",
                    cache_speed / 1024
                );
            }
        }
        PlaybackStatus {
            position: time_pos,
            duration: mpv.get_property("duration").unwrap_or(0.0),
            paused,
            buffering,
            volume: mpv.get_property("volume").unwrap_or(100.0),
            muted: mpv.get_property("mute").unwrap_or(false),
            playlist_pos,
            playlist_count,
            has_video,
            finished: eof && playlist_pos + 1 >= playlist_count,
            error,
        }
    }
}

impl Drop for EmbeddedPlayer {
    fn drop(&mut self) {
        let leftover = self.gl.lock().unwrap().take();
        if let Some(state) = leftover {
            // Freeing the render context needs the GL context current, which we can't ensure
            // here. Leak both rather than destroy the core under a live render context.
            std::mem::forget(state);
            return;
        }
        unsafe { ManuallyDrop::drop(&mut self.mpv) };
    }
}

fn framebuffer(name: i32) -> Option<glow::Framebuffer> {
    NonZeroU32::new(name as u32).map(glow::NativeFramebuffer)
}

fn texture(name: i32) -> Option<glow::Texture> {
    NonZeroU32::new(name as u32).map(glow::NativeTexture)
}

fn program(name: i32) -> Option<glow::Program> {
    NonZeroU32::new(name as u32).map(glow::NativeProgram)
}

fn vertex_array(name: i32) -> Option<glow::VertexArray> {
    NonZeroU32::new(name as u32).map(glow::NativeVertexArray)
}

fn buffer(name: i32) -> Option<glow::Buffer> {
    NonZeroU32::new(name as u32).map(glow::NativeBuffer)
}

/// Saves and restores the OpenGL / GLES3 state that libmpv mutates during rendering.
///
/// Slint's Skia renderer (used on Android) caches GL state across `BeforeRendering` and does not
/// call `GrDirectContext::resetContext()` after the notifier returns, so leaving libmpv's state
/// or a stray GL error active causes Skia's `flush()` to abort the frame.
struct SavedGlState {
    draw_fbo: i32,
    read_fbo: i32,
    program: i32,
    vao: i32,
    array_buf: i32,
    element_buf: i32,
    unpack_buf: i32,
    active_tex: i32,
    tex_2d: [i32; 4],
    viewport: [i32; 4],
    scissor_box: [i32; 4],
    scissor_test: bool,
    blend: bool,
    blend_src_rgb: i32,
    blend_dst_rgb: i32,
    blend_src_alpha: i32,
    blend_dst_alpha: i32,
    blend_eq_rgb: i32,
    blend_eq_alpha: i32,
    cull_face: bool,
    depth_test: bool,
    stencil_test: bool,
    unpack_alignment: i32,
}

impl SavedGlState {
    unsafe fn save(gl: &glow::Context) -> Self {
        let active_tex = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
        let mut tex_2d = [0i32; 4];
        for (i, slot) in tex_2d.iter_mut().enumerate() {
            gl.active_texture(glow::TEXTURE0 + i as u32);
            *slot = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
        }
        gl.active_texture(active_tex as u32);

        let mut viewport = [0i32; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
        let mut scissor_box = [0i32; 4];
        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut scissor_box);

        Self {
            draw_fbo: gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING),
            read_fbo: gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING),
            program: gl.get_parameter_i32(glow::CURRENT_PROGRAM),
            vao: gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING),
            array_buf: gl.get_parameter_i32(glow::ARRAY_BUFFER_BINDING),
            element_buf: gl.get_parameter_i32(glow::ELEMENT_ARRAY_BUFFER_BINDING),
            unpack_buf: gl.get_parameter_i32(glow::PIXEL_UNPACK_BUFFER_BINDING),
            active_tex,
            tex_2d,
            viewport,
            scissor_box,
            scissor_test: gl.is_enabled(glow::SCISSOR_TEST),
            blend: gl.is_enabled(glow::BLEND),
            blend_src_rgb: gl.get_parameter_i32(glow::BLEND_SRC_RGB),
            blend_dst_rgb: gl.get_parameter_i32(glow::BLEND_DST_RGB),
            blend_src_alpha: gl.get_parameter_i32(glow::BLEND_SRC_ALPHA),
            blend_dst_alpha: gl.get_parameter_i32(glow::BLEND_DST_ALPHA),
            blend_eq_rgb: gl.get_parameter_i32(glow::BLEND_EQUATION_RGB),
            blend_eq_alpha: gl.get_parameter_i32(glow::BLEND_EQUATION_ALPHA),
            cull_face: gl.is_enabled(glow::CULL_FACE),
            depth_test: gl.is_enabled(glow::DEPTH_TEST),
            stencil_test: gl.is_enabled(glow::STENCIL_TEST),
            unpack_alignment: gl.get_parameter_i32(glow::UNPACK_ALIGNMENT),
        }
    }

    unsafe fn restore(&self, gl: &glow::Context) {
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, framebuffer(self.draw_fbo));
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, framebuffer(self.read_fbo));
        gl.use_program(program(self.program));
        gl.bind_vertex_array(vertex_array(self.vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, buffer(self.array_buf));
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, buffer(self.element_buf));
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, buffer(self.unpack_buf));
        for (i, &tex) in self.tex_2d.iter().enumerate() {
            gl.active_texture(glow::TEXTURE0 + i as u32);
            gl.bind_texture(glow::TEXTURE_2D, texture(tex));
        }
        gl.active_texture(self.active_tex as u32);
        gl.viewport(self.viewport[0], self.viewport[1], self.viewport[2], self.viewport[3]);
        gl.scissor(self.scissor_box[0], self.scissor_box[1], self.scissor_box[2], self.scissor_box[3]);
        set_enabled(gl, glow::SCISSOR_TEST, self.scissor_test);
        set_enabled(gl, glow::BLEND, self.blend);
        gl.blend_func_separate(
            self.blend_src_rgb as u32,
            self.blend_dst_rgb as u32,
            self.blend_src_alpha as u32,
            self.blend_dst_alpha as u32,
        );
        gl.blend_equation_separate(self.blend_eq_rgb as u32, self.blend_eq_alpha as u32);
        set_enabled(gl, glow::CULL_FACE, self.cull_face);
        set_enabled(gl, glow::DEPTH_TEST, self.depth_test);
        set_enabled(gl, glow::STENCIL_TEST, self.stencil_test);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, self.unpack_alignment);
        gl.color_mask(true, true, true, true);
        // Drain any GL error left by libmpv probing optional extensions so Skia's flush succeeds.
        for _ in 0..16 {
            if gl.get_error() == glow::NO_ERROR {
                break;
            }
        }
    }
}

unsafe fn set_enabled(gl: &glow::Context, cap: u32, enabled: bool) {
    if enabled {
        gl.enable(cap);
    } else {
        gl.disable(cap);
    }
}

unsafe fn allocate_texture(gl: &glow::Context, tex: glow::Texture, width: i32, height: i32) {
    let previous = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.tex_image_2d(
        glow::TEXTURE_2D,
        0,
        glow::RGBA8 as i32,
        width,
        height,
        0,
        glow::RGBA,
        glow::UNSIGNED_BYTE,
        glow::PixelUnpackData::Slice(None),
    );
    gl.bind_texture(glow::TEXTURE_2D, texture(previous));
}

unsafe fn create_surface(gl: &glow::Context, width: i32, height: i32) -> Result<Surface, String> {
    let tex = gl.create_texture()?;
    let previous_tex = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    for (param, value) in [
        (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
    ] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
    }
    gl.bind_texture(glow::TEXTURE_2D, texture(previous_tex));
    allocate_texture(gl, tex, width, height);

    let fbo = gl.create_framebuffer()?;
    let previous_fbo = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING);
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
    gl.framebuffer_texture_2d(
        glow::FRAMEBUFFER,
        glow::COLOR_ATTACHMENT0,
        glow::TEXTURE_2D,
        Some(tex),
        0,
    );
    let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
    gl.clear_color(0.0, 0.0, 0.0, 1.0);
    gl.clear(glow::COLOR_BUFFER_BIT);
    gl.bind_framebuffer(glow::FRAMEBUFFER, framebuffer(previous_fbo));
    if status != glow::FRAMEBUFFER_COMPLETE {
        gl.delete_framebuffer(fbo);
        gl.delete_texture(tex);
        return Err(format!("Video framebuffer incomplete: 0x{status:x}"));
    }
    Ok(Surface {
        fbo,
        texture: tex,
        width,
        height,
    })
}

unsafe fn resize_surface(gl: &glow::Context, surface: Surface, width: i32, height: i32) -> Surface {
    allocate_texture(gl, surface.texture, width, height);
    Surface {
        width,
        height,
        ..surface
    }
}
