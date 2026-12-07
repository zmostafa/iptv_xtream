//! Settings → Xtream Pro: licence activation and encrypted backups.

use super::app::{open_external, system_clipboard_text, App};
use super::runtime;
use super::settings::format_date;
use super::Store;
use crate::paths;
use crate::pro::{backup, Feature};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

const BACKUP_EXTENSION: &str = "xtb";

impl App {
    pub fn show_pro(&self) {
        let pro = self.pro.borrow();
        let status = match (pro.license(), pro.is_pro()) {
            (Some(license), _) => {
                let until = license
                    .expires
                    .map(|at| format!(" until {}", format_date(at)))
                    .unwrap_or_else(|| ", lifetime".into());
                format!("Pro is active. Licensed to {}{until}.", license.name)
            }
            (None, true) if cfg!(feature = "full") => "This build includes every Pro feature.".into(),
            (None, true) => "Pro is unlocked for testing (XTREAM_PRO=1, debug build).".into(),
            (None, false) => "You're on the free version. A Pro licence unlocks profiles, the TV guide, \
                              sync, multi-view, recording and more."
                .into(),
        };
        let ui = self.ui();
        let store = ui.global::<Store>();
        store.set_pro_active(pro.is_pro());
        store.set_pro_licensed(pro.license().is_some());
        store.set_pro_status(status.into());
        store.set_backup_folder(paths::backups_dir_label().into());
    }

    pub fn pro_activate(&self) {
        let ui = self.ui();
        let store = ui.global::<Store>();
        let token = store.get_pro_license_input().to_string();
        let result = self.pro.borrow_mut().activate(&self.db, &token, now_secs()).map(|l| l.name.clone());
        match result {
            Ok(name) => {
                store.set_pro_license_input("".into());
                store.set_pro_error("".into());
                self.toast(format!("Xtream Pro activated. Thank you, {name}!"), false);
            }
            Err(err) => store.set_pro_error(err.to_string().into()),
        }
        self.show_pro();
        self.apply_appearance();
    }

    pub fn pro_deactivate(&self) {
        self.pro.borrow_mut().deactivate(&self.db);
        self.ui().global::<Store>().set_backup_status("".into());
        self.show_pro();
        self.apply_appearance();
    }

    pub fn pro_paste_license(&self) {
        if let Some(text) = system_clipboard_text() {
            self.ui().global::<Store>().set_pro_license_input(text.trim().into());
        }
    }

    /// Takes the passphrase out of the form, so it doesn't stay on screen or in memory longer
    /// than needed.
    fn take_passphrase(&self) -> Option<String> {
        if !self.pro.borrow().allows(Feature::EncryptedBackup) {
            return None;
        }
        let ui = self.ui();
        let store = ui.global::<Store>();
        let passphrase = store.get_backup_passphrase().to_string();
        if passphrase.chars().count() < backup::MIN_PASSPHRASE {
            store.set_backup_status(backup::BackupError::WeakPassphrase.to_string().into());
            return None;
        }
        store.set_backup_passphrase("".into());
        store.set_backup_busy(true);
        store.set_backup_status("".into());
        Some(passphrase)
    }

    pub fn backup_export(self: &Rc<Self>) {
        let Some(passphrase) = self.take_passphrase() else {
            return;
        };
        let db = self.db.clone();
        let app = self.clone();
        runtime::spawn_blocking(
            move || -> Result<PathBuf, String> {
                let passphrase = zeroize::Zeroizing::new(passphrase);
                let now = now_secs();
                let file = backup::export(&db, &passphrase, now).map_err(|e| e.to_string())?;
                let dir = paths::backups_dir();
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let path = dir.join(backup_file_name(now));
                std::fs::write(&path, file).map_err(|e| e.to_string())?;
                Ok(path)
            },
            move |result| {
                let ui = app.ui();
                let store = ui.global::<Store>();
                store.set_backup_busy(false);
                match result {
                    Ok(path) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        store.set_backup_status(format!("Saved {name} in {}.", paths::backups_dir_label()).into());
                    }
                    Err(err) => store.set_backup_status(format!("Backup failed: {err}").into()),
                }
            },
        );
    }

    pub fn backup_import(self: &Rc<Self>) {
        let Some(passphrase) = self.take_passphrase() else {
            return;
        };
        let db = self.db.clone();
        let app = self.clone();
        runtime::spawn_blocking(
            move || -> Result<(PathBuf, usize), String> {
                let passphrase = zeroize::Zeroizing::new(passphrase);
                let path = latest_backup().ok_or_else(|| {
                    format!("No backup found in {}", paths::backups_dir_label())
                })?;
                let file = std::fs::read(&path).map_err(|e| e.to_string())?;
                let restored = backup::import(&db, &file, &passphrase).map_err(|e| e.to_string())?;
                Ok((path, restored))
            },
            move |result| {
                let ui = app.ui();
                let store = ui.global::<Store>();
                store.set_backup_busy(false);
                match result {
                    Ok((path, restored)) => {
                        *app.pro.borrow_mut() = crate::pro::Entitlements::load(&app.db, now_secs());
                        app.reload_addons();
                        app.show_settings();
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        store.set_backup_status(
                            format!("Restored {restored} items from {name}. Restart the app to load a restored account.")
                                .into(),
                        );
                    }
                    Err(err) => store.set_backup_status(format!("Restore failed: {err}").into()),
                }
            },
        );
    }

    pub fn open_backups_folder(&self) {
        let dir = paths::backups_dir();
        let _ = std::fs::create_dir_all(&dir);
        open_external(&dir.to_string_lossy());
    }
}

/// `xtream-backup-6-Dec-2026-1748.xtb` (UTC).
fn backup_file_name(now: u64) -> String {
    let time = now % 86_400;
    format!(
        "xtream-backup-{}-{:02}{:02}.{BACKUP_EXTENSION}",
        format_date(now).replace(' ', "-"),
        time / 3600,
        time / 60 % 60
    )
}

/// The most recently written backup file.
fn latest_backup() -> Option<PathBuf> {
    std::fs::read_dir(paths::backups_dir())
        .ok()?
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == BACKUP_EXTENSION))
        .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok())
        .map(|entry| entry.path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_names() {
        assert_eq!(backup_file_name(1_798_675_200 + 17 * 3600 + 48 * 60), "xtream-backup-31-Dec-2026-1748.xtb");
    }
}
