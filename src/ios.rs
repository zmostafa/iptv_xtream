//! iOS entry point. The Xcode app's `main` calls [`xtream_ios_main`]; winit then calls
//! `UIApplicationMain` from here, so Rust owns the run loop, as on desktop.

use std::ffi::CStr;
use std::os::raw::c_char;
use std::path::PathBuf;

/// Starts the app. `data_dir` is the app's private, backed-up folder (UTF-8, NUL-terminated).
/// Returns 0 when the app exits normally.
///
/// # Safety
/// `data_dir` must be null or a valid NUL-terminated string that stays alive during the call.
#[no_mangle]
pub unsafe extern "C" fn xtream_ios_main(data_dir: *const c_char) -> i32 {
    if !data_dir.is_null() {
        let dir = CStr::from_ptr(data_dir).to_string_lossy().into_owned();
        crate::paths::set_data_dir(PathBuf::from(dir));
    }
    crate::diagnostics::init();
    match crate::ui::run() {
        Ok(()) => 0,
        Err(err) => {
            crate::diagnostics::record_crash(&format!("ui::run failed: {err}"));
            1
        }
    }
}

/// Appends a native iOS log line (e.g. from `NativePlayer.m`) to the shared debug log.
///
/// # Safety
/// `line` must be null or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn xtream_log_line(line: *const c_char) {
    if line.is_null() {
        return;
    }
    let text = CStr::from_ptr(line).to_string_lossy();
    crate::diagnostics::record_native_line(&text);
}

/// Records an uncaught native iOS exception into `last-crash.txt`.
///
/// # Safety
/// `text` must be null or a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn xtream_record_crash(text: *const c_char) {
    if text.is_null() {
        return;
    }
    let text = CStr::from_ptr(text).to_string_lossy();
    crate::diagnostics::record_crash(&text);
}

/// Position reports from the native player (packaging/ios/NativePlayer.m), on the main thread.
#[no_mangle]
pub extern "C" fn xtream_native_progress(index: std::os::raw::c_long, position: f64, duration: f64, closed: i32) {
    let index = usize::try_from(index).unwrap_or(0);
    let _ = slint::invoke_from_event_loop(move || {
        crate::ui::with_app(|app| app.player_progress(index, position, duration, closed != 0));
    });
}

/// The sync folder picker returned a folder (its display name).
///
/// # Safety
/// `name` must be null or a valid NUL-terminated string that stays alive during the call.
#[no_mangle]
pub unsafe extern "C" fn xtream_sync_folder_chosen(name: *const c_char) {
    if name.is_null() {
        return;
    }
    let name = CStr::from_ptr(name).to_string_lossy().into_owned();
    let _ = slint::invoke_from_event_loop(move || crate::ui::with_app(|app| app.sync_folder_chosen(name)));
}

extern "C" {
    fn xtream_sync_pick_folder();
    fn xtream_sync_begin() -> *mut c_char;
    fn xtream_sync_end();
}

pub fn sync_pick_folder() {
    // SAFETY: plain call; the picker is presented on the main queue.
    unsafe { xtream_sync_pick_folder() }
}

/// Starts access to the chosen sync folder and returns its path; pair with [`sync_folder_end`].
pub fn sync_folder_begin() -> Option<PathBuf> {
    // SAFETY: the C side returns a malloc'd, NUL-terminated string (or NULL), which is freed here.
    unsafe {
        let raw = xtream_sync_begin();
        if raw.is_null() {
            return None;
        }
        let path = CStr::from_ptr(raw).to_string_lossy().into_owned();
        xtream_native_free(raw);
        Some(PathBuf::from(path))
    }
}

pub fn sync_folder_end() {
    // SAFETY: plain call; stops access started by xtream_sync_begin (no-op otherwise).
    unsafe { xtream_sync_end() }
}

extern "C" {
    fn xtream_native_clipboard_text() -> *mut c_char;
    fn xtream_native_free(text: *mut c_char);
    fn xtream_native_share_file(path: *const c_char);
}

/// Opens the iOS share sheet for `path` (e.g. AirDrop, Mail, Files, Copy).
pub fn share_file(path: &std::path::Path) {
    if let Ok(cpath) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) {
        // SAFETY: the C side copies the path string before returning.
        unsafe { xtream_native_share_file(cpath.as_ptr()) }
    }
}

/// The text on the iOS pasteboard, if it holds any. Must be called on the main thread.
pub fn clipboard_text() -> Option<String> {
    // SAFETY: the C side returns a malloc'd, NUL-terminated string (or NULL), which is freed here.
    unsafe {
        let raw = xtream_native_clipboard_text();
        if raw.is_null() {
            return None;
        }
        let text = CStr::from_ptr(raw).to_string_lossy().into_owned();
        xtream_native_free(raw);
        Some(text)
    }
}
