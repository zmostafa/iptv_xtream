//! Settings → Sync across devices (Pro), and the automatic syncs after login and playback.

use super::app::App;
use super::runtime;
use super::Store;
use crate::pro::sync::{self, SyncKey, SyncReport};
use crate::pro::Feature;
use slint::ComponentHandle;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use zeroize::Zeroizing;

/// Hex of the key derived from the sync passphrase (the passphrase itself is never stored).
const KEY: &str = "sync_key";
/// Desktop: the folder path. iOS: the chosen folder's name (the app keeps a bookmark to it).
const FOLDER: &str = "sync_folder";

#[derive(Default)]
pub struct SyncState {
    running: Cell<bool>,
    again: Cell<bool>,
}

impl SyncState {
    pub fn running(&self) -> bool {
        self.running.get()
    }
}

fn default_folder() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
    if icloud.is_dir() {
        return icloud.join("Xtream");
    }
    dirs::document_dir().unwrap_or(home).join("Xtream Sync")
}

fn load_key(db: &crate::db::Database) -> Option<SyncKey> {
    let hex: String = db.get(KEY)?;
    let mut key = Zeroizing::new([0u8; 32]);
    if hex.len() != 64 {
        return None;
    }
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

/// Access to the sync folder for the duration of one sync.
struct Folder {
    path: PathBuf,
}

impl Folder {
    #[cfg(not(target_os = "ios"))]
    fn open(db: &crate::db::Database) -> Result<Folder, String> {
        let path = db.get::<String>(FOLDER).map(PathBuf::from).unwrap_or_else(default_folder);
        Ok(Folder { path })
    }

    #[cfg(target_os = "ios")]
    fn open(db: &crate::db::Database) -> Result<Folder, String> {
        if let Some(path) = crate::ios::sync_folder_begin() {
            return Ok(Folder { path });
        }
        // Debug builds: `XTREAM_ACTIONS=sync-folder:/some/path` stands in for the folder picker.
        #[cfg(debug_assertions)]
        if let Some(path) = db.get::<String>(FOLDER).filter(|f| f.starts_with('/')) {
            return Ok(Folder { path: path.into() });
        }
        let _ = db;
        Err("Choose a sync folder first (for example one in iCloud Drive).".to_string())
    }
}

#[cfg(target_os = "ios")]
impl Drop for Folder {
    fn drop(&mut self) {
        crate::ios::sync_folder_end();
    }
}

fn describe(report: &SyncReport) -> String {
    let time = chrono::Local::now().format("%H:%M");
    match (report.pulled, report.pushed) {
        (0, 0) => format!("Synced at {time}. Everything was already up to date."),
        (pulled, pushed) => format!("Synced at {time}: {pulled} changes from other devices, {pushed} sent."),
    }
}

impl App {
    pub fn show_sync(&self) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let enabled = load_key(&self.db).is_some();
        store.set_sync_enabled(enabled);
        store.set_sync_can_pick_folder(cfg!(target_os = "ios"));
        let folder = self.db.get::<String>(FOLDER);
        let folder = if cfg!(target_os = "ios") {
            folder.unwrap_or_default()
        } else {
            folder.unwrap_or_else(|| default_folder().display().to_string())
        };
        store.set_sync_folder(folder.into());
        if !enabled && store.get_sync_status().is_empty() {
            store.set_sync_status(
                "Pick up where you left off on any of your devices. Favourites, watched episodes, history and \
                 resume points travel in an encrypted file in a folder all your devices can reach, such as \
                 iCloud Drive or Dropbox."
                    .into(),
            );
        }
    }

    pub fn sync_choose_folder(&self) {
        #[cfg(target_os = "ios")]
        crate::ios::sync_pick_folder();
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    /// The iOS folder picker returned a folder.
    pub fn sync_folder_chosen(self: &Rc<Self>, name: String) {
        self.db.save(FOLDER, &name);
        self.db.flush();
        self.show_sync();
        if load_key(&self.db).is_some() {
            self.sync_now(true);
        }
    }

    pub fn sync_enable(self: &Rc<Self>) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        if !self.pro.borrow().allows(Feature::Sync) {
            store.set_sync_failed(true);
            store.set_sync_status(format!("{} is part of Xtream Pro.", Feature::Sync.name()).into());
            return;
        }
        let passphrase = Zeroizing::new(store.get_sync_passphrase().to_string());
        if !cfg!(target_os = "ios") {
            let folder = store.get_sync_folder().trim().to_string();
            if folder.is_empty() {
                store.set_sync_status("Enter the folder to keep the sync file in.".into());
                return;
            }
            self.db.save(FOLDER, &folder);
        }
        store.set_sync_busy(true);
        let app = self.clone();
        runtime::spawn_blocking(
            move || sync::derive_key(&passphrase),
            move |result| {
                let ui = app.ui();
                let store = ui.global::<Store>();
                store.set_sync_busy(false);
                match result {
                    Ok(key) => {
                        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
                        app.db.save(KEY, &hex);
                        app.db.flush();
                        store.set_sync_passphrase("".into());
                        app.show_sync();
                        if cfg!(target_os = "ios") && app.db.get::<String>(FOLDER).is_none() {
                            store.set_sync_status("Now choose the folder to keep the sync file in.".into());
                            app.sync_choose_folder();
                        } else {
                            app.sync_now(true);
                        }
                    }
                    Err(err) => {
                        store.set_sync_failed(true);
                        store.set_sync_status(err.to_string().into());
                    }
                }
            },
        );
    }

    pub fn sync_disable(&self) {
        self.db.remove(KEY);
        self.db.flush();
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_sync_failed(false);
        store.set_sync_status("Sync is off on this device. The sync file stays where it is.".into());
        self.show_sync();
    }

    /// Syncs if it's turned on; reports in Settings when `manual`.
    pub fn sync_now(self: &Rc<Self>, manual: bool) {
        if !self.pro.borrow().allows(Feature::Sync) {
            return;
        }
        let Some(key) = load_key(&self.db) else {
            return;
        };
        let creds = self.db.credentials();
        if creds.url.is_empty() || creds.username.is_empty() {
            return;
        }
        if self.sync.running.replace(true) {
            self.sync.again.set(true);
            return;
        }
        let ui = self.ui();
        let store = ui.global::<Store>();
        if manual {
            store.set_sync_busy(true);
        }
        let account = sync::account_id(&creds);
        let db = self.db.clone();
        let app = self.clone();
        runtime::spawn_blocking(
            move || {
                let folder = Folder::open(&db)?;
                sync::sync_with_folder(&db, &key, &folder.path, &account).map_err(|e| e.to_string())
            },
            move |result: Result<SyncReport, String>| {
                app.sync.running.set(false);
                let ui = app.ui();
                let store = ui.global::<Store>();
                store.set_sync_busy(false);
                match result {
                    Ok(report) => {
                        store.set_sync_failed(false);
                        store.set_sync_status(describe(&report).into());
                        if report.pulled > 0 {
                            app.library_changed();
                        }
                    }
                    Err(err) => {
                        store.set_sync_failed(true);
                        store.set_sync_status(format!("Sync failed: {err}").into());
                        if manual {
                            app.toast(format!("Sync failed: {err}"), true);
                        }
                    }
                }
                if app.sync.again.replace(false) {
                    app.sync_now(false);
                }
            },
        );
    }

    /// After playback: send the new resume point and watched marks to the other devices.
    pub fn sync_soon(self: &Rc<Self>) {
        self.sync_now(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_through_the_database() {
        let dir = std::env::temp_dir().join(format!("xtream-sync-key-{}", std::process::id()));
        let db = crate::db::Database::new(&dir);
        let key = sync::derive_key("a long passphrase").unwrap();
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        db.save(KEY, &hex);
        assert_eq!(load_key(&db).as_deref(), Some(&*key));
        db.save(KEY, &"zz".repeat(32));
        assert!(load_key(&db).is_none());
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
