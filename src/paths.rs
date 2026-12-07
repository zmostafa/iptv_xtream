//! Where the app keeps its database, image cache and downloads.
//!
//! Desktop: the platform data directory (`~/Library/Application Support/xtream`,
//! `~/.local/share/xtream`). Mobile: the app's private files directory, set by the platform
//! entry point through [`set_data_dir`] before anything is opened.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Cache folder used by versions before 0.4, relative to the working directory.
const LEGACY_DIR: &str = "iptv_cache";

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Overrides the data directory. Only the first call has an effect.
pub fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(dir);
}

pub fn data_dir() -> &'static Path {
    DATA_DIR.get_or_init(|| {
        let dir = std::env::var_os("XTREAM_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| dirs::data_dir().map(|d| d.join("xtream")))
            .unwrap_or_else(|| PathBuf::from(LEGACY_DIR));
        migrate_legacy(&dir);
        if let Err(err) = std::fs::create_dir_all(&dir) {
            log::error!("[PATHS] Could not create {}: {err}", dir.display());
        }
        dir
    })
}

pub fn database_dir() -> PathBuf {
    data_dir().join("db")
}

pub fn image_cache_dir() -> PathBuf {
    data_dir().join("images")
}

/// The image cache of versions before 0.5, deleted on start.
pub fn legacy_image_cache_dir() -> PathBuf {
    data_dir().join("image_cache")
}

pub fn downloads_dir() -> PathBuf {
    data_dir().join("downloads")
}

/// Encrypted backups. On iOS, the app's Documents folder (shown in the Files app, so backups can
/// be copied off the device); elsewhere the user's Documents folder.
pub fn backups_dir() -> PathBuf {
    if cfg!(target_os = "ios") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Documents").join("Backups");
        }
    }
    dirs::document_dir()
        .map(|d| d.join("Xtream Backups"))
        .unwrap_or_else(|| data_dir().join("backups"))
}

/// Where the backups folder is, in words the user recognises.
pub fn backups_dir_label() -> String {
    if cfg!(target_os = "ios") {
        return "Files › On My iPad › Xtream › Backups".into();
    }
    let dir = backups_dir();
    match dirs::home_dir().and_then(|home| dir.strip_prefix(home).ok().map(|rest| rest.to_path_buf())) {
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

/// The player's resume positions and temporary playlists.
pub fn player_dir() -> PathBuf {
    data_dir().join("player")
}

/// Moves `./iptv_cache` (database at its root) into the new layout the first time.
fn migrate_legacy(dir: &Path) {
    let legacy = Path::new(LEGACY_DIR);
    if dir.exists() || !legacy.join("db").exists() && !legacy.join("conf").exists() {
        return;
    }
    if let Err(err) = std::fs::create_dir_all(dir) {
        log::error!("[PATHS] Could not create {}: {err}", dir.display());
        return;
    }
    let moves = [
        (legacy.join("image_cache"), dir.join("image_cache")),
        (legacy.join("downloads"), dir.join("downloads")),
        (legacy.join("watch_later"), dir.join("player").join("watch_later")),
    ];
    for (from, to) in moves {
        if from.exists() {
            if let Some(parent) = to.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(err) = std::fs::rename(&from, &to) {
                log::warn!("[PATHS] Could not move {}: {err}", from.display());
            }
        }
    }
    // What's left at the legacy root is the sled database itself.
    match std::fs::rename(legacy, dir.join("db")) {
        Ok(()) => log::info!("[PATHS] Moved {LEGACY_DIR} to {}", dir.display()),
        Err(err) => log::warn!("[PATHS] Could not move the old database: {err}"),
    }
}
