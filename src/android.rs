//! Android entry point. `packaging/android` loads the `libxtream.so` built from this crate into a
//! `NativeActivity`, which calls `android_main`. Slint owns the window and the event loop; the
//! rest is the same Rust core as desktop and iOS.

use slint::android::AndroidApp;

#[no_mangle]
fn android_main(app: AndroidApp) {
    // The app's private files folder: database, image cache, downloads.
    if let Some(dir) = app.internal_data_path() {
        crate::paths::set_data_dir(dir.join("xtream"));
    }
    crate::diagnostics::init();
    if let Err(err) = slint::android::init(app) {
        crate::diagnostics::record_crash(&format!("slint android init failed: {err}"));
        return;
    }
    // Must run before any HTTPS request (the UI starts loading right away).
    if let Err(err) = init_tls_verifier() {
        crate::diagnostics::record_crash(&format!("TLS verifier init failed: {err}"));
    }
    if let Err(err) = crate::ui::run() {
        crate::diagnostics::record_crash(&format!("ui::run failed: {err}"));
    }
}

/// Hands rustls-platform-verifier the JVM and the activity, so HTTPS uses Android's trust store.
fn init_tls_verifier() -> Result<(), String> {
    use jni::objects::JObject;
    use std::mem::ManuallyDrop;

    let ctx = ndk_context::android_context();
    // SAFETY: the VM pointer comes from the running Android process and stays valid for its lifetime.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
    vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        // SAFETY: the activity reference belongs to Android. ManuallyDrop keeps us from deleting it.
        let activity = ManuallyDrop::new(unsafe { JObject::from_raw(env, ctx.context().cast()) });
        let context = env.new_local_ref(&*activity)?;
        rustls_platform_verifier::android::init_with_env(env, context)
            .map_err(|_| jni::errors::Error::JniCall(jni::errors::JniError::Unknown))
    })
    .map_err(|err| err.to_string())
}
