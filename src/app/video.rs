//! Playback glue: the in-app libmpv player (drawn through an egui_glow paint callback with
//! egui controls on top) and the external mpv fallback.

use super::rtl;
use crate::db::Database;
use crate::player::{format_time, ExternalPlayer, PlayRequest, PlaybackStatus};
use egui::{Align, Align2, Color32, CursorIcon, FontId, Key, Layout, Rect, Sense, UiBuilder, Vec2};
use std::path::Path;

#[cfg(feature = "embedded-player")]
use crate::player::embedded::EmbeddedPlayer;
#[cfg(feature = "embedded-player")]
use std::ffi::{c_void, CStr};
#[cfg(feature = "embedded-player")]
use std::sync::{Arc, Mutex};

#[cfg(feature = "embedded-player")]
type ProcAddressFn = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

#[cfg(feature = "embedded-player")]
struct Embedded {
    player: Arc<EmbeddedPlayer>,
    /// Applied from the paint callback once the render context exists: if mpv starts a
    /// file before that, its video output fails to initialize.
    pending: Arc<Mutex<Option<PlayRequest>>>,
    get_proc_address: ProcAddressFn,
    error: Arc<Mutex<Option<String>>>,
}

pub enum PlayerAction {
    None,
    Close,
}

pub struct VideoPlayer {
    external: ExternalPlayer,
    #[cfg(feature = "embedded-player")]
    embedded: Option<Embedded>,
    request: Option<PlayRequest>,
    status: PlaybackStatus,
    controls_until: f64,
    last_pointer: Option<egui::Pos2>,
    last_marked: i64,
    seek_drag: Option<f64>,
    reload_at: Option<f64>,
}

impl VideoPlayer {
    pub fn new(cc: &eframe::CreationContext<'_>, cache_dir: &Path) -> Self {
        let _ = cache_dir;
        VideoPlayer {
            external: ExternalPlayer::new(cache_dir),
            #[cfg(feature = "embedded-player")]
            embedded: Self::create_embedded(cc, cache_dir),
            request: None,
            status: PlaybackStatus::default(),
            controls_until: 0.0,
            last_pointer: None,
            last_marked: -1,
            seek_drag: None,
            reload_at: None,
        }
    }

    #[cfg(feature = "embedded-player")]
    fn create_embedded(cc: &eframe::CreationContext<'_>, cache_dir: &Path) -> Option<Embedded> {
        cc.gl.as_ref()?;
        let get_proc_address = cc.get_proc_address.clone()?;
        let ctx = cc.egui_ctx.clone();
        match EmbeddedPlayer::new(&cache_dir.join("watch_later"), move || ctx.request_repaint()) {
            Ok(player) => Some(Embedded {
                player: Arc::new(player),
                pending: Default::default(),
                get_proc_address,
                error: Default::default(),
            }),
            Err(err) => {
                log::error!("[PLAYER] {err}; falling back to external mpv");
                None
            }
        }
    }

    pub fn has_embedded(&self) -> bool {
        #[cfg(feature = "embedded-player")]
        return self.embedded.is_some();
        #[cfg(not(feature = "embedded-player"))]
        false
    }

    /// Returns `true` when playback happens inside the app (the caller shows the player view).
    pub fn play(&mut self, request: PlayRequest, prefer_external: bool) -> Result<bool, String> {
        #[cfg(feature = "embedded-player")]
        if let (false, Some(embedded)) = (prefer_external, &self.embedded) {
            self.external.stop();
            *embedded.pending.lock().unwrap() = Some(request.clone());
            self.request = Some(request);
            self.status = PlaybackStatus::default();
            self.last_marked = -1;
            self.seek_drag = None;
            self.reload_at = None;
            self.controls_until = 0.0;
            return Ok(true);
        }
        let _ = prefer_external;
        self.external.play(&request)?;
        Ok(false)
    }

    /// Stops in-app playback. The external player keeps running until replaced or closed.
    pub fn stop(&mut self) {
        #[cfg(feature = "embedded-player")]
        if let Some(embedded) = &self.embedded {
            embedded.pending.lock().unwrap().take();
            if self.request.is_some() {
                embedded.player.stop();
            }
        }
        self.request = None;
    }

    pub fn stop_external(&mut self) {
        self.external.stop();
    }

    pub fn external_running(&mut self) -> bool {
        self.external.is_running()
    }

    pub fn shutdown(&mut self, gl: Option<&eframe::glow::Context>) {
        self.external.stop();
        #[cfg(feature = "embedded-player")]
        if let (Some(embedded), Some(gl)) = (&self.embedded, gl) {
            // eframe calls `on_exit` with its GL context current.
            unsafe { embedded.player.destroy_gl(gl) };
        }
        let _ = gl;
    }

    #[cfg(not(feature = "embedded-player"))]
    pub fn ui(&mut self, _ui: &mut egui::Ui, _db: &Database) -> PlayerAction {
        PlayerAction::Close
    }

    #[cfg(feature = "embedded-player")]
    pub fn ui(&mut self, ui: &mut egui::Ui, db: &Database) -> PlayerAction {
        let (Some(embedded), Some(request)) = (&self.embedded, self.request.clone()) else {
            return PlayerAction::Close;
        };
        if let Some(err) = embedded.error.lock().unwrap().clone() {
            ui.centered_and_justified(|ui| ui.colored_label(Color32::LIGHT_RED, err));
            return if ui.input(|i| i.key_pressed(Key::Escape)) {
                PlayerAction::Close
            } else {
                PlayerAction::None
            };
        }

        let player = embedded.player.clone();
        let now = ui.input(|i| i.time);
        if embedded.pending.lock().unwrap().is_none() {
            self.status = player.status();
        }
        let status = self.status.clone();

        if status.playlist_pos >= 0 && status.playlist_pos != self.last_marked {
            self.last_marked = status.playlist_pos;
            if let Some(id) = request.current_item(status.playlist_pos).and_then(|i| i.watch_id) {
                db.save_watched(id);
            }
        }
        if request.live && status.finished {
            match self.reload_at {
                None => self.reload_at = Some(now + 2.0),
                Some(at) if now >= at => {
                    log::info!("[PLAYER] Live stream ended, reconnecting");
                    player.reload();
                    self.reload_at = None;
                }
                _ => {}
            }
        }

        let rect = ui.max_rect();
        let response = ui.allocate_rect(rect, Sense::click());
        ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
        ui.painter().add(self.paint_callback(embedded, rect));

        let fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let pointer = ui.input(|i| i.pointer.hover_pos());
        if self.controls_until == 0.0 || pointer != self.last_pointer {
            self.last_pointer = pointer;
            self.controls_until = now + 3.0;
        }
        let show_controls = now < self.controls_until || status.paused || !status.has_video;

        if response.double_clicked() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        } else if response.clicked() && !request.live {
            player.toggle_pause();
        }

        let mut action = PlayerAction::None;
        ui.input(|i| {
            if i.key_pressed(Key::Space) && !request.live {
                player.toggle_pause();
            }
            if i.key_pressed(Key::ArrowRight) && !request.live {
                player.seek_relative(10.0);
            }
            if i.key_pressed(Key::ArrowLeft) && !request.live {
                player.seek_relative(-10.0);
            }
            if i.key_pressed(Key::ArrowUp) {
                player.set_volume(status.volume + 5.0);
            }
            if i.key_pressed(Key::ArrowDown) {
                player.set_volume(status.volume - 5.0);
            }
            if i.key_pressed(Key::M) {
                player.toggle_mute();
            }
            if i.key_pressed(Key::F) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            }
            if i.key_pressed(Key::Escape) {
                if fullscreen {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                } else {
                    action = PlayerAction::Close;
                }
            }
        });

        if status.buffering || !status.has_video && !status.finished {
            let spinner = Rect::from_center_size(rect.center(), Vec2::splat(48.0));
            ui.put(spinner, egui::Spinner::new().size(48.0));
        }

        if show_controls {
            let title = request
                .current_item(status.playlist_pos)
                .map(|i| i.title.clone())
                .unwrap_or_else(|| request.title.clone());
            if self.controls(ui, rect, &player, &status, &request, &title, fullscreen) {
                action = PlayerAction::Close;
            }
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }

        // Keeps the clock and auto-hide ticking while paused or between frames.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
        action
    }

    #[cfg(feature = "embedded-player")]
    fn paint_callback(&self, embedded: &Embedded, rect: Rect) -> egui::PaintCallback {
        use eframe::glow::{self, HasContext};

        let player = embedded.player.clone();
        let pending = embedded.pending.clone();
        let get_proc_address = embedded.get_proc_address.clone();
        let error = embedded.error.clone();
        let callback = eframe::egui_glow::CallbackFn::new(move |info, painter| unsafe {
            let gl = painter.gl();
            if !player.gl_ready() {
                if let Err(err) = player.init_gl(&*get_proc_address) {
                    *error.lock().unwrap() = Some(err);
                    return;
                }
            }
            if let Some(request) = pending.lock().unwrap().take() {
                player.play(&request);
            }
            let viewport = info.viewport_in_pixels();
            let Some(surface) = player.render(gl, viewport.width_px, viewport.height_px) else {
                return;
            };
            let clip = info.clip_rect_in_pixels();
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(clip.left_px, clip.from_bottom_px, clip.width_px, clip.height_px);
            let read_fbo = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(surface.fbo));
            gl.blit_framebuffer(
                0,
                0,
                surface.width,
                surface.height,
                viewport.left_px,
                viewport.from_bottom_px,
                viewport.left_px + viewport.width_px,
                viewport.from_bottom_px + viewport.height_px,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(
                glow::READ_FRAMEBUFFER,
                std::num::NonZeroU32::new(read_fbo as u32).map(glow::NativeFramebuffer),
            );
        });
        egui::PaintCallback {
            rect,
            callback: std::sync::Arc::new(callback),
        }
    }

    /// Draws the overlay controls; returns `true` when the user closed the player.
    #[cfg(feature = "embedded-player")]
    #[allow(clippy::too_many_arguments)]
    fn controls(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        player: &EmbeddedPlayer,
        status: &PlaybackStatus,
        request: &PlayRequest,
        title: &str,
        fullscreen: bool,
    ) -> bool {
        let shade = Color32::from_black_alpha(170);
        let mut close = false;

        let top = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 48.0));
        ui.painter().rect_filled(top, 0.0, shade);
        ui.scope_builder(UiBuilder::new().max_rect(top.shrink2(Vec2::new(12.0, 8.0))), |ui| {
            ui.horizontal_centered(|ui| {
                if ui.button("⬅ Back").clicked() {
                    close = true;
                }
                rtl::label(ui, title, FontId::proportional(18.0), Color32::WHITE);
            });
        });

        let bottom = Rect::from_min_max(rect.left_bottom() - Vec2::new(0.0, 84.0), rect.right_bottom());
        ui.painter().rect_filled(bottom, 0.0, shade);
        ui.scope_builder(UiBuilder::new().max_rect(bottom.shrink2(Vec2::new(16.0, 8.0))), |ui| {
            ui.visuals_mut().override_text_color = Some(Color32::WHITE);
            if !request.live && status.duration > 0.0 {
                let mut position = self.seek_drag.unwrap_or(status.position);
                ui.spacing_mut().slider_width = ui.available_width();
                let slider = ui.add(
                    egui::Slider::new(&mut position, 0.0..=status.duration)
                        .show_value(false)
                        .trailing_fill(true),
                );
                if slider.dragged() {
                    self.seek_drag = Some(position);
                } else if slider.drag_stopped() || slider.changed() {
                    player.seek_to(position);
                    self.seek_drag = None;
                }
            } else {
                ui.add_space(18.0);
            }

            ui.horizontal(|ui| {
                let big = |text: &str| egui::Button::new(egui::RichText::new(text).size(20.0)).frame(false);
                if status.playlist_count > 1 && ui.add(big("⏮")).on_hover_text("Previous").clicked() {
                    player.previous();
                }
                if !request.live {
                    let icon = if status.paused { "▶" } else { "⏸" };
                    if ui.add(big(icon)).on_hover_text("Play/Pause (Space)").clicked() {
                        player.toggle_pause();
                    }
                }
                if status.playlist_count > 1 && ui.add(big("⏭")).on_hover_text("Next").clicked() {
                    player.next();
                }
                if request.live {
                    ui.colored_label(Color32::from_rgb(230, 60, 60), "● LIVE");
                } else {
                    ui.label(format!(
                        "{} / {}",
                        format_time(self.seek_drag.unwrap_or(status.position)),
                        format_time(status.duration)
                    ));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (icon, hint) = if fullscreen {
                        ("🗗", "Exit fullscreen (F)")
                    } else {
                        ("⛶", "Fullscreen (F)")
                    };
                    if ui.add(big(icon)).on_hover_text(hint).clicked() {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
                    }
                    if ui.button("Subtitles").clicked() {
                        player.cycle_subtitles();
                    }
                    if ui.button("Audio").clicked() {
                        player.cycle_audio();
                    }
                    let mut volume = status.volume;
                    ui.spacing_mut().slider_width = 110.0;
                    if ui
                        .add(egui::Slider::new(&mut volume, 0.0..=130.0).show_value(false))
                        .changed()
                    {
                        player.set_volume(volume);
                    }
                    let icon = if status.muted || status.volume <= 0.0 { "🔇" } else { "🔊" };
                    if ui.add(big(icon)).on_hover_text("Mute (M)").clicked() {
                        player.toggle_mute();
                    }
                });
            });
        });

        if status.finished && !request.live {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Finished",
                FontId::proportional(28.0),
                Color32::WHITE,
            );
        }
        close
    }
}
