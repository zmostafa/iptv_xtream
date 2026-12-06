//! In-app playback through libmpv's OpenGL render API.
//!
//! mpv renders each video frame into an offscreen framebuffer/texture owned by this module.
//! The GUI then either blits the framebuffer (egui) or shows the texture as an image (Slint),
//! and draws its own controls on top.

use super::{PlayRequest, PlaybackStatus};
use glow::HasContext;
use libmpv2::render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType};
use libmpv2::Mpv;
use std::ffi::{c_void, CStr, CString};
use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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
}

impl EmbeddedPlayer {
    /// `repaint` is called from mpv's threads whenever a new video frame is ready.
    pub fn new(watch_later_dir: &Path, repaint: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(watch_later_dir);
        let watch_later_dir = watch_later_dir.to_string_lossy().to_string();
        let mpv = Mpv::with_initializer(|init| {
            init.set_option("vo", "libmpv")?;
            init.set_option("hwdec", "auto-safe")?;
            // Never block the GUI thread inside `render` waiting for the frame's display time.
            init.set_option("video-timing-offset", "0")?;
            init.set_option("keep-open", "yes")?;
            init.set_option("resume-playback", "yes")?;
            if init.set_option("watch-later-dir", watch_later_dir.as_str()).is_err() {
                init.set_option("watch-later-directory", watch_later_dir.as_str())?;
            }
            init.set_option("ytdl", "no")?;
            init.set_option("cache", "yes")?;
            init.set_option("demuxer-max-bytes", "200MiB")?;
            init.set_option("network-timeout", "30")?;
            init.set_option("input-default-bindings", "no")?;
            init.set_option("audio-client-name", "xtream")?;
            Ok(())
        })
        .map_err(|e| format!("Failed to start libmpv: {e}"))?;
        let _ = mpv.disable_all_events();

        Ok(EmbeddedPlayer {
            gl: Mutex::new(None),
            mpv: ManuallyDrop::new(mpv),
            frame_ready: Arc::new(AtomicBool::new(true)),
            repaint: Arc::new(repaint),
            live: AtomicBool::new(false),
        })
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
            let draw_fbo = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
            let read_fbo = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);
            if let Err(err) =
                state
                    .render
                    .render::<ProcAddress>(surface.fbo.0.get() as i32, width, height, true)
            {
                log::warn!("[PLAYER] Render failed: {err}");
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, framebuffer(draw_fbo));
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, framebuffer(read_fbo));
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
        // Both options outlive the file they were set for, so every play sets them afresh.
        let _ = self.mpv.command("change-list", &["external-files", "clr", ""]);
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

    pub fn status(&self) -> PlaybackStatus {
        let mpv = &self.mpv;
        let paused = mpv.get_property("pause").unwrap_or(false);
        let playlist_pos = mpv.get_property("playlist-pos").unwrap_or(-1);
        let playlist_count = mpv.get_property("playlist-count").unwrap_or(0);
        let core_idle = mpv.get_property("core-idle").unwrap_or(true);
        let eof = mpv.get_property("eof-reached").unwrap_or(false);
        PlaybackStatus {
            position: mpv.get_property("time-pos").unwrap_or(0.0),
            duration: mpv.get_property("duration").unwrap_or(0.0),
            paused,
            buffering: !eof
                && (mpv.get_property("paused-for-cache").unwrap_or(false) || (core_idle && !paused)),
            volume: mpv.get_property("volume").unwrap_or(100.0),
            muted: mpv.get_property("mute").unwrap_or(false),
            playlist_pos,
            playlist_count,
            has_video: mpv.get_property("vo-configured").unwrap_or(false),
            finished: eof && playlist_pos + 1 >= playlist_count,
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
