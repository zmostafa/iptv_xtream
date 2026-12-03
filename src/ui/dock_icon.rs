//! The Dock icon. A bare binary (`cargo run`) shows the generic Terminal icon, because macOS only
//! reads the icon from an `.app` bundle. Setting it from code makes dev runs show the app icon too.

#[cfg(target_os = "macos")]
pub fn set() {
    use objc2::ClassType;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};

    const ICON: &[u8] = include_bytes!("../../assets/icon/app-icon-1024.png");

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(ICON);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        log::warn!("[UI] Could not decode the Dock icon");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

#[cfg(not(target_os = "macos"))]
pub fn set() {}
