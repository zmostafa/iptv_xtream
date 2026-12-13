//! iOS playback. The request is handed to the native player (VLCKit), implemented in
//! `packaging/ios/NativePlayer.m` and linked into the app. It shows its own full-screen view with
//! controls, so nothing is rendered by Slint while a video plays.

use super::PlayRequest;
use std::ffi::CString;
use std::os::raw::c_char;

extern "C" {
    fn xtream_native_play(request_json: *const c_char);
    fn xtream_native_stop();
    fn xtream_native_open_url(url: *const c_char);
}

/// Presents the player for `request` (or replaces what it is playing).
pub fn play(request: &PlayRequest) -> Result<(), String> {
    let image = |url: &str, size| {
        let file = crate::ui::cached_image_file(url, size).map(|p| p.to_string_lossy().into_owned());
        serde_json::json!({ "url": url, "file": file.unwrap_or_default() })
    };
    let items: Vec<_> = request
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            serde_json::json!({
                "url": item.url,
                "title": item.title,
                "subtitle": request.episode_label(i as i64),
                "resume": item.resume,
                "thumbnail": image(&item.thumbnail, crate::ui::ImageSize::Thumb),
            })
        })
        .collect();
    let json = serde_json::json!({
        "title": request.title,
        "backdrop": image(&request.artwork.backdrop, crate::ui::ImageSize::Backdrop),
        "logo": image(&request.artwork.logo, crate::ui::ImageSize::Title),
        "live": request.live,
        "up_next": crate::player::up_next_seconds(),
        "start": request.start,
        "multiview": request.multiview,
        "items": items,
    })
    .to_string();
    log::debug!("[PLAYER] native request {json}");
    let json = CString::new(json).map_err(|e| e.to_string())?;
    // SAFETY: the pointer is valid for the call; the native side copies what it needs.
    unsafe { xtream_native_play(json.as_ptr()) };
    Ok(())
}

pub fn stop() {
    // SAFETY: no arguments.
    unsafe { xtream_native_stop() };
}

/// Opens a link in the system browser or the app that handles it.
pub fn open_url(url: &str) {
    if let Ok(url) = CString::new(url) {
        // SAFETY: the pointer is valid for the call; the native side copies the string.
        unsafe { xtream_native_open_url(url.as_ptr()) };
    }
}
