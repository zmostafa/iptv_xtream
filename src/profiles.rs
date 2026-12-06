//! Profiles: one per provider account (or family member). Each has its own database, so content,
//! favourites, history and downloads stay apart; app-wide settings (licence, theme, addons,
//! parental PIN) are shared.

use crate::db::Database;
use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const PROFILES_KEY: &str = "profiles";
const ACTIVE_KEY: &str = "active_profile";
/// The first profile uses the original database folder, so existing installs keep their data.
pub const MAIN: u32 = 0;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: u32,
    pub name: String,
}

pub fn list(db: &Database) -> Vec<Profile> {
    let mut profiles: Vec<Profile> = db.get(PROFILES_KEY).unwrap_or_default();
    if !profiles.iter().any(|p| p.id == MAIN) {
        profiles.insert(
            0,
            Profile {
                id: MAIN,
                name: "Main".into(),
            },
        );
    }
    profiles
}

pub fn active(db: &Database) -> u32 {
    let id = db.get(ACTIVE_KEY).unwrap_or(MAIN);
    if list(db).iter().any(|p| p.id == id) {
        id
    } else {
        MAIN
    }
}

pub fn dir(id: u32) -> PathBuf {
    if id == MAIN {
        paths::database_dir()
    } else {
        paths::data_dir().join("profiles").join(id.to_string())
    }
}

/// Opens the profile that was active last time (call once at startup).
pub fn open_saved(db: &Database) {
    let id = active(db);
    if id != MAIN {
        if let Err(err) = db.switch_to(&dir(id)) {
            log::error!("[PROFILES] {err}");
            db.save(ACTIVE_KEY, &MAIN);
        }
    }
}

pub fn switch(db: &Database, id: u32) -> Result<(), String> {
    if !list(db).iter().any(|p| p.id == id) {
        return Err("That profile no longer exists.".into());
    }
    db.switch_to(&dir(id))?;
    db.save(ACTIVE_KEY, &id);
    db.flush();
    Ok(())
}

/// Adds an empty profile and returns its id (it isn't switched to).
pub fn add(db: &Database, name: &str) -> u32 {
    let mut profiles = list(db);
    let id = profiles.iter().map(|p| p.id).max().unwrap_or(MAIN) + 1;
    profiles.push(Profile {
        id,
        name: name.trim().to_string(),
    });
    db.save(PROFILES_KEY, &profiles);
    db.flush();
    id
}

pub fn rename(db: &Database, id: u32, name: &str) {
    let mut profiles = list(db);
    if let Some(profile) = profiles.iter_mut().find(|p| p.id == id) {
        profile.name = name.trim().to_string();
        db.save(PROFILES_KEY, &profiles);
        db.flush();
    }
}

/// Removes a profile that isn't active, with its database. The main profile can't be removed.
pub fn remove(db: &Database, id: u32) -> Result<(), String> {
    if id == MAIN {
        return Err("The main profile can't be removed.".into());
    }
    if active(db) == id {
        return Err("Switch to another profile first.".into());
    }
    let profiles: Vec<Profile> = list(db).into_iter().filter(|p| p.id != id).collect();
    db.save(PROFILES_KEY, &profiles);
    db.flush();
    let dir = dir(id);
    if let Some((url, username)) = db.login_in(&dir) {
        let others_use_it = profiles
            .iter()
            .any(|p| db.login_in(&self::dir(p.id)).is_some_and(|l| l == (url.clone(), username.clone())));
        if !others_use_it {
            crate::secrets::delete(&crate::secrets::account(&url, &username));
        }
    }
    if db.close(&dir) && dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// "demo @ example.com" for a profile named after its login.
pub fn name_for(username: &str, url: &str) -> String {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = host.split(['/', ':']).next().unwrap_or(host);
    format!("{username} @ {host}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_keep_data_apart_and_share_global_keys() {
        let root = std::env::temp_dir().join(format!("xtream-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let db = Database::new(&root.join("main"));
        db.save("username", &"alice");
        db.save("theme_accent", &"green");

        db.switch_to(&root.join("second")).unwrap();
        assert_eq!(db.get::<String>("username"), None);
        assert_eq!(db.get::<String>("theme_accent").as_deref(), Some("green"));
        db.save("username", &"bob");

        db.switch_to(&root.join("main")).unwrap();
        assert_eq!(db.get::<String>("username").as_deref(), Some("alice"));
        db.switch_to(&root.join("second")).unwrap();
        assert_eq!(db.get::<String>("username").as_deref(), Some("bob"));
        drop(db);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names() {
        assert_eq!(name_for("demo", "http://panel.example.com:8080/"), "demo @ panel.example.com");
    }
}
