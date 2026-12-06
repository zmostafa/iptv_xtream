//! Provider passwords in the OS keychain instead of the app database, so a copied data folder
//! or a stray backup of it doesn't carry them.
//!
//! macOS and iOS use the Keychain. Elsewhere, and when the Keychain refuses (an unsigned
//! simulator build has no keychain entitlement), callers keep the password in the database.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Set once the keychain refuses a write, so callers fall back without asking again.
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// Keychain service name of every entry.
#[cfg(any(target_os = "macos", target_os = "ios", test))]
const SERVICE: &str = "com.zyadmostafa.xtream";

/// Lookups are cached: the Keychain is slow-ish and asked often (every API client, every login).
fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The keychain account for a provider login.
pub fn account(url: &str, username: &str) -> String {
    let url = url.trim().trim_end_matches('/').to_lowercase();
    let host = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
    format!("{}@{host}", username.trim())
}

pub fn get(account: &str) -> Option<String> {
    if let Some(hit) = cache().lock().ok()?.get(account) {
        return hit.clone();
    }
    let value = backend::get(account);
    if let Ok(mut cache) = cache().lock() {
        cache.insert(account.to_string(), value.clone());
    }
    value
}

/// Stores `secret`; false when there's no keychain to store it in.
pub fn set(account: &str, secret: &str) -> bool {
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return false;
    }
    if get(account).as_deref() == Some(secret) {
        return true;
    }
    let stored = backend::set(account, secret);
    if !stored {
        UNAVAILABLE.store(true, Ordering::Relaxed);
    }
    if let Ok(mut cache) = cache().lock() {
        if stored {
            cache.insert(account.to_string(), Some(secret.to_string()));
        } else {
            cache.remove(account);
        }
    }
    stored
}

pub fn delete(account: &str) {
    backend::delete(account);
    if let Ok(mut cache) = cache().lock() {
        cache.insert(account.to_string(), None);
    }
}

#[cfg(all(any(target_os = "macos", target_os = "ios"), not(test)))]
mod backend {
    use super::SERVICE;
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    /// Debug desktop builds are re-signed on every build, and macOS would ask to allow each new
    /// binary into the old entries; keep them out of the Keychain unless asked.
    fn enabled() -> bool {
        !(cfg!(all(debug_assertions, target_os = "macos")) && std::env::var_os("XTREAM_KEYCHAIN").is_none())
    }

    pub fn get(account: &str) -> Option<String> {
        if !enabled() {
            return None;
        }
        let bytes = get_generic_password(SERVICE, account).ok()?;
        String::from_utf8(bytes).ok()
    }

    pub fn set(account: &str, secret: &str) -> bool {
        if !enabled() {
            return false;
        }
        match set_generic_password(SERVICE, account, secret.as_bytes()) {
            Ok(()) => true,
            Err(err) => {
                log::warn!("[Keychain] Could not store the password ({}); keeping it in the app database", err.code());
                false
            }
        }
    }

    pub fn delete(account: &str) {
        if enabled() {
            let _ = delete_generic_password(SERVICE, account);
        }
    }
}

#[cfg(test)]
mod backend {
    use std::collections::HashMap;
    use std::sync::Mutex;

    static FAKE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    pub fn get(account: &str) -> Option<String> {
        let _ = super::SERVICE;
        FAKE.lock().unwrap().as_ref()?.get(account).cloned()
    }

    pub fn set(account: &str, secret: &str) -> bool {
        FAKE.lock().unwrap().get_or_insert_with(HashMap::new).insert(account.into(), secret.into());
        true
    }

    pub fn delete(account: &str) {
        if let Some(map) = FAKE.lock().unwrap().as_mut() {
            map.remove(account);
        }
    }
}

#[cfg(all(not(any(target_os = "macos", target_os = "ios")), not(test)))]
mod backend {
    pub fn get(_account: &str) -> Option<String> {
        None
    }

    pub fn set(_account: &str, _secret: &str) -> bool {
        false
    }

    pub fn delete(_account: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_ignore_scheme_case_and_slashes() {
        assert_eq!(account("http://Panel.example:8080/", " demo "), "demo@panel.example:8080");
        assert_eq!(account("panel.example:8080", "demo"), "demo@panel.example:8080");
    }

    #[test]
    fn set_get_delete() {
        let acct = account("http://secrets-test.example", "unit");
        assert!(set(&acct, "hunter2"));
        assert_eq!(get(&acct).as_deref(), Some("hunter2"));
        delete(&acct);
        assert_eq!(get(&acct), None);
    }
}
