//! Parental lock: a PIN (stored only as an Argon2id hash) that hides adult categories, and any
//! category whose name contains a word the parent adds, from every list until it's entered.

use crate::db::{ContentFilter, Database};
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;

const PIN_KEY: &str = "parental_pin";
const WORDS_KEY: &str = "parental_words";

/// Category names that mark adult content on typical panels (matched case-insensitively).
const ADULT_WORDS: &[&str] = &["adult", "xxx", "18+", "+18", "porn", "erotic", "للكبار", "+١٨", "١٨+"];

pub fn has_pin(db: &Database) -> bool {
    db.get::<String>(PIN_KEY).is_some()
}

pub fn valid_pin(pin: &str) -> bool {
    (4..=8).contains(&pin.chars().count()) && pin.chars().all(|c| c.is_ascii_digit())
}

pub fn set_pin(db: &Database, pin: &str) -> Result<(), String> {
    if !valid_pin(pin) {
        return Err("The PIN must be 4 to 8 digits.".into());
    }
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(pin.as_bytes(), &salt)
        .map_err(|e| format!("Could not save the PIN: {e}"))?
        .to_string();
    db.save(PIN_KEY, &hash);
    db.flush();
    Ok(())
}

pub fn check_pin(db: &Database, pin: &str) -> bool {
    let Some(stored) = db.get::<String>(PIN_KEY) else {
        return true;
    };
    PasswordHash::new(&stored).is_ok_and(|hash| Argon2::default().verify_password(pin.as_bytes(), &hash).is_ok())
}

pub fn clear_pin(db: &Database) {
    db.remove(PIN_KEY);
    db.flush();
}

/// Extra words the parent added.
pub fn words(db: &Database) -> Vec<String> {
    db.get(WORDS_KEY).unwrap_or_default()
}

pub fn set_words(db: &Database, text: &str) {
    let words: Vec<String> = text
        .split([',', '،', '\n'])
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    db.save(WORDS_KEY, &words);
    db.flush();
}

pub fn is_locked_name(name: &str, extra: &[String]) -> bool {
    let name = name.to_lowercase();
    ADULT_WORDS.iter().any(|w| name.contains(w)) || extra.iter().any(|w| name.contains(w.as_str()))
}

/// What the lock hides with the current content and words.
pub fn build_filter(db: &Database) -> ContentFilter {
    let extra = words(db);
    let (live, movies, series) = db.all_categories();
    let locked = |categories: Vec<crate::models::Category>| {
        categories
            .into_iter()
            .filter(|c| is_locked_name(&c.category_name, &extra))
            .map(|c| c.category_id)
            .collect()
    };
    ContentFilter {
        live: locked(live),
        movies: locked(movies),
        series: locked(series),
        adult_items: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_locked_name("XXX | Adults", &[]));
        assert!(is_locked_name("AR | أفلام للكبار", &[]));
        assert!(is_locked_name("Movies 18+", &[]));
        assert!(!is_locked_name("Kids", &[]));
        assert!(is_locked_name("Horror Movies", &["horror".into()]));
    }

    #[test]
    fn pins() {
        let dir = std::env::temp_dir().join(format!("xtream-parental-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Database::new(&dir);
        assert!(set_pin(&db, "12a4").is_err());
        assert!(set_pin(&db, "123").is_err());
        set_pin(&db, "4321").unwrap();
        assert!(has_pin(&db));
        assert!(check_pin(&db, "4321"));
        assert!(!check_pin(&db, "1234"));
        let stored: String = db.get(PIN_KEY).unwrap();
        assert!(!stored.contains("4321") && stored.starts_with("$argon2id$"));
        clear_pin(&db);
        assert!(!has_pin(&db));
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
