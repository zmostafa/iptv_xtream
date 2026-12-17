mod app;
mod browse;
mod cards;
#[cfg(debug_assertions)]
mod debug;
mod details;
mod discover;
mod guide;
mod dock_icon;
mod downloads_page;
mod images;
mod player;
mod parental;
mod pro;
mod profiles;
mod runtime;
mod search;
mod settings;
mod spatial_focus;
mod sync;
mod multiview;
mod appearance;
mod auto_download;
mod up_next;
mod recording;

#[cfg(target_os = "ios")]
pub(crate) use app::with_app;
#[cfg(target_os = "ios")]
pub(crate) use images::{cached_file as cached_image_file, ImageSize};

slint::include_modules!();

use app::{open_external, App};
use slint::ComponentHandle;
use std::rc::Rc;

pub fn run() -> Result<(), slint::PlatformError> {
    crate::diagnostics::init();
    runtime::runtime();

    let ui = AppWindow::new()?;
    dock_icon::set();
    let app = App::new(&ui);
    wire(&app, &ui);
    app.start();
    ui.run()?;
    app.shutdown();
    Ok(())
}

/// Connects the UI callbacks. Each holds a weak reference so the window doesn't keep the app alive.
fn wire(app: &Rc<App>, ui: &AppWindow) {
    let store = ui.global::<Store>();
    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(app);
            store.$setter(move |$($arg),*| {
                if let Some($app) = weak.upgrade() {
                    $body
                }
            });
        }};
    }

    on!(on_navigate, |app, page| app.navigate(page));
    on!(on_back, |app| app.back());
    on!(on_focus_move, |app, dx, dy| {
        let ui = app.ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = ui.upgrade() else { return };
            spatial_focus::move_focus(ui.window(), dx, dy);
        });
    });
    on!(on_login, |app| app.login_from_form());
    on!(on_paste_addon_url, |app| app.paste_addon_url());
    on!(on_switch_profile, |app, id| app.switch_profile(id.max(0) as u32));
    on!(on_add_profile, |app| app.add_profile());
    on!(on_remove_profile, |app, id| app.remove_profile(id.max(0) as u32));
    on!(on_parental_set_pin, |app| app.parental_set_pin());
    on!(on_parental_unlock, |app| app.parental_unlock());
    on!(on_parental_lock, |app| app.parental_lock());
    on!(on_parental_remove_pin, |app| app.parental_remove_pin());
    on!(on_parental_save_words, |app| app.parental_save_words());
    on!(on_sync_enable, |app| app.sync_enable());
    on!(on_autodl_toggle, |app, enabled| app.auto_download_toggle(enabled));
    on!(on_autodl_set_ahead, |app, n| app.auto_download_set_ahead(n.max(1) as usize));
    on!(on_autodl_check, |app| app.auto_download_check(true));
    on!(on_up_next_set, |app, n| app.up_next_set(n.max(0) as u32));
    on!(on_appearance_set_accent, |app, i| app.set_accent(i.max(0) as usize));
    on!(on_appearance_set_poster, |app, i| app.set_poster_size(i.max(0) as usize));
    on!(on_guide_toggle_favorite, |app| app.guide_toggle_favorite());
    on!(on_guide_multiview, |app| app.guide_multiview());
    on!(on_guide_record_toggle, |app| app.guide_record_toggle());
    on!(on_guide_record, |app, minutes| app.guide_record(minutes));
    on!(on_play_multiview, |app| app.play_multiview(None));
    on!(on_player_multiview_select, |app, index| app.multiview_select(index.max(0) as usize));
    on!(on_sync_disable, |app| app.sync_disable());
    on!(on_sync_now, |app| app.sync_now(true));
    on!(on_sync_choose_folder, |app| app.sync_choose_folder());
    on!(on_pro_activate, |app| app.pro_activate());
    on!(on_pro_deactivate, |app| app.pro_deactivate());
    on!(on_pro_paste_license, |app| app.pro_paste_license());
    on!(on_backup_export, |app| app.backup_export());
    on!(on_backup_import, |app| app.backup_import());
    on!(on_open_backups_folder, |app| app.open_backups_folder());
    on!(on_diagnostics_share, |app| app.diagnostics_share());
    on!(on_diagnostics_clear, |app| app.diagnostics_clear());
    on!(on_continue_offline, |app| app.navigate(Page::Discover));
    on!(on_open_card, |app, card| app.open_card(&card));
    on!(on_hero_prev, |app| app.hero_step(-1));
    on!(on_hero_next, |app| app.hero_step(1));
    on!(on_hero_select, |app, index| app.hero_select(index.max(0) as usize));
    on!(on_remove_continue_watching, |app, card| app.remove_continue_watching(&card));

    on!(on_category_filter_edited, |app, text| app.filter_categories(&text));
    on!(on_grid_filter_edited, |app, text| app.filter_grid(&text));
    on!(on_select_category, |app, index| app.select_category(index.max(0) as usize));
    on!(on_set_columns, |app, columns| app.grid.set_columns(columns.max(1) as usize));

    on!(on_guide_watch_live, |app| app.guide_watch_live());
    on!(on_guide_select_day, |app, index| app.guide_select_day(index.max(0) as usize));
    on!(on_guide_play, |app, index| app.guide_play(index.max(0) as usize));
    on!(on_select_season, |app, index| app.select_season(index.max(0) as usize));
    on!(on_play_details, |app| app.play_details());
    on!(on_toggle_favorite, |app| app.toggle_favorite());
    on!(on_download_details, |app| app.download_details());
    on!(on_cancel_download_details, |app| app.cancel_download_details());
    on!(on_details_sources, |app| app.details_sources());
    on!(on_open_trailer, |app| app.open_trailer());
    on!(on_play_episode, |app, index| app.play_episode(index.max(0) as usize));
    on!(on_download_episode, |app, index| app.download_episode(index.max(0) as usize));
    on!(on_episode_sources, |app, index| app.episode_sources(index.max(0) as usize));
    on!(on_play_source, |app, index| app.play_source(index.max(0) as usize));
    on!(on_close_sources, |app| app.close_sources());

    on!(on_search_edited, |app, text| app.search_edited(&text));

    on!(on_download_action, |app, index, action| app.download_action(index.max(0) as usize, &action));
    on!(on_open_downloads_folder, |app| app.open_downloads_folder());

    on!(on_add_addon, |app| app.add_addon());
    on!(on_remove_addon, |app, index| app.remove_addon(index.max(0) as usize));
    store.on_open_url(|url| open_external(&url));

    on!(on_set_external_player, |app, external| app.set_external_player(external));
    on!(on_refresh_content, |app| app.refresh_content());
    on!(on_logout, |app| app.logout());
    store.on_open_data_dir(|| open_external(&crate::paths::data_dir().to_string_lossy()));

    on!(on_player_toggle_pause, |app| app.player.toggle_pause());
    on!(on_player_seek, |app, seconds| app.player.seek_to(seconds as f64));
    on!(on_player_seek_relative, |app, seconds| app.player.seek_relative(seconds as f64));
    on!(on_player_set_volume, |app, volume| app.player.set_volume(volume as f64));
    on!(on_player_toggle_mute, |app| app.player.toggle_mute());
    on!(on_player_next, |app| app.player.next());
    on!(on_player_previous, |app| app.player.previous());
    on!(on_player_cycle_audio, |app| app.player.cycle_audio());
    on!(on_player_cycle_subtitles, |app| app.player.cycle_subtitles());
    on!(on_player_open_tracks, |app, kind| {
        let kind_str = kind.to_string();
        let tracks = app.player.tracks(&kind_str);
        let rows: Vec<TrackOption> = tracks
            .into_iter()
            .map(|(id, label, active)| TrackOption {
                id: id as i32,
                label: label.into(),
                active,
            })
            .collect();
        let ui = app.ui();
        let store = ui.global::<Store>();
        store.set_player_tracks(slint::ModelRc::new(slint::VecModel::from(rows)));
        store.set_player_tracks_kind(kind);
    });
    on!(on_player_select_track, |app, id| {
        let ui = app.ui();
        let store = ui.global::<Store>();
        let kind = store.get_player_tracks_kind().to_string();
        if !kind.is_empty() {
            app.player.select_track(&kind, id as i64);
        }
        store.set_player_tracks_kind("".into());
    });
    on!(on_player_close_tracks, |app| {
        app.ui().global::<Store>().set_player_tracks_kind("".into());
    });
    on!(on_player_toggle_night_mode, |app| {
        let ui = app.ui();
        app.player.toggle_night_mode(&ui);
    });
    on!(on_player_toggle_dialogue_boost, |app| {
        let ui = app.ui();
        app.player.toggle_dialogue_boost(&ui);
    });
    on!(on_player_sub_delay, |app, delta| {
        let ui = app.ui();
        app.player.adjust_sub_delay(&ui, delta as f64);
    });
    on!(on_player_skip_segment, |app| {
        let ui = app.ui();
        app.player.skip_segment(&ui);
    });
    on!(on_player_toggle_fullscreen, |app| app.toggle_fullscreen());

    #[cfg(target_os = "android")]
    {
        let weak = ui.as_weak();
        crate::android::set_media_key_callback(std::sync::Arc::new(move |key_code| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                let store = ui.global::<Store>();
                let poke = || {
                    store.set_player_osd_poke(store.get_player_osd_poke().wrapping_add(1));
                };
                match key_code {
                    // KEYCODE_MEDIA_PLAY_PAUSE
                    85 => {
                        store.invoke_player_toggle_pause();
                        poke();
                    }
                    // KEYCODE_MEDIA_PLAY
                    126 => {
                        if store.get_player_paused() {
                            store.invoke_player_toggle_pause();
                        }
                        poke();
                    }
                    // KEYCODE_MEDIA_PAUSE
                    127 => {
                        if !store.get_player_paused() {
                            store.invoke_player_toggle_pause();
                        }
                        poke();
                    }
                    // KEYCODE_MEDIA_FAST_FORWARD
                    90 => {
                        store.invoke_player_seek_relative(30.0);
                        poke();
                    }
                    // KEYCODE_MEDIA_REWIND
                    89 => {
                        store.invoke_player_seek_relative(-10.0);
                        poke();
                    }
                    // KEYCODE_MEDIA_NEXT
                    87 => {
                        store.invoke_player_next();
                        poke();
                    }
                    // KEYCODE_MEDIA_PREVIOUS
                    88 => {
                        store.invoke_player_previous();
                        poke();
                    }
                    // KEYCODE_MEDIA_STOP
                    86 => {
                        store.invoke_back();
                    }
                    // KEYCODE_CAPTIONS
                    175 => {
                        if store.get_player_tracks_kind() == "sub" {
                            store.invoke_player_close_tracks();
                        } else {
                            store.invoke_player_open_tracks("sub".into());
                        }
                        poke();
                    }
                    // KEYCODE_MENU (82) / KEYCODE_INFO (165)
                    82 | 165 => {
                        poke();
                    }
                    _ => {}
                }
            });
        }));
    }
}
