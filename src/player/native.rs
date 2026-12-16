//! Hands playback to the platform's own player, which shows its own full-screen view with controls,
//! so nothing is rendered by Slint while a video plays. iOS only: VLCKit, implemented in
//! `packaging/ios/NativePlayer.m` and linked into the app. It reads the request JSON and reports
//! progress back to the app (`player_progress`). Android plays in libmpv inside the Slint window.

#[cfg(target_os = "ios")]
use super::PlayRequest;

#[cfg(target_os = "ios")]
use std::ffi::CString;
#[cfg(target_os = "ios")]
use std::os::raw::c_char;

#[cfg(target_os = "ios")]
extern "C" {
    fn xtream_native_play(request_json: *const c_char);
    fn xtream_native_stop();
    fn xtream_native_open_url(url: *const c_char);
}

/// The request as JSON, in the format the native player reads.
#[cfg(target_os = "ios")]
fn request_json(request: &PlayRequest) -> String {
    let image = |url: &str, size| {
        let file = crate::ui::cached_image_file(url, size).map(|p| p.to_string_lossy().into_owned());
        serde_json::json!({ "url": url, "file": file.unwrap_or_default() })
    };
    let items: Vec<_> = request
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let headers: serde_json::Map<String, serde_json::Value> = item
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect();
            serde_json::json!({
                "url": item.url,
                "title": item.title,
                "subtitle": request.episode_label(i as i64),
                "resume": item.resume,
                "thumbnail": image(&item.thumbnail, crate::ui::ImageSize::Thumb),
                "headers": headers,
            })
        })
        .collect();
    serde_json::json!({
        "title": request.title,
        "backdrop": image(&request.artwork.backdrop, crate::ui::ImageSize::Backdrop),
        "logo": image(&request.artwork.logo, crate::ui::ImageSize::Title),
        "live": request.live,
        "up_next": crate::player::up_next_seconds(),
        "start": request.start,
        "multiview": request.multiview,
        "items": items,
    })
    .to_string()
}

/// Presents the player for `request` (or replaces what it is playing).
#[cfg(target_os = "ios")]
pub fn play(request: &PlayRequest) -> Result<(), String> {
    let json = request_json(request);
    // The JSON holds stream URLs, which carry the account's credentials: log a summary only.
    log::debug!("[PLAYER] native request: {} item(s), live={}", request.items.len(), request.live);
    let json = CString::new(json).map_err(|e| e.to_string())?;
    // SAFETY: the pointer is valid for the call; the native side copies what it needs.
    unsafe { xtream_native_play(json.as_ptr()) };
    Ok(())
}

#[cfg(target_os = "ios")]
pub fn stop() {
    // SAFETY: no arguments.
    unsafe { xtream_native_stop() };
}

/// Opens a link in the system browser or the app that handles it.
pub fn open_url(url: &str) {
    #[cfg(target_os = "ios")]
    {
        if let Ok(url) = CString::new(url) {
            // SAFETY: the pointer is valid for the call; the native side copies the string.
            unsafe { xtream_native_open_url(url.as_ptr()) };
        }
    }
    #[cfg(target_os = "android")]
    {
        if let Err(err) = crate::android::open_url(url) {
            log::warn!("Could not open {url}: {err}");
        }
    }
}
