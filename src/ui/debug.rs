//! Debug builds only: open a view from the environment and save a screenshot, so pages can
//! be checked without clicking through them.
//!
//! - `XTREAM_OPEN`: `discover`, `live`, `movies`, `series`, `search:<query>`, `library`,
//!   `downloads`, `stremio`, `settings`, `login`, `movie:<category>:<id>`,
//!   `series:<category>:<id>`, `stremio:<movie|series>:<imdb id>`, `play:<url or file>`,
//!   `login=<url> <user> <pass>` (for a local test server).
//! - `XTREAM_SCREENSHOT=out.png` (after `XTREAM_SCREENSHOT_AFTER` seconds, default 6) saves
//!   the window and quits.
//! - `XTREAM_WINDOW_SIZE=390x844` resizes the window (logical pixels).
//! - `XTREAM_ACTIONS=download,open:downloads` runs actions 2.5 s apart: `download`, `sources`,
//!   `play`, `episode-sources:<i>`, `download-episode:<i>`, `season:<i>`, `play-source:<i>`,
//!   `open:<view>`, `addon:<manifest url>`, `license:<token file>`, `license-remove`,
//!   `backup-export:<passphrase>`, `backup-import:<passphrase>`, `profile-add`, `profile:<id>`,
//!   `wait`, `back`, `stop`, `sync-folder:<path>`, `sync-enable:<passphrase>`, `sync-now`, `sync-off`.

use super::app::{App, Route, Target};
use super::{Page, Store};
use crate::player::PlayRequest;
use crate::stremio::MetaPreview;
use slint::ComponentHandle;
use std::rc::Rc;
use std::time::Duration;

pub fn start(app: &Rc<App>) {
    if let Some((w, h)) = std::env::var("XTREAM_WINDOW_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').map(|(w, h)| (w.parse::<f32>(), h.parse::<f32>())))
        .and_then(|(w, h)| Some((w.ok()?, h.ok()?)))
    {
        let weak = app.ui.clone();
        slint::Timer::single_shot(Duration::from_millis(1500), move || {
            if let Some(ui) = weak.upgrade() {
                ui.window().set_maximized(false);
                ui.window().set_size(slint::LogicalSize::new(w, h));
                log::info!("Window resized to {:?}", ui.window().size());
            }
        });
    }
    if let Ok(open) = std::env::var("XTREAM_OPEN") {
        let app = app.clone();
        // After the initial route settles.
        slint::Timer::single_shot(Duration::from_millis(300), move || open_view(&app, &open));
    }
    if let Ok(actions) = std::env::var("XTREAM_ACTIONS") {
        for (i, action) in actions.split(',').map(str::to_owned).enumerate() {
            let app = app.clone();
            slint::Timer::single_shot(Duration::from_millis(2500 * (i as u64 + 1)), move || run_action(&app, &action));
        }
    }
    if let Ok(path) = std::env::var("XTREAM_SCREENSHOT") {
        let after: f64 = std::env::var("XTREAM_SCREENSHOT_AFTER")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(6.0);
        let weak = app.ui.clone();
        slint::Timer::single_shot(Duration::from_secs_f64(after), move || {
            if let Some(ui) = weak.upgrade() {
                match ui.window().take_snapshot() {
                    Ok(buffer) => {
                        let saved = image::RgbaImage::from_raw(buffer.width(), buffer.height(), buffer.as_bytes().to_vec())
                            .map(|img| img.save(&path));
                        match saved {
                            Some(Ok(())) => log::info!("Saved screenshot to {path}"),
                            other => log::error!("Screenshot failed: {other:?}"),
                        }
                    }
                    Err(err) => log::error!("Screenshot failed: {err}"),
                }
            }
            let _ = slint::quit_event_loop();
        });
    }
}

fn run_action(app: &Rc<App>, action: &str) {
    let (name, arg) = action.split_once(':').unwrap_or((action, ""));
    let index = arg.parse().unwrap_or(0);
    match name {
        "download" => app.download_details(),
        "sources" => app.details_sources(),
        "play" => app.play_details(),
        "episode-sources" => app.episode_sources(index),
        "download-episode" => app.download_episode(index),
        "season" => app.select_season(index),
        "play-source" => app.play_source(index),
        "open" => open_view(app, arg),
        "addon" => {
            app.ui().global::<Store>().set_addon_url(arg.into());
            app.add_addon();
        }
        "license" => {
            let token = std::fs::read_to_string(arg).unwrap_or_default();
            app.ui().global::<Store>().set_pro_license_input(token.trim().into());
            app.pro_activate();
        }
        "license-remove" => app.pro_deactivate(),
        "profile-add" => app.add_profile(),
        "guide-play" => app.guide_play(index),
        "pin-set" | "pin-unlock" => {
            app.ui().global::<Store>().set_parental_pin_input(arg.into());
            if name == "pin-set" {
                app.parental_set_pin();
            } else {
                app.parental_unlock();
            }
        }
        "pin-remove" => app.parental_remove_pin(),
        "wait" => {}
        "back" => app.back(),
        "stop" => app.player.stop(),
        "autodl-on" => app.auto_download_toggle(true),
        "autodl-ahead" => app.auto_download_set_ahead(index),
        "series-favorite" => {
            if let Some((category, id)) = arg.split_once(':') {
                let id = id.parse().unwrap_or(0);
                if !app.db.is_favorite(crate::db::FavoriteKind::Series, id) {
                    app.db.toggle_favorite(crate::db::FavoriteKind::Series, category, id);
                }
            }
        }
        "accent" => app.set_accent(index),
        "poster" => app.set_poster_size(index),
        "multiview" => app.play_multiview(None),
        "multiview-audio" => app.multiview_select(index),
        "guide-favorite" => app.guide_toggle_favorite(),
        "record-menu" => app.guide_record_toggle(),
        "record" => app.guide_record(arg.parse().unwrap_or(1)),
        "scroll" => app.ui().global::<Store>().set_debug_scroll(index as f32),
        "sync-folder" => app.sync_folder_chosen(arg.into()),
        "sync-enable" => {
            app.ui().global::<Store>().set_sync_passphrase(arg.into());
            app.sync_enable();
        }
        "sync-now" => app.sync_now(true),
        "sync-off" => app.sync_disable(),
        "pin-words" => {
            app.ui().global::<Store>().set_parental_words(arg.replace(';', ",").into());
            app.parental_save_words();
        }
        "profile" => app.switch_profile(index as u32),
        "profile-remove" => app.remove_profile(index as u32),
        "backup-export" | "backup-import" => {
            app.ui().global::<Store>().set_backup_passphrase(arg.into());
            if name == "backup-export" {
                app.backup_export();
            } else {
                app.backup_import();
            }
        }
        _ => log::warn!("Unknown XTREAM_ACTIONS entry {action}"),
    }
}

fn open_view(app: &Rc<App>, open: &str) {
    if let Some((category, id)) = open.strip_prefix("guide:").and_then(|rest| rest.split_once(':')) {
        if let Some(stream) = app.db.get_live_stream(category, id.parse().unwrap_or(0)) {
            app.open_guide(&stream);
        }
        return;
    }
    if let Some(target) = open.strip_prefix("play:") {
        let title = std::path::Path::new(target)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| target.to_string());
        app.play(PlayRequest::single(title, target, None, false));
        return;
    }
    if let Some(form) = open.strip_prefix("login=") {
        let mut fields = form.split_whitespace();
        let ui = app.ui();
        let store = ui.global::<Store>();
        store.set_login_url(fields.next().unwrap_or_default().into());
        store.set_login_user(fields.next().unwrap_or_default().into());
        store.set_login_pass(fields.next().unwrap_or_default().into());
        app.login_from_form();
        return;
    }
    let parts: Vec<&str> = open.splitn(3, ':').collect();
    match parts[..] {
        ["discover"] => app.navigate(Page::Discover),
        ["live"] => app.navigate(Page::Live),
        ["movies"] => app.navigate(Page::Movies),
        ["series"] => app.navigate(Page::Series),
        ["library"] => app.navigate(Page::Library),
        ["downloads"] => app.navigate(Page::Downloads),
        ["stremio"] => app.navigate(Page::Stremio),
        ["settings"] => app.navigate(Page::Settings),
        ["login"] => app.navigate(Page::Login),
        ["search", query] => {
            app.ui().global::<Store>().set_search_text(query.into());
            app.navigate(Page::Search);
            app.search_edited(query);
        }
        ["movie", category, id] => {
            if let Some(movie) = app.db.get_individual_movie(category, id.parse().unwrap_or(0)) {
                app.push(Route::Details(Target::Movie(movie)));
            }
        }
        ["series", category, id] => {
            if let Some(series) = app.db.get_serie_info_for_serie(category, id.parse().unwrap_or(0)) {
                app.push(Route::Details(Target::Series(series)));
            }
        }
        ["stremio", kind, id] => app.push(Route::Details(Target::Stremio(MetaPreview {
            id: id.into(),
            kind: kind.into(),
            name: id.into(),
            ..Default::default()
        }))),
        _ => log::warn!("Unknown XTREAM_OPEN value {open}"),
    }
}
