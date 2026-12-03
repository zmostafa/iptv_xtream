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
    match crate::ui::run() {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("xtream: {err}");
            1
        }
    }
}
