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
    // stderr goes nowhere on iOS, so keep the last failure where it can be read back.
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(crate::paths::data_dir().join("last-crash.txt"))
        {
            let _ = writeln!(file, "{info}\n{}", std::backtrace::Backtrace::force_capture());
        }
    }));
    match crate::ui::run() {
        Ok(()) => 0,
        Err(err) => {
            let _ = std::fs::write(crate::paths::data_dir().join("last-crash.txt"), format!("{err}"));
            1
        }
    }
}

extern "C" {
    fn xtream_native_clipboard_text() -> *mut c_char;
    fn xtream_native_free(text: *mut c_char);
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
