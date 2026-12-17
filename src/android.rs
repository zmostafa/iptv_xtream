//! Android entry point. `packaging/android` loads the `libxtream.so` built from this crate into a
//! `NativeActivity`, which calls `android_main`. Slint owns the window and the event loop; the
//! rest is the same Rust core as desktop and iOS.
//!
//! Video plays in libmpv, drawn into the Slint window like on desktop (`player::embedded`). This file
//! covers what Android needs around it: the JVM for FFmpeg's hardware decoding, keeping the screen on
//! during playback, and opening links.

use jni::objects::{JClass, JObject, JValue};
use jni::{jni_sig, jni_str, JavaVM};
use slint::android::AndroidApp;
use std::ffi::{c_char, c_int, c_void, CString};
use std::mem::ManuallyDrop;

/// The app's package, where the Java helper `ScreenAwake` lives.
const PACKAGE: &str = "com.ziadmostafa.xtream";

#[link(name = "dl")]
extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;
const RTLD_NOLOAD: c_int = 4;

#[no_mangle]
fn android_main(app: AndroidApp) {
    // The NativeActivity itself (not the Application context that `ndk_context` gives), for calls that
    // need an Activity, such as changing its window flags.
    ACTIVITY.store(app.activity_as_ptr() as usize, std::sync::atomic::Ordering::Release);
    // The app's private files folder: database, image cache, downloads.
    if let Some(dir) = app.internal_data_path() {
        let data_dir = dir.join("xtream");
        crate::paths::set_data_dir(data_dir.clone());
        setup_arabic_fallback_font(&data_dir);
    }
    crate::diagnostics::init();
    if let Err(err) = slint::android::init(app) {
        crate::diagnostics::record_crash(&format!("slint android init failed: {err}"));
        return;
    }
    let _ = suppress_startup_keyboard();
    let _ = init_video_surface();
    // Must run before any HTTPS request (the UI starts loading right away).
    if let Err(err) = init_tls_verifier() {
        crate::diagnostics::record_crash(&format!("TLS verifier init failed: {err}"));
    }
    if let Err(err) = crate::ui::run() {
        crate::diagnostics::record_crash(&format!("ui::run failed: {err}"));
    }
}

/// Registers Android's Roboto family plus our bundled `NotoSansArabic-Regular.ttf` in
/// `SLINT_FONT_PATH` before Slint builds its font collection.
///
/// Older Android TV ROMs (such as Shield TV / Android 11) omit `postScriptName` in
/// `/system/etc/fonts.xml`, which causes fontique to drop the system Arabic fallback font.
/// Setting `SLINT_FONT_PATH` explicitly puts Roboto first and Noto Sans Arabic right after it in
/// the fallback chain, giving full HarfBuzz/Parley Arabic shaping and RTL bidi.
fn setup_arabic_fallback_font(data_dir: &std::path::Path) {
    const ARABIC_FONT: &[u8] = include_bytes!("../assets/NotoSansArabic-Regular.ttf");
    const SUBTITLE_FONT: &[u8] = include_bytes!("../assets/Inter.ttf");
    let fonts_dir = data_dir.join("fonts");
    let _ = std::fs::create_dir_all(&fonts_dir);
    let arabic_path = fonts_dir.join("NotoSansArabic-Regular.ttf");
    if !arabic_path.is_file() {
        let _ = std::fs::write(&arabic_path, ARABIC_FONT);
    }
    let subtitle_font_path = fonts_dir.join("Inter.ttf");
    if !subtitle_font_path.is_file() {
        let _ = std::fs::write(&subtitle_font_path, SUBTITLE_FONT);
    }

    let mut paths: Vec<std::path::PathBuf> = [
        "/system/fonts/Roboto-Regular.ttf",
        "/system/fonts/Roboto-Medium.ttf",
        "/system/fonts/Roboto-Bold.ttf",
    ]
    .into_iter()
    .map(std::path::PathBuf::from)
    .filter(|p| p.is_file())
    .collect();

    if subtitle_font_path.is_file() {
        paths.push(subtitle_font_path);
    }

    if arabic_path.is_file() {
        paths.push(arabic_path);
    } else if std::path::Path::new("/system/fonts/NotoNaskhArabic-Regular.ttf").is_file() {
        paths.push(std::path::PathBuf::from("/system/fonts/NotoNaskhArabic-Regular.ttf"));
    }

    for extra in [
        "/system/fonts/NotoColorEmoji.ttf",
        "/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf",
        "/system/fonts/NotoSansSymbols-Regular-Subsetted2.ttf",
    ] {
        let p = std::path::PathBuf::from(extra);
        if p.is_file() {
            paths.push(p);
        }
    }

    if let Ok(joined) = std::env::join_paths(&paths) {
        // SAFETY: called once at startup on the main thread before Slint or worker threads spawn.
        unsafe { std::env::set_var("SLINT_FONT_PATH", joined) };
    }

    // Give libass/fontconfig a valid config and writable cache directory so libmpv doesn't stall
    // or log "Fontconfig error: Cannot load default config file / No writable cache directories".
    let fc_dir = data_dir.join("fontconfig");
    let fc_cache = fc_dir.join("cache");
    let _ = std::fs::create_dir_all(&fc_cache);
    let fc_conf = fc_dir.join("fonts.conf");
    if !fc_conf.is_file() {
        let conf = format!(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n  <dir>/system/fonts</dir>\n  <dir>{}</dir>\n  <cachedir>{}</cachedir>\n</fontconfig>\n",
            fonts_dir.display(),
            fc_cache.display(),
        );
        let _ = std::fs::write(&fc_conf, conf);
    }
    // SAFETY: called once at startup on the main thread before libmpv or worker threads spawn.
    unsafe {
        std::env::set_var("FONTCONFIG_FILE", &fc_conf);
        std::env::set_var("XDG_CACHE_HOME", &fc_dir);
    }
}

/// Hands rustls-platform-verifier the JVM and the activity, so HTTPS uses Android's trust store.
fn init_tls_verifier() -> Result<(), String> {
    use jni::objects::JObject;

    let ctx = ndk_context::android_context();
    // SAFETY: the VM pointer comes from the running Android process and stays valid for its lifetime.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
    vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        // SAFETY: the activity reference belongs to Android. ManuallyDrop keeps us from deleting it.
        let activity = ManuallyDrop::new(unsafe { JObject::from_raw(env, ctx.context().cast()) });
        let context = env.new_local_ref(&*activity)?;
        rustls_platform_verifier::android::init_with_env(env, context)
            .map_err(|_| jni::errors::Error::JniCall(jni::errors::JniError::Unknown))
    })
    .map_err(|err| err.to_string())
}

/// The NativeActivity instance (a global reference kept by android-activity), set in `android_main`.
static ACTIVITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Runs `f` with the JVM environment and the running `Activity`.
fn with_activity<T>(
    f: impl FnOnce(&mut jni::Env, &JObject) -> jni::errors::Result<T>,
) -> Result<T, String> {
    let ctx = ndk_context::android_context();
    let activity_ptr = ACTIVITY.load(std::sync::atomic::Ordering::Acquire) as *mut c_void;
    if activity_ptr.is_null() {
        return Err("the activity isn't known yet".into());
    }
    // SAFETY: the VM pointer comes from the running Android process and stays valid for its lifetime.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
    vm.attach_current_thread(|env| -> jni::errors::Result<T> {
        // SAFETY: the activity reference belongs to Android. ManuallyDrop keeps us from deleting it.
        let activity = ManuallyDrop::new(unsafe { JObject::from_raw(env, activity_ptr.cast()) });
        f(env, &activity)
    })
    .map_err(|err| err.to_string())
}

/// `Intent.FLAG_ACTIVITY_NEW_TASK`, needed when `startActivity` is called on a non-Activity `Context`.
const FLAG_ACTIVITY_NEW_TASK: i32 = 0x1000_0000;

/// Keeps the screen awake (or lets it sleep again). Playback calls this when a video starts and stops.
pub fn set_screen_awake(on: bool) -> Result<(), String> {
    with_activity(|env, activity| {
        let loader = env
            .call_method(activity, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?
            .l()?;
        let name = env.new_string(format!("{PACKAGE}.ScreenAwake"))?;
        let class_object = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        // SAFETY: `loadClass` returned a `java.lang.Class`, so the object is a `JClass`.
        let class = unsafe { JClass::from_raw(env, class_object.into_raw()) };
        env.call_static_method(
            &class,
            jni_str!("set"),
            jni_sig!("(Landroid/app/Activity;Z)V"),
            &[JValue::Object(activity), JValue::Bool(on)],
        )?;
        Ok(())
    })
}

/// Prevents Slint's hidden IME EditText from stealing initial Android View focus and flashing the
/// soft keyboard on TV when the Activity launches.
fn suppress_startup_keyboard() -> Result<(), String> {
    with_activity(|env, activity| {
        let loader = env
            .call_method(activity, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?
            .l()?;
        let name = env.new_string(format!("{PACKAGE}.ScreenAwake"))?;
        let class_object = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        // SAFETY: `loadClass` returned a `java.lang.Class`, so the object is a `JClass`.
        let class = unsafe { JClass::from_raw(env, class_object.into_raw()) };
        env.call_static_method(
            &class,
            jni_str!("suppressStartupKeyboard"),
            jni_sig!("(Landroid/app/Activity;)V"),
            &[JValue::Object(activity)],
        )?;
        Ok(())
    })
}

/// FFmpeg's MediaCodec decoder (used by libmpv's hardware decoding) needs the JavaVM registered with it.
/// libmpv-android's own JNI loader does this, which this app doesn't load, so it's done here. Must run
/// after libmpv is loaded; if the symbol is missing, playback still works in software.
pub fn register_ffmpeg_java_vm() {
    let ctx = ndk_context::android_context();
    let Ok(name) = CString::new("libavcodec.so") else {
        return;
    };
    // SAFETY: RTLD_NOLOAD only returns a handle for a library that's already loaded (libmpv's dependency).
    let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW | RTLD_NOLOAD) };
    if handle.is_null() {
        log::warn!("[PLAYER] libavcodec isn't loaded; hardware decoding is unavailable");
        return;
    }
    let Ok(symbol) = CString::new("av_jni_set_java_vm") else {
        return;
    };
    // SAFETY: the symbol has the FFmpeg signature `int av_jni_set_java_vm(void *vm, void *log_ctx)`.
    let set_vm = unsafe { dlsym(handle, symbol.as_ptr()) };
    if set_vm.is_null() {
        log::warn!("[PLAYER] av_jni_set_java_vm is missing; hardware decoding is unavailable");
        return;
    }
    let set_vm: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int = unsafe { std::mem::transmute(set_vm) };
    // SAFETY: the VM pointer comes from the running process and stays valid for its lifetime.
    unsafe { set_vm(ctx.vm().cast(), std::ptr::null_mut()) };
}

/// Opens `url` with the app that handles it (the browser, usually).
pub fn open_url(url: &str) -> Result<(), String> {
    with_activity(|env, activity| {
        let text = env.new_string(url)?;
        let uri = env
            .call_static_method(
                jni_str!("android/net/Uri"),
                jni_str!("parse"),
                jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                &[JValue::Object(&text)],
            )?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        env.call_method(
            &intent,
            jni_str!("addFlags"),
            jni_sig!("(I)Landroid/content/Intent;"),
            &[JValue::Int(FLAG_ACTIVITY_NEW_TASK)],
        )?;
        env.call_method(
            activity,
            jni_str!("startActivity"),
            jni_sig!("(Landroid/content/Intent;)V"),
            &[JValue::Object(&intent)],
        )?;
        Ok(())
    })
}

/// Native `SurfaceView` lifecycle state for zero-copy HDR10/HLG/Dolby Vision playback via `libmpv`.
#[derive(Clone, Copy, Debug)]
pub enum SurfaceEvent {
    Created(i64),
    Changed(i32, i32),
    Destroyed,
}

static VIDEO_SURFACE_WID: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static VIDEO_SURFACE_SIZE: std::sync::Mutex<(i32, i32)> = std::sync::Mutex::new((0, 0));
static VIDEO_SURFACE_CB: std::sync::Mutex<Option<std::sync::Arc<dyn Fn(SurfaceEvent) + Send + Sync>>> =
    std::sync::Mutex::new(None);

pub fn set_surface_callback(cb: std::sync::Arc<dyn Fn(SurfaceEvent) + Send + Sync>) {
    *VIDEO_SURFACE_CB.lock().unwrap() = Some(cb.clone());
    let wid = VIDEO_SURFACE_WID.load(std::sync::atomic::Ordering::Acquire);
    if wid != 0 {
        cb(SurfaceEvent::Created(wid));
        let (w, h) = *VIDEO_SURFACE_SIZE.lock().unwrap();
        if w > 0 && h > 0 {
            cb(SurfaceEvent::Changed(w, h));
        }
    }
}

pub fn current_video_surface_wid() -> i64 {
    VIDEO_SURFACE_WID.load(std::sync::atomic::Ordering::Acquire)
}

pub fn init_video_surface() -> Result<(), String> {
    with_activity(|env, activity| {
        let loader = env
            .call_method(activity, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?
            .l()?;
        let name = env.new_string(format!("{PACKAGE}.VideoSurface"))?;
        let class_object = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        let class = unsafe { JClass::from_raw(env, class_object.into_raw()) };
        env.call_static_method(
            &class,
            jni_str!("attach"),
            jni_sig!("(Landroid/app/Activity;)V"),
            &[JValue::Object(activity)],
        )?;
        Ok(())
    })
}

pub fn set_video_surface_visible(visible: bool) -> Result<(), String> {
    with_activity(|env, activity| {
        let loader = env
            .call_method(activity, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?
            .l()?;
        let name = env.new_string(format!("{PACKAGE}.VideoSurface"))?;
        let class_object = env
            .call_method(
                &loader,
                jni_str!("loadClass"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                &[JValue::Object(&name)],
            )?
            .l()?;
        let class = unsafe { JClass::from_raw(env, class_object.into_raw()) };
        env.call_static_method(
            &class,
            jni_str!("setVisible"),
            jni_sig!("(Landroid/app/Activity;Z)V"),
            &[JValue::Object(activity), JValue::Bool(visible)],
        )?;
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_ziadmostafa_xtream_VideoSurface_onSurfaceCreated(
    env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
    surface: jni::sys::jobject,
) {
    if env.is_null() || surface.is_null() {
        return;
    }
    let global = ((*(*env)).v1_2.NewGlobalRef)(env, surface);
    let wid = global as usize as i64;
    let old = VIDEO_SURFACE_WID.swap(wid, std::sync::atomic::Ordering::AcqRel);
    if old != 0 {
        ((*(*env)).v1_2.DeleteGlobalRef)(env, old as usize as jni::sys::jobject);
    }
    log::info!("[PLAYER] Android native HDR Surface created (wid=0x{wid:x})");
    if let Some(cb) = VIDEO_SURFACE_CB.lock().unwrap().clone() {
        cb(SurfaceEvent::Created(wid));
    }
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_ziadmostafa_xtream_VideoSurface_onSurfaceChanged(
    _env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
    width: jni::sys::jint,
    height: jni::sys::jint,
) {
    *VIDEO_SURFACE_SIZE.lock().unwrap() = (width, height);
    if let Some(cb) = VIDEO_SURFACE_CB.lock().unwrap().clone() {
        cb(SurfaceEvent::Changed(width, height));
    }
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_ziadmostafa_xtream_VideoSurface_onSurfaceDestroyed(
    env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
) {
    let old = VIDEO_SURFACE_WID.swap(0, std::sync::atomic::Ordering::AcqRel);
    log::info!("[PLAYER] Android native HDR Surface destroyed");
    if let Some(cb) = VIDEO_SURFACE_CB.lock().unwrap().clone() {
        cb(SurfaceEvent::Destroyed);
    }
    if old != 0 && !env.is_null() {
        ((*(*env)).v1_2.DeleteGlobalRef)(env, old as usize as jni::sys::jobject);
    }
}

static PLAYER_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MEDIA_KEY_CB: std::sync::Mutex<Option<std::sync::Arc<dyn Fn(i32) + Send + Sync>>> =
    std::sync::Mutex::new(None);

pub fn set_player_active(active: bool) {
    PLAYER_ACTIVE.store(active, std::sync::atomic::Ordering::Release);
}

pub fn set_media_key_callback(cb: std::sync::Arc<dyn Fn(i32) + Send + Sync>) {
    *MEDIA_KEY_CB.lock().unwrap() = Some(cb);
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_ziadmostafa_xtream_MainActivity_isPlayerActive(
    _env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
) -> jni::sys::jboolean {
    PLAYER_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
}

#[no_mangle]
pub unsafe extern "system" fn Java_com_ziadmostafa_xtream_MainActivity_onMediaKey(
    _env: *mut jni::sys::JNIEnv,
    _class: jni::sys::jclass,
    key_code: jni::sys::jint,
) -> jni::sys::jboolean {
    if !PLAYER_ACTIVE.load(std::sync::atomic::Ordering::Acquire) {
        return false;
    }
    if let Some(cb) = MEDIA_KEY_CB.lock().unwrap().clone() {
        cb(key_code);
        return true;
    }
    false
}
